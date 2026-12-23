use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::discovery::start_discovery_responder;

use crate::protocol::{
    TransferStatus,
    receive_session_header,
    send_status,
};

use crate::transfer::receive_file;

const MAX_CONNECTIONS: usize = 4;
const TCP_PORT: u16 = 7878;

pub fn start_server() -> io::Result<()> {
    let listener = TcpListener::bind(
        ("0.0.0.0", TCP_PORT),
    )?;

    let _discovery_thread =
        start_discovery_responder(TCP_PORT)?;

    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    println!("TCP server started on port {}.", TCP_PORT);
    println!("UDP discovery started on port 7879.");
    println!("Maximum connections: {}", MAX_CONNECTIONS);
    println!("Waiting for connections...");

    loop {
        match listener.accept() {
            Ok((mut stream, address)) => {
                cleanup_workers(&mut workers);

                if workers.len() >= MAX_CONNECTIONS {
                    println!(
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

                println!("\nConnected device: {}", address);

                let worker = thread::Builder::new()
                    .name(format!("recv-{}", address))
                    .spawn(move || {
                        if let Err(error) = handle_client(stream) {
                            println!(
                                "[{}] Client error: {}",
                                address,
                                error
                            );
                        }

                        println!(
                            "[{}] Device disconnected.",
                            address
                        );
                    });

                match worker {
                    Ok(handle) => {
                        workers.push(handle);

                        println!(
                            "Active connections: {}/{}",
                            workers.len(),
                            MAX_CONNECTIONS
                        );
                    }

                    Err(error) => {
                        println!(
                            "Failed to create worker: {}",
                            error
                        );
                    }
                }
            }

            Err(error) => {
                println!("Connection error: {}", error);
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
                println!("Worker terminated unexpectedly.");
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

    println!("Incoming session: {} file(s).", file_count);

    for index in 0..file_count {
        println!(
            "\nReceiving file {}/{}",
            index + 1,
            file_count
        );

        let path = receive_file(
            &mut stream,
            Path::new("received"),
        )?;

        println!("Saved to: {}", path.display());
    }

    println!("Transfer session completed.");

    Ok(())
}