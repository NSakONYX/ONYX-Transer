use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::{
    CertificateDer,
    PrivateKeyDer,
    ServerName,
};

use rustls::server::WebPkiClientVerifier;

use rustls::{
    ClientConfig,
    ClientConnection,
    RootCertStore,
    ServerConfig,
    ServerConnection,
    StreamOwned,
};

use sha2::{Digest, Sha256};

use crate::host;
use crate::session::{Session, Transport, paused};
use crate::transfer::is_interruption;

pub type ClientTls = StreamOwned<ClientConnection, Transport>;
pub type ServerTls = StreamOwned<ServerConnection, Transport>;

const TLS_NAME: &str = "onyx.invalid";
// Optional ONB5 support for Complete in response to a resume offer.
pub const RECEIPT_ALPN: &[u8] = b"onyx-receipts/1";
// ONB6 folder sessions. Older receivers select the protocol above instead.
pub const FOLDER_ALPN: &[u8] = b"onyx-folders/1";
// ONB7 sessions with several files, receipts, and all portable names in ONB5.
pub const FILES_ALPN: &[u8] = b"onyx-files/1";
// ONB8 sessions, which reuse the files of an earlier version of a folder.
pub const UPDATE_ALPN: &[u8] = b"onyx-folder-update/1";
// ONB9 sessions. The receiver can choose some of the offered files. Otherwise they are
// like those above.
pub const SELECTION_ALPN: &[u8] = b"onyx-files/2";
// Connection checks and speed tests, which transfer no files.
pub const LINK_ALPN: &[u8] = b"onyx-link/1";
// Messages about files that one user asks another one for.
pub const REQUEST_ALPN: &[u8] = b"onyx-requests/1";
/// How long a paused sender waits until its last data has arrived.
const PAUSE_DEADLINE: Duration = Duration::from_secs(30);

/// End the connection of a sender that the user has paused. The receiver saves all
/// data on the way and learns that nothing went wrong. Other errors stay the same.
pub fn settle_pause(stream: &mut ClientTls, session: &Session, error: io::Error) -> io::Error {
    if !session.is_pausing() || !is_interruption(&error) {
        return error;
    }
    stream.sock.detach(Instant::now() + PAUSE_DEADLINE);
    stream.conn.send_close_notify();
    // The connection may already be lost. The transfer can be resumed all the same.
    let _ = (|| {
        while stream.conn.wants_write() {
            stream.conn.write_tls(&mut stream.sock)?;
        }
        stream.sock.drain()
    })();
    paused()
}

/// Tell a pause from a lost connection. Only a sender that pauses closes the
/// encrypted connection properly before the end of its data.
pub fn recognize_pause(stream: &mut ServerTls, error: io::Error) -> io::Error {
    let closed = is_interruption(&error)
        && stream
            .conn
            .process_new_packets()
            .is_ok_and(|state| state.peer_has_closed());
    if closed { paused() } else { error }
}

/// Whether the peer can answer a resume offer with Complete.
pub fn has_receipts(protocol: Option<&[u8]>) -> bool {
    matches!(protocol, Some(RECEIPT_ALPN | FILES_ALPN | SELECTION_ALPN))
}

/// Whether single files can have all names that are valid on every system.
pub fn has_portable_names(protocol: Option<&[u8]>) -> bool {
    matches!(protocol, Some(FILES_ALPN | SELECTION_ALPN))
}

pub fn tls_provider() -> Arc<CryptoProvider> {
    // The engine enables only the ring provider in Cargo.toml.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

const OTHER_DEVICE: &str = "Another device answers at this address, or ONYX Transfer was set up again there. Nothing was sent. If it is the right device, remove its trust and pair both devices again.";

/// What a failed handshake says about the two devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Clock,
    NotTrusted,
    OtherIdentity,
    NoCommonProtocol,
    NotOnyx,
}

/// Nothing if the handshake did not fail because of a decision of either side.
pub fn refusal(error: &io::Error) -> Option<Refusal> {
    use rustls::{AlertDescription as Alert, CertificateError as Certificate, Error as Tls};
    let cause = error.get_ref()?;
    if cause.is::<WrongIdentity>() {
        return Some(Refusal::OtherIdentity);
    }
    Some(match cause.downcast_ref::<Tls>()? {
        Tls::AlertReceived(Alert::CertificateExpired)
        | Tls::InvalidCertificate(
            Certificate::Expired
            | Certificate::ExpiredContext { .. }
            | Certificate::NotValidYet
            | Certificate::NotValidYetContext { .. },
        ) => Refusal::Clock,
        Tls::AlertReceived(
            Alert::UnknownCA
            | Alert::AccessDenied
            | Alert::BadCertificate
            | Alert::CertificateUnknown
            | Alert::CertificateRequired,
        ) => Refusal::NotTrusted,
        Tls::InvalidCertificate(_) => Refusal::OtherIdentity,
        Tls::AlertReceived(
            Alert::ProtocolVersion | Alert::HandshakeFailure | Alert::NoApplicationProtocol,
        )
        | Tls::PeerIncompatible(_)
        | Tls::NoApplicationProtocol => Refusal::NoCommonProtocol,
        Tls::InvalidMessage(_) => Refusal::NotOnyx,
        _ => return None,
    })
}

