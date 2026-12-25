use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::events::{Direction, Event, emit};
use crate::file_batch;
use crate::file_limits::validate_filename;
use crate::folder_transfer;
use crate::protocol::{TransferStatus, Version, expect_status, send_session_header};
use crate::resume_store::Store;
use crate::resume_transfer::{self, NEGOTIATION_TIMEOUT, Source};
use crate::session::{Session, Transport};
use crate::tls;
use crate::transfer::is_interruption;

pub fn start_client(address: &str, filepaths: &[String]) -> std::io::Result<()> {
    let store = Store::open()?;
    let mut sources = filepaths
        .iter()
        .map(|path| Source::read(Path::new(path)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let manifest = file_batch::list(&mut sources)?;
    let names: Vec<_> = manifest.files().map(|file| file.path).collect();
    in_session(
        address,
        Selection::Files(&names),
        || Ok(()),
        |stream, session, version| {
            if version == Version::V7 {
                return file_batch::send(stream, session, &store, sources, &manifest);
            }
            for (index, source) in sources.into_iter().enumerate() {
                let last = index + 1 == names.len();
                resume_transfer::send_new(stream, session, &store, source, last)?;
            }
            Ok(())
        },
    )
}

/// An update transfers only what an earlier version on the other device lacks.
pub fn send_folder(address: &str, path: &str, update: bool) -> std::io::Result<()> {
    let store = Store::open()?;
    in_session(
        address,
        if update { Selection::Update } else { Selection::Folder },
        || Ok(()),
        |stream, session, _| {
            folder_transfer::send_new(stream, session, &store, Path::new(path), update)
        },
    )
}

pub fn resume(address: &str, key: &str) -> std::io::Result<()> {
    let store = Store::open()?;
    let entry = store.wait_for_entry(key)?;
    let metadata = entry.load()?;
    let expected = std::env::var("ONYX_EXPECTED_PEER").map_err(std::io::Error::other)?;
    if metadata.discarded || metadata.address.is_none() || metadata.peer_id != expected {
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
            Self::Files(names) if protocol == Some(tls::FILES_ALPN) => Ok(if names.len() > 1 {
                Version::V7
            } else {
                Version::V5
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

fn in_session(
    address: &str,
    selection: Selection<'_>,
    cancel_cleanup: impl FnOnce() -> std::io::Result<()>,
    send: impl FnOnce(&mut tls::ClientTls, &Session, Version) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let (count, protocol) = match selection {
        Selection::Files(names) => (names.len(), tls::FILES_ALPN),
        Selection::Folder => (1, tls::FOLDER_ALPN),
        Selection::Update => (1, tls::UPDATE_ALPN),
    };
    let connection = match address.parse::<SocketAddr>() {
        Ok(address) => TcpStream::connect_timeout(&address, Duration::from_secs(5)),
        Err(_) => TcpStream::connect(address),
    }
    .inspect_err(|error| {
        // Nothing was sent, so a queued transfer can safely wait for the device.
        emit(Event::Error {
            context: "connect",
            message: &error.to_string(),
        });
    })?;
    let mut socket = Transport::new(
        connection,
        Duration::from_secs(30),
        Duration::from_secs(30),
    )?;

    socket.enlarge_send_buffer();

    let peer = socket.peer_addr()?.to_string();
    let session = Session::register(&mut socket, Direction::Send)?;
    session.execute(count, &peer, |session| {
        let result = (|| {
            let (mut stream, version) = (|| {
                let mut stream = tls::connect(socket, protocol)?;
                eprintln!("Encrypted connection established: {}", address);

                let version = selection.version(stream.conn.alpn_protocol())?;
                send_session_header(&mut stream, count, version)?;
                expect_status(&mut stream, TransferStatus::Ready).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::Other {
                        std::io::Error::new(
                            std::io::ErrorKind::Unsupported,
                            "Peer did not accept ONB5 transfer protocol",
                        )
                    } else {
                        error
                    }
                })?;
                Ok((stream, version))
            })()
            .inspect_err(|error| {
                // A receiver without a free slot closes the connection. No transfer
                // was offered, so a queued one can safely try again.
                if is_interruption(error) && session.check().is_ok() {
                    emit(Event::Error {
                        context: "busy",
                        message: &error.to_string(),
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
