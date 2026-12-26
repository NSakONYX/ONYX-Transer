use std::collections::HashSet;
use std::env;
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
    matches!(protocol, Some(RECEIPT_ALPN | FILES_ALPN))
}

pub fn tls_provider() -> Arc<CryptoProvider> {
    // The engine enables only the ring provider in Cargo.toml.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

const OTHER_DEVICE: &str = "Another device answers at this address, or ONYX Transfer was set up again there. Nothing was sent. If it is the right device, remove its trust and pair both devices again.";

/// Say what a failed handshake means for the user of the sending device.
pub fn explain(error: io::Error) -> io::Error {
    use rustls::{AlertDescription as Alert, CertificateError as Certificate, Error as Tls};
    let Some(cause) = error.get_ref().and_then(|cause| cause.downcast_ref::<Tls>()) else {
        return error;
    };
    let message = match cause {
        Tls::AlertReceived(Alert::CertificateExpired)
        | Tls::InvalidCertificate(
            Certificate::Expired
            | Certificate::ExpiredContext { .. }
            | Certificate::NotValidYet
            | Certificate::NotValidYetContext { .. },
        ) => "The identity of a device is not valid at this time. Check the date and the time on both devices.",
        Tls::AlertReceived(
            Alert::UnknownCA
            | Alert::AccessDenied
            | Alert::BadCertificate
            | Alert::CertificateUnknown
            | Alert::CertificateRequired,
        ) => "The other device does not trust this one any more. Nothing was sent. Remove the trust on both devices and pair them again.",
        Tls::InvalidCertificate(_) => OTHER_DEVICE,
        Tls::AlertReceived(
            Alert::ProtocolVersion | Alert::HandshakeFailure | Alert::NoApplicationProtocol,
        )
        | Tls::PeerIncompatible(_)
        | Tls::NoApplicationProtocol => "The devices have no secure protocol in common. Update ONYX Transfer on both.",
        Tls::InvalidMessage(_) => "The program at this address is not ONYX Transfer.",
        _ => return error,
    };
    eprintln!("TLS error: {cause}");
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn tls_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn config_value(name: &str) -> io::Result<String> {
    env::var(name).map_err(tls_error)
}

fn load_certificates(
    variable: &str,
) -> io::Result<Vec<CertificateDer<'static>>> {
    let path = config_value(variable)?;

    let mut reader = BufReader::new(File::open(path)?);

    rustls_pemfile::certs(&mut reader).collect()
}

fn load_private_key() -> io::Result<PrivateKeyDer<'static>> {
    let path = config_value("ONYX_TLS_KEY")?;

    let mut reader = BufReader::new(File::open(path)?);

    rustls_pemfile::private_key(&mut reader)?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "TLS private key missing",
            )
        })
}

fn load_roots() -> io::Result<RootCertStore> {
    let mut roots = RootCertStore::empty();

    for certificate in load_certificates("ONYX_TLS_CA")? {
        roots.add(certificate).map_err(tls_error)?;
    }

    Ok(roots)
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
        let Some(directory) = env::var_os("ONYX_TRUST_DIRECTORY") else {
            return Ok(Self::Static(ServerSecurity::new()?));
        };
        let mut local_roots = RootCertStore::empty();
        for certificate in load_certificates("ONYX_LOCAL_CA")? {
            local_roots.add(certificate).map_err(tls_error)?;
        }
        let security = Self::Live {
            directory: PathBuf::from(directory),
            local_roots,
            local_id: config_value("ONYX_IDENTITY_ID")?,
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
        let allowed_peers = config_value("ONYX_ALLOWED_PEERS")?
            .split(',')
            .map(String::from)
            .collect();
        Self::with_trust(load_roots()?, allowed_peers)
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
                load_certificates("ONYX_TLS_CERT")?,
                load_private_key()?,
            )
            .map_err(tls_error)?;
        // The first one that the sender offers as well is selected.
        config.alpn_protocols = [UPDATE_ALPN, FOLDER_ALPN, FILES_ALPN, RECEIPT_ALPN]
            .map(<[u8]>::to_vec)
            .to_vec();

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

/// Offer the protocol that a session needs. An older receiver selects the one for
/// receipts instead.
pub fn connect(socket: Transport, protocol: &[u8]) -> io::Result<ClientTls> {
    let mut config = ClientConfig::builder_with_provider(tls_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_error)?
        .with_root_certificates(load_roots()?)
        .with_client_auth_cert(
            load_certificates("ONYX_TLS_CERT")?,
            load_private_key()?,
        )
        .map_err(tls_error)?;
    config.alpn_protocols = vec![RECEIPT_ALPN.to_vec(), protocol.to_vec()];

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

    let expected = config_value("ONYX_EXPECTED_PEER")?;

    if fingerprint != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            OTHER_DEVICE,
        ));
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
