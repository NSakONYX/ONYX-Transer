use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::approval::StopRequest;
use crate::discovery::{DISCOVERY_PORT, start_discovery_responder};
use crate::events::{Direction, Event, emit};

use crate::protocol::{
    TransferStatus,
    Version,
    receive_session_header,
    send_status,
};

use crate::session::{Session, Transport};
use crate::resume_store::Store;
use crate::resume_transfer::{self, NEGOTIATION_TIMEOUT};
use crate::tls::ReceiverSecurity;
use crate::transfer::receive_file;

const MAX_CONNECTIONS: usize = 4;
pub const TCP_PORT: u16 = 7878;

pub fn start_server(stop_requests: Receiver<StopRequest>) -> io::Result<()> {
    let security = Arc::new(ReceiverSecurity::new()?);

    let listener = TcpListener::bind(
        ("0.0.0.0", TCP_PORT),
    )
    .map_err(|error| {
        let reason = if error.kind() == io::ErrorKind::AddrInUse {
            String::from("Another application is using the port.")
        } else {
            error.to_string()
        };
        io::Error::new(
            error.kind(),
            format!("Could not listen for incoming transfers on TCP {TCP_PORT}. {reason}"),
        )
    })?;

    listener.set_nonblocking(true)?;
    let mut listener = Some(listener);
    let accepting = Arc::new(AtomicBool::new(true));

    if let Err(error) = start_discovery_responder(TCP_PORT, Arc::clone(&accepting)) {
        eprintln!("Legacy discovery unavailable: {error}");
    }

    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    emit(Event::ServerStarted {
        tcp_port: TCP_PORT,
        discovery_port: DISCOVERY_PORT,
        max_connections: MAX_CONNECTIONS,
    });

    eprintln!("Secure TLS server started on port {}.", TCP_PORT);

    loop {
        cleanup_workers(&mut workers);

        if let Ok(request) = stop_requests.try_recv() {
            // Only this loop accepts connections, so no worker can start after
            // an accepted stop request.
            let idle = workers.is_empty();
            if request.drain {
                accepting.store(false, Ordering::Relaxed);
                listener = None;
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
            if workers.is_empty() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
            continue;
        };

        match listener.accept() {
            Ok((socket, address)) => {
                if workers.len() >= MAX_CONNECTIONS {
                    eprintln!(
                        "Connection rejected: server busy"
                    );

                    continue;
                }

                let security = Arc::clone(&security);

                let worker = thread::Builder::new()
                    .name(format!("recv-{}", address))
                    .spawn(move || {
                        if let Err(error) =
                            handle_client(socket, &security)
                        {
                            emit(Event::Error {
                                context: "receive_session",
                                message: &error.to_string(),
                            });

                            eprintln!(
                                "[{}] Client error: {}",
                                address,
                                error
                            );
                        }

                        eprintln!(
                            "[{}] Device disconnected.",
                            address
                        );
                    });

                match worker {
                    Ok(handle) => {
                        workers.push(handle);
                    }

                    Err(error) => {
                        eprintln!(
                            "Worker creation failed: {}",
                            error
                        );
                    }
                }
            }

            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                if error.kind() != io::ErrorKind::WouldBlock {
                    eprintln!("Connection error: {}", error);
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn cleanup_workers(workers: &mut Vec<JoinHandle<()>>) {
    let mut index = 0;

    while index < workers.len() {
        if workers[index].is_finished() {
            let worker = workers.swap_remove(index);

            if worker.join().is_err() {
                eprintln!("Worker terminated unexpectedly.");
            }
        } else {
            index += 1;
        }
    }
}

fn handle_client(
    socket: TcpStream,
    security: &ReceiverSecurity,
) -> io::Result<()> {
    let timeout = Duration::from_secs(30);
    let socket = Transport::new(socket, timeout, timeout)?;
    let (mut stream, peer_id) =
        security.accept(socket)?;

    eprintln!("Authenticated peer: {}", peer_id);

    let receive_directory = std::env::var_os(
        "ONYX_RECEIVE_DIRECTORY",
    )
    .map(PathBuf::from)
    .unwrap_or_else(|| PathBuf::from("received"));

    let (version, file_count) = match receive_session_header(
        &mut stream,
    ) {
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

    let peer = stream.sock.peer_addr()?.to_string();
    let session = Session::register(&mut stream.sock)?;
    session.execute(Direction::Receive, file_count, &peer, move |session| {
        send_status(&mut stream, TransferStatus::Ready)?;

        if version == Version::V5 {
            let store = Store::open()?;
            stream.sock.replace_read_timeout(NEGOTIATION_TIMEOUT);
            for index in 0..file_count {
                resume_transfer::receive_file(
                    &mut stream, &receive_directory, &peer_id, &store, session,
                    index + 1 == file_count,
                )?;
            }
            return Ok(());
        }

        for index in 0..file_count {
            eprintln!("Receiving file {}/{}", index + 1, file_count);

            let path = receive_file(
                &mut stream,
                &receive_directory,
                &peer_id,
                session,
                index + 1 == file_count,
            )?;
            eprintln!("Saved to: {}", path.display());
        }

        Ok(())
    })
}
