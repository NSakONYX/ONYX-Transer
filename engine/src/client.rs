use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::events::Direction;
use crate::protocol::{TransferStatus, Version, expect_status, send_session_header};
use crate::resume_store::Store;
use crate::resume_transfer::{self, NEGOTIATION_TIMEOUT};
use crate::session::{Session, Transport};
use crate::tls;

pub fn start_client(address: &str, filepaths: &[String]) -> std::io::Result<()> {
    let store = Store::open()?;
    in_session(
        address,
        filepaths.len(),
        || Ok(()),
        |stream, session| {
            for (index, filepath) in filepaths.iter().enumerate() {
                resume_transfer::send_new(
                    stream,
                    session,
                    &store,
                    Path::new(filepath),
                    index + 1 == filepaths.len(),
                )?;
            }
            Ok(())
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
    in_session(
        address,
        1,
        || entry.remove(&metadata),
        |stream, session| {
            resume_transfer::send_file(stream, session, &entry, metadata.clone(), true, true)
        },
    )
}

fn in_session(
    address: &str,
    count: usize,
    cancel_cleanup: impl FnOnce() -> std::io::Result<()>,
    send: impl FnOnce(&mut tls::ClientTls, &Session) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut socket = Transport::new(
        match address.parse::<SocketAddr>() {
            Ok(address) => TcpStream::connect_timeout(&address, Duration::from_secs(5))?,
            Err(_) => TcpStream::connect(address)?,
        },
        Duration::from_secs(30),
        Duration::from_secs(30),
    )?;

    socket.enlarge_send_buffer();

    let peer = socket.peer_addr()?.to_string();
    let session = Session::register(&mut socket)?;
    session.execute(Direction::Send, count, &peer, |session| {
        let result = (|| {
            let mut stream = tls::connect(socket)?;
            eprintln!("Encrypted connection established: {}", address);

            send_session_header(&mut stream, count, Version::V5)?;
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
            stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
            send(&mut stream, session)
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
