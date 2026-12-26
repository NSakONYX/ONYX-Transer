use std::io;
use std::net::{IpAddr, TcpListener};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};
use std::thread;
use std::time::{Duration, Instant};

use crate::admission::{AUTHENTICATION_DEADLINE, Admission, MAX_TRANSFERS, Ticket};
use crate::approval::StopRequest;
use crate::configuration;
use crate::discovery::start_discovery_responder;
use crate::events::{Direction, Event, emit};
use crate::file_batch;
use crate::file_requests;
use crate::folder_transfer;
use crate::host;
use crate::link;
use crate::readiness::wait_readable;

use crate::protocol::{
    TransferStatus,
    Version,
    receive_session_header,
    send_status,
};

use crate::session::{Session, Transport};
use crate::resume_store::Store;
use crate::resume_transfer::{self, NEGOTIATION_TIMEOUT};
use crate::tls::{
    FILES_ALPN, FOLDER_ALPN, LINK_ALPN, REQUEST_ALPN, ReceiverSecurity, SELECTION_ALPN,
    ServerTls, UPDATE_ALPN, recognize_pause,
};
use crate::transfer::receive_file;

pub const TCP_PORT: u16 = 7878;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How long a request to stop can wait on a device that saves its battery.
const POWER_SAVING_INTERVAL: Duration = Duration::from_secs(1);

fn bind_error(tcp_port: u16, error: io::Error) -> io::Error {
    let reason = match error.kind() {
        io::ErrorKind::AddrInUse => {
            "Another application is using this port. Close it, then try again.".to_owned()
        }
        // Windows reports a reserved or exclusively held port this way.
        io::ErrorKind::PermissionDenied => {
            "The system or another application has reserved this port.".to_owned()
        }
        _ => error.to_string(),
    };
    io::Error::new(
        error.kind(),
        format!("Could not listen for incoming transfers on TCP {tcp_port}. {reason}"),
    )
}

/// Receive files until a stop request is accepted.
pub fn start_server(
    tcp_port: u16,
    discovery_port: u16,
    stop_requests: Receiver<StopRequest>,
) -> io::Result<()> {
    let security = Arc::new(ReceiverSecurity::new()?);

    // The standard library caps the system's queue of unaccepted connections.
    let listener = TcpListener::bind(("0.0.0.0", tcp_port))
        .map_err(|error| bind_error(tcp_port, error))?;

    listener.set_nonblocking(true)?;
    let mut listener = Some(listener);
    let accepting = Arc::new(AtomicBool::new(true));
    // The responder ends with the receiver, also after an error.
    let _stopped = StopOnDrop(Arc::clone(&accepting));

    if let Err(error) = start_discovery_responder(tcp_port, discovery_port, Arc::clone(&accepting)) {
        eprintln!("Legacy discovery unavailable: {error}");
    }

    let admission = Arc::new(Admission::default());
    // At most one accepted connection waits for a place. Others stay in the
    // system's queue.
    let mut next = None;

    emit(Event::ServerStarted {
        tcp_port,
        discovery_port,
        max_connections: MAX_TRANSFERS,
    });

    eprintln!("Secure TLS server started on port {}.", tcp_port);

    loop {
        if let Ok(request) = stop_requests.try_recv() {
            // An accepted stop also rules out handshakes that are under way.
            let idle = admission.close(request.drain);
            if request.drain {
                accepting.store(false, Ordering::Relaxed);
                listener = None;
                next = None;
            }
            emit(Event::ServerStopResult {
                request_id: &request.request_id,
                accepted: idle || request.drain,
            });
            if idle {
                return Ok(());
            }
        }

        let Some(listener) = &listener else {
            if admission.idle() {
                return Ok(());
            }
            thread::sleep(if host::saves_power() { POLL_INTERVAL * 10 } else { POLL_INTERVAL });
            continue;
        };

        if next.is_none() {
            match accept(listener, &admission) {
                Ok(connection) => next = connection,
                Err(error) => {
                    let idle = error.kind() == io::ErrorKind::WouldBlock;
                    if !idle {
                        eprintln!("Connection error: {}", error);
                    }
                    if idle && host::saves_power() {
                        wait_readable(listener, POWER_SAVING_INTERVAL);
                    } else {
                        thread::sleep(POLL_INTERVAL);
                    }
                }
            }
        }
        let Some((socket, source)) = next.take() else {
            continue;
        };
        if !admission.has_room(source) {
            // An evicted connection leaves within moments.
            next = Some((socket, source));
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        if let Err(error) = start_worker(socket, source, &admission, &security) {
            eprintln!("Worker creation failed: {}", error);
        }
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

fn accept(
    listener: &TcpListener,
    admission: &Admission,
) -> io::Result<Option<(Transport, IpAddr)>> {
    let (socket, address) = listener.accept()?;
    let source = address.ip();
    if admission.refuses(source) {
        return Ok(None);
    }
    let mut socket = Transport::new(socket, IO_TIMEOUT, IO_TIMEOUT)?;
    socket.set_deadline(Some(Instant::now() + AUTHENTICATION_DEADLINE));
    Ok(Some((socket, source)))
}

fn start_worker(
    socket: Transport,
    source: IpAddr,
    admission: &Arc<Admission>,
    security: &Arc<ReceiverSecurity>,
) -> io::Result<()> {
    let mut ticket = admission.admit(source, socket.interrupt()?);
    let security = Arc::clone(security);
    thread::Builder::new()
        .name(format!("recv-{source}"))
        .spawn(move || {
            if let Err(error) = handle_client(socket, &security, &mut ticket) {
                // Anyone on the network can cause errors before authentication.
                // They must not reach the backend as events.
                if ticket.is_authenticated() {
                    emit(Event::Error {
                        context: "receive_session",
                        message: &error.to_string(),
                    });
                }
                eprintln!("[{source}] Client error: {error}");
            }
            eprintln!("[{source}] Device disconnected.");
        })
        .map(drop)
}

fn handle_client(
    socket: Transport,
    security: &ReceiverSecurity,
    ticket: &mut Ticket,
) -> io::Result<()> {
    let (mut stream, peer_id) =
        security.accept(socket)?;
    let protocol = stream.conn.alpn_protocol().map(<[u8]>::to_vec);
    let protocol = protocol.as_deref();
    if matches!(protocol, Some(LINK_ALPN | REQUEST_ALPN)) {
        // These sessions have places of their own, so they never delay a transfer.
        ticket.assisting()?;
        security.require_trusted(&peer_id)?;
        return if protocol == Some(LINK_ALPN) {
            link::serve(stream, &peer_id, &|| ticket.transfers())
        } else {
            file_requests::receive(stream, &peer_id)
        };
    }
    ticket.authenticated()?;

    eprintln!("Authenticated peer: {}", peer_id);

    let (version, file_count) = match receive_session_header(&mut stream).and_then(|session| {
        let required = match session.0 {
            Version::V4 | Version::V5 => return Ok(session),
            Version::V6 => FOLDER_ALPN,
            Version::V7 => FILES_ALPN,
            Version::V8 => UPDATE_ALPN,
            Version::V9 => SELECTION_ALPN,
        };
        if stream.conn.alpn_protocol() != Some(required) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Peer did not negotiate this kind of session",
            ));
        }
        Ok(session)
    }) {
        Ok(count) => count,

        Err(error) => {
            let _ = send_status(
                &mut stream,
                if error.kind() == io::ErrorKind::Unsupported {
                    TransferStatus::Incompatible
                } else {
                    TransferStatus::Rejected
                },
            );

            return Err(error);
        }
    };

    security.require_trusted(&peer_id)?;
    stream.sock.set_deadline(None);

    // A session keeps its directory when the setting changes later.
    let receive_directory = configuration::current().receive_directory;
    let peer = stream.sock.peer_addr()?.to_string();
    let session = Session::register(&mut stream.sock, Direction::Receive)?;
    session.execute(file_count, &peer, move |session| {
        receive_session(&mut stream, session, version, file_count, &receive_directory, &peer_id)
            // A pause can also come between two files.
            .map_err(|error| recognize_pause(&mut stream, error))
    })
}

fn receive_session(
    stream: &mut ServerTls,
    session: &Session,
    version: Version,
    file_count: usize,
    directory: &Path,
    peer_id: &str,
) -> io::Result<()> {
    send_status(stream, TransferStatus::Ready)?;

    if matches!(version, Version::V6 | Version::V8) {
        stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
        return folder_transfer::receive_folder(
            stream, directory, peer_id, &Store::open()?, session, version == Version::V8,
        );
    }

    if matches!(version, Version::V7 | Version::V9) {
        stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
        return file_batch::receive(
            stream, directory, peer_id, &Store::open()?, session, file_count,
            version == Version::V9,
        );
    }

    if version == Version::V5 {
        let store = Store::open()?;
        stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
        for index in 0..file_count {
            resume_transfer::receive_file(
                stream, directory, peer_id, &store, session,
                index + 1 == file_count, None,
            )?;
        }
        return Ok(());
    }

    for index in 0..file_count {
        eprintln!("Receiving file {}/{}", index + 1, file_count);

        let path = receive_file(
            stream,
            directory,
            peer_id,
            session,
            index + 1 == file_count,
        )?;
        eprintln!("Saved to: {}", path.display());
    }

    Ok(())
}