/// Say what a failed handshake means for the user of the sending device.
pub fn explain(error: io::Error) -> io::Error {
    let Some(refusal) = refusal(&error) else {
        return error;
    };
    let message = match refusal {
        Refusal::Clock => "The identity of a device is not valid at this time. Check the date and the time on both devices.",
        Refusal::NotTrusted => "The other device does not trust this one any more. Nothing was sent. Remove the trust on both devices and pair them again.",
        Refusal::OtherIdentity => OTHER_DEVICE,
        Refusal::NoCommonProtocol => "The devices have no secure protocol in common. Update ONYX Transfer on both.",
        Refusal::NotOnyx => "The program at this address is not ONYX Transfer.",
    };
    eprintln!("TLS error: {error}");
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// The certificate is valid, but it belongs to another paired device.
#[derive(Debug)]
struct WrongIdentity;

impl std::fmt::Display for WrongIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(OTHER_DEVICE)
    }
}

impl std::error::Error for WrongIdentity {}

fn tls_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn load_certificates(pem: &[u8]) -> io::Result<Vec<CertificateDer<'static>>> {
    rustls_pemfile::certs(&mut &pem[..]).collect()
}

fn load_private_key() -> io::Result<PrivateKeyDer<'static>> {
    let pem = host::private_key_pem()?;

    rustls_pemfile::private_key(&mut pem.as_slice())?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "TLS private key missing",
            )
        })
}

fn load_roots(pem: &[u8]) -> io::Result<RootCertStore> {
    let mut roots = RootCertStore::empty();

    for certificate in load_certificates(pem)? {
        roots.add(certificate).map_err(tls_error)?;
    }

    Ok(roots)
}

/// The paired device that a session sends to.
pub struct Peer {
    /// The fingerprint of its certificate.
    pub id: String,
    pub ca_pem: Vec<u8>,
}

impl Peer {
    pub fn from_environment() -> io::Result<Self> {
        Ok(Self {
            id: host::variable("ONYX_EXPECTED_PEER")?,
            ca_pem: fs::read(host::variable("ONYX_TLS_CA")?)?,
        })
    }
}

#[derive(serde::Deserialize)]
struct TrustedPeer {
    fingerprint: String,
    ca_pem: String,
}

pub enum ReceiverSecurity {
    Static(ServerSecurity),
    Live {
        directory: PathBuf,
        local_roots: RootCertStore,
        local_id: String,
    },
}

impl ReceiverSecurity {
    pub fn new() -> io::Result<Self> {
        let Some(directory) = host::trust_directory() else {
            return Ok(Self::Static(ServerSecurity::new()?));
        };
        let security = Self::Live {
            directory,
            local_roots: load_roots(&host::ca_pem()?)?,
            local_id: host::fingerprint()?,
        };
        // Validate the initial snapshot before accepting any connection.
        security.live_snapshot()?;
        Ok(security)
    }

    fn live_snapshot(&self) -> io::Result<ServerSecurity> {
        let Self::Live {
            directory,
            local_roots,
            local_id,
        } = self else {
            return Err(io::Error::other("Live trust store unavailable"));
        };
        let mut roots = local_roots.clone();
        let mut allowed_peers = HashSet::from([local_id.clone()]);
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let file = match File::open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let peer: TrustedPeer =
                serde_json::from_reader(BufReader::new(file)).map_err(tls_error)?;
            if path.file_stem().and_then(|stem| stem.to_str()) != Some(peer.fingerprint.as_str()) {
                return Err(io::Error::other("Invalid trusted peer record"));
            }
            for certificate in rustls_pemfile::certs(&mut peer.ca_pem.as_bytes()) {
                roots.add(certificate?).map_err(tls_error)?;
            }
            allowed_peers.insert(peer.fingerprint);
        }
        ServerSecurity::with_trust(roots, allowed_peers)
    }

    /// Check a peer again after its handshake. Its trust can be removed while
    /// the connection is being established.
    pub fn require_trusted(&self, peer_id: &str) -> io::Result<()> {
        match self {
            Self::Live {
                directory,
                local_id,
                ..
            } if peer_id != local_id && !directory.join(format!("{peer_id}.json")).is_file() => {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Peer is no longer paired",
                ))
            }
            _ => Ok(()),
        }
    }

    pub fn accept(&self, socket: Transport) -> io::Result<(ServerTls, String)> {
        match self {
            Self::Static(security) => security.accept(socket),
            Self::Live { .. } => self.live_snapshot()?.accept(socket),
        }
    }
}

