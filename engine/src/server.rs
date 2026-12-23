use std::io;
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use std::path::PathBuf;

use crate::discovery::start_discovery_responder;

use crate::protocol::{
    TransferStatus,
    receive_session_header,
    send_status,
};

use crate::transfer::receive_file;
use crate::events::{Event, emit};

const MAX_CONNECTIONS: usize = 4;
const TCP_PORT: u16 = 7878;

pub fn start_server() -> io::Result<()> {
    let listener = TcpListener::bind(
        ("0.0.0.0", TCP_PORT),
    )?;

    let _discovery_thread =
        start_discovery_responder(TCP_PORT)?;

    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    emit(Event::ServerStarted {
        tcp_port: TCP_PORT,
        discovery_port: 7879,
        max_connections: MAX_CONNECTIONS,
    });

    eprintln!("TCP server started on port {}.", TCP_PORT);
    eprintln!("UDP discovery started on port 7879.");
    eprintln!("Maximum connections: {}", MAX_CONNECTIONS);
    eprintln!("Waiting for connections...");

    loop {
        match listener.accept() {
            Ok((mut stream, address)) => {
                cleanup_workers(&mut workers);

                if workers.len() >= MAX_CONNECTIONS {
                    eprintln!(
                        "Connection rejected: {} - server busy",
                        address
                    );

                    let _ = stream.set_write_timeout(
                        Some(Duration::from_secs(1)),
                    );

                    let _ = send_status(
                        &mut stream,
                        TransferStatus::Rejected,
                    );

                    continue;
                }

                eprintln!("\nConnected device: {}", address);

                let worker = thread::Builder::new()
                    .name(format!("recv-{}", address))
                    .spawn(move || {
                        if let Err(error) = handle_client(stream) {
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

                        eprintln!(
                            "Active connections: {}/{}",
                            workers.len(),
                            MAX_CONNECTIONS
                        );
                    }

                    Err(error) => {
                        eprintln!(
                            "Failed to create worker: {}",
                            error
                        );
                    }
                }
            }

            Err(error) => {
                eprintln!("Connection error: {}", error);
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

fn handle_client(mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(
        Some(Duration::from_secs(30)),
    )?;

    stream.set_write_timeout(
        Some(Duration::from_secs(30)),
    )?;

    let receive_directory = std::env::var_os(
        "ONYX_RECEIVE_DIRECTORY",
    )
    .map(PathBuf::from)
    .unwrap_or_else(|| PathBuf::from("received"));

    let file_count = match receive_session_header(&mut stream) {
        Ok(count) => count,

        Err(error) => {
            let _ = send_status(
                &mut stream,
                TransferStatus::Rejected,
            );

            return Err(error);
        }
    };

    send_status(
        &mut stream,
        TransferStatus::Ready,
    )?;

    eprintln!("Incoming session: {} file(s).", file_count);

    for index in 0..file_count {
        eprintln!(
            "\nReceiving file {}/{}",
            index + 1,
            file_count
        );

        let path = receive_file(
            &mut stream,
            &receive_directory,
        )?;

        eprintln!("Saved to: {}", path.display());
    }

    eprintln!("Transfer session completed.");

    Ok(())
}