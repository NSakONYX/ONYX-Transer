use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::events::{Direction, Event, emit};
use crate::file_batch;
use crate::file_limits::validate_filename;
use crate::folder::exclusions::Rules;
use crate::folder_transfer;
use crate::protocol::{TransferStatus, Version, expect_status, send_session_header};
use crate::resume_store::Store;
use crate::resume_transfer::{self, NEGOTIATION_TIMEOUT, Source};
use crate::session::{Session, Transport};
use crate::tls::{self, Peer};
use crate::transfer::{describe, is_interruption};

pub fn start_client(address: &str, peer: &Peer, filepaths: &[String]) -> std::io::Result<()> {
    let sources = filepaths
        .iter()
        .map(|path| Source::read(Path::new(path)))
        .collect::<std::io::Result<Vec<_>>>()?;
    send_files(address, peer, sources)
}

pub fn send_files(address: &str, peer: &Peer, mut sources: Vec<Source>) -> std::io::Result<()> {
    let store = Store::open()?;
    let manifest = file_batch::list(&mut sources)?;
    let names: Vec<_> = manifest.files().map(|file| file.path).collect();
    in_session(
        address,
        peer,
        Selection::Files(&names),
        || Ok(()),
        |stream, session, version| {
            if matches!(version, Version::V7 | Version::V9) {
                let selectable = version == Version::V9;
                return file_batch::send(
                    stream, session, &store, &peer.id, sources, &manifest, selectable,
                );
            }
            for (index, source) in sources.into_iter().enumerate() {
                let last = index + 1 == names.len();
                resume_transfer::send_new(stream, session, &store, &peer.id, source, last)?;
            }
            Ok(())
        },
    )
}

/// An update transfers only what an earlier version on the other device lacks. The rules
/// name what is left out.
pub fn send_folder(
    address: &str,
    peer: &Peer,
    path: &str,
    update: bool,
    exclusions: Rules,
) -> std::io::Result<()> {
    let store = Store::open()?;
    exclusions
        .compile()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    in_session(
        address,
        peer,
        if update { Selection::Update } else { Selection::Folder },
        || Ok(()),
        |stream, session, _| {
            folder_transfer::send_new(
                stream, session, &store, &peer.id, Path::new(path), update, exclusions,
            )
        },
    )
}

pub fn resume(address: &str, peer: &Peer, key: &str) -> std::io::Result<()> {
    let store = Store::open()?;
    let entry = store.wait_for_entry(key)?;
    let metadata = entry.load()?;
    if metadata.discarded || metadata.address.is_none() || metadata.peer_id != peer.id {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Resume peer does not match stored transfer",
        ));
    }
    if entry.acknowledged()? {
        resume_transfer::report_acknowledged_send(&entry, &metadata, address);
        return Ok(());
    }
    let names = [metadata.filename.as_str()];
    let selection = match &metadata.folder {
        Some(folder) if folder.update.is_some() => Selection::Update,
        Some(_) => Selection::Folder,
        None => Selection::Files(&names),
    };
    in_session(
        address,
        peer,
        selection,
        || entry.remove(&metadata),
        |stream, session, version| {
            if matches!(version, Version::V6 | Version::V8) {
                return folder_transfer::resume(stream, session, &entry, metadata.clone());
            }
            resume_transfer::send_file(stream, session, &entry, metadata.clone(), true, true)
        },
    )
}

/// What one session transfers.
#[derive(Clone, Copy)]
enum Selection<'a> {
    /// The names of single files.
    Files(&'a [&'a str]),
    Folder,
    /// A folder of which the receiver can have an earlier version.
    Update,
}

impl Selection<'_> {
    /// Choose the session for what the receiver supports. An older one asks its user
    /// about every file and knows fewer names. Nothing is sent if it refuses one.
    fn version(self, protocol: Option<&[u8]>) -> std::io::Result<Version> {
        let unsupported = |message: String| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                message,
            ))
        };
        match self {
            Self::Folder if protocol == Some(tls::FOLDER_ALPN) => Ok(Version::V6),
            Self::Folder => unsupported(
                "The other device cannot receive folders. Update ONYX Transfer there.".to_owned(),
            ),
            Self::Update if protocol == Some(tls::UPDATE_ALPN) => Ok(Version::V8),
            Self::Update => unsupported(
                "The other device does not support Smart Folder Update. Update ONYX Transfer there, or send the whole folder."
                    .to_owned(),
            ),
            Self::Files(names) if tls::has_portable_names(protocol) => Ok(if names.len() == 1 {
                Version::V5
            } else if protocol == Some(tls::SELECTION_ALPN) {
                Version::V9
            } else {
                Version::V7
            }),
            Self::Files(names) => {
                match names.iter().find(|name| validate_filename(name).is_err()) {
                    Some(name) => unsupported(format!(
                        "The other device cannot receive a file named “{name}”. Update ONYX Transfer there."
                    )),
                    None => Ok(Version::V5),
                }
            }
        }
    }
}