fn peer_fingerprint(
    certificates: Option<&[CertificateDer<'_>]>,
) -> io::Result<String> {
    let certificate = certificates
        .and_then(|certificates| certificates.first())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Peer certificate missing",
            )
        })?;

    let hash = Sha256::digest(certificate.as_ref());

    Ok(format!("{:x}", hash))
}

pub struct ServerSecurity {
    config: Arc<ServerConfig>,
    allowed_peers: HashSet<String>,
}

impl ServerSecurity {
    pub fn new() -> io::Result<Self> {
        let allowed_peers = host::variable("ONYX_ALLOWED_PEERS")?
            .split(',')
            .map(String::from)
            .collect();
        let ca = fs::read(host::variable("ONYX_TLS_CA")?)?;
        Self::with_trust(load_roots(&ca)?, allowed_peers)
    }

    fn with_trust(roots: RootCertStore, allowed_peers: HashSet<String>) -> io::Result<Self> {
        let provider = tls_provider();
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::clone(&provider),
        )
        .build()
        .map_err(tls_error)?;

        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls_error)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                load_certificates(&host::certificate_pem()?)?,
                load_private_key()?,
            )
            .map_err(tls_error)?;
        config.alpn_protocols = host::protocols();

        Ok(Self {
            config: Arc::new(config),
            allowed_peers,
        })
    }

    pub fn accept(
        &self,
        socket: Transport,
    ) -> io::Result<(ServerTls, String)> {
        let connection = ServerConnection::new(
            Arc::clone(&self.config),
        )
        .map_err(tls_error)?;

        let mut stream = StreamOwned::new(
            connection,
            socket,
        );

        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }

        let fingerprint = peer_fingerprint(
            stream.conn.peer_certificates(),
        )?;

        if !self.allowed_peers.contains(&fingerprint) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Peer is not paired",
            ));
        }

        Ok((stream, fingerprint))
    }
}

/// Offer the protocols that a session can use. An older receiver selects the one for
/// receipts instead.
pub fn connect(socket: Transport, protocols: &[&[u8]], peer: &Peer) -> io::Result<ClientTls> {
    let mut config = ClientConfig::builder_with_provider(tls_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_error)?
        .with_root_certificates(load_roots(&peer.ca_pem)?)
        .with_client_auth_cert(
            load_certificates(&host::certificate_pem()?)?,
            load_private_key()?,
        )
        .map_err(tls_error)?;
    config.alpn_protocols = [RECEIPT_ALPN]
        .iter()
        .chain(protocols)
        .map(|protocol| protocol.to_vec())
        .collect();

    let server_name = ServerName::try_from(TLS_NAME)
        .map_err(tls_error)?
        .to_owned();

    let connection = ClientConnection::new(
        Arc::new(config),
        server_name,
    )
    .map_err(tls_error)?;

    let mut stream = StreamOwned::new(
        connection,
        socket,
    );

    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut stream.sock)?;
    }

    let fingerprint = peer_fingerprint(
        stream.conn.peer_certificates(),
    )?;

    if fingerprint != peer.id {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, WrongIdentity));
    }

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{AlertDescription, CertificateError, Error};

    fn explained(cause: Error) -> String {
        explain(io::Error::new(io::ErrorKind::InvalidData, cause)).to_string()
    }

    #[test]
    fn a_failed_handshake_tells_what_to_do() {
        for (cause, expected) in [
            (Error::AlertReceived(AlertDescription::UnknownCA), "does not trust this one"),
            (Error::AlertReceived(AlertDescription::CertificateExpired), "Check the date"),
            (Error::InvalidCertificate(CertificateError::NotValidYet), "Check the date"),
            (Error::InvalidCertificate(CertificateError::UnknownIssuer), "Another device answers"),
            (Error::AlertReceived(AlertDescription::NoApplicationProtocol), "Update ONYX"),
        ] {
            let text = explained(cause);
            assert!(text.contains(expected), "{text}");
        }
        // Other errors keep their kind, which decides whether a transfer can continue.
        let lost = explain(io::Error::from(io::ErrorKind::ConnectionReset));
        assert_eq!(lost.kind(), io::ErrorKind::ConnectionReset);
    }
}