/// A connection that was never established.
#[derive(Debug)]
struct Unreachable {
    message: String,
    cause: std::io::ErrorKind,
}

impl std::fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Unreachable {}

/// The kind that the system has reported for a device that cannot be reached.
pub fn cause(error: &std::io::Error) -> std::io::ErrorKind {
    error
        .get_ref()
        .and_then(|error| error.downcast_ref::<Unreachable>())
        .map_or(error.kind(), |error| error.cause)
}

/// Say what the user can do about a device that cannot be reached.
fn unreachable(address: &str, error: std::io::Error) -> std::io::Error {
    use std::io::ErrorKind;
    let cause = error.kind();
    let message = match cause {
        ErrorKind::ConnectionRefused => format!(
            "Nothing answers at {address}. Start ONYX Transfer on the other device and allow incoming transfers there."
        ),
        // Some firewalls report a blocked port like an unknown address.
        ErrorKind::TimedOut | ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => format!(
            "{address} cannot be reached. Check that both devices are in the same network and that the firewall of the other device allows ONYX Transfer."
        ),
        ErrorKind::PermissionDenied => format!(
            "This device did not allow the connection to {address}. Check its firewall and security software."
        ),
        _ => return error,
    };
    eprintln!("Connection error: {error}");
    std::io::Error::other(Unreachable { message, cause })
}

/// Connect to a device. The app also learns from an event that nothing was sent.
pub fn open(address: &str) -> std::io::Result<Transport> {
    let connection = match address.parse::<SocketAddr>() {
        Ok(address) => TcpStream::connect_timeout(&address, Duration::from_secs(5)),
        Err(_) => TcpStream::connect(address),
    }
    .map_err(|error| unreachable(address, error))
    .inspect_err(|error| {
        // A queued transfer can safely wait for the device.
        emit(Event::Error {
            context: "connect",
            message: &error.to_string(),
        });
    })?;
    Transport::new(
        connection,
        Duration::from_secs(30),
        Duration::from_secs(30),
    )
}

fn in_session(
    address: &str,
    device: &Peer,
    selection: Selection<'_>,
    cancel_cleanup: impl FnOnce() -> std::io::Result<()>,
    send: impl FnOnce(&mut tls::ClientTls, &Session, Version) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let (count, protocols) = match selection {
        Selection::Files(names) => (names.len(), &[tls::SELECTION_ALPN, tls::FILES_ALPN][..]),
        Selection::Folder => (1, &[tls::FOLDER_ALPN][..]),
        Selection::Update => (1, &[tls::UPDATE_ALPN][..]),
    };
    let mut socket = open(address)?;

    socket.enlarge_send_buffer();

    let peer = socket.peer_addr()?.to_string();
    let session = Session::register(&mut socket, Direction::Send)?;
    session.execute(count, &peer, |session| {
        let result = (|| {
            let (mut stream, version) = (|| {
                let mut stream = tls::connect(socket, protocols, device)?;
                eprintln!("Encrypted connection established: {}", address);

                let version = selection.version(stream.conn.alpn_protocol())?;
                send_session_header(&mut stream, count, version)?;
                expect_status(&mut stream, TransferStatus::Ready).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::Other {
                        std::io::Error::new(
                            std::io::ErrorKind::Unsupported,
                            "The other device did not accept this kind of transfer. Update ONYX Transfer there.",
                        )
                    } else {
                        error
                    }
                })?;
                Ok((stream, version))
            })()
            // The receiver checks this device only after its own identity was accepted.
            .map_err(tls::explain)
            .inspect_err(|error| {
                // A receiver without a free slot closes the connection. No transfer
                // was offered, so a queued one can safely try again.
                if is_interruption(error) && session.check().is_ok() {
                    emit(Event::Error {
                        context: "busy",
                        message: &describe(error),
                    });
                }
            })?;
            stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
            // A pause can also come between two files.
            send(&mut stream, session, version)
                .map_err(|error| tls::settle_pause(&mut stream, session, error))
        })();
        if session.finish()
            && let Err(error) = cancel_cleanup()
        {
            session.fail_cancellation();
            return Err(std::io::Error::other(format!(
                "Cannot remove cancelled transfer: {error}"
            )));
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn an_unreachable_device_is_described_without_system_codes() {
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::TimedOut,
            ErrorKind::HostUnreachable,
            ErrorKind::PermissionDenied,
        ] {
            let error = unreachable("192.168.1.20:7878", Error::from(kind));
            assert!(error.to_string().contains("192.168.1.20:7878"), "{error}");
            // Nothing that looks like a lost connection may replace the text later.
            assert_eq!(describe(&error), error.to_string());
        }
    }
}
