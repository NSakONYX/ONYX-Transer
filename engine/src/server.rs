use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::discovery::start_discovery_responder;
use crate::transfer::receive_file;

pub fn start_server() -> std::io::Result<()> {
    let listener = TcpListener::bind("0.0.0.0:7878")?;

    let _discovery_thread = start_discovery_responder(7878)?;

    println!("TCP server started on port 7878.");
    println!("UDP discovery started on port 7879.");
    println!("Waiting for connections...");

    loop {
        match listener.accept() {
            Ok((stream, address)) => {
                println!("\nConnected device: {}", address);

                if let Err(error) = handle_client(stream) {
                    println!("Client error: {}", error);
                }

                println!("Device disconnected: {}", address);
            }

            Err(error) => {
                println!("Connection error: {}", error);
            }
        }
    }
}

fn handle_client(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(
        Some(Duration::from_secs(30)),
    )?;

    stream.set_write_timeout(
        Some(Duration::from_secs(30)),
    )?;

    let path = receive_file(
        &mut stream,
        Path::new("received"),
    )?;

    println!("File received successfully.");
    println!("Saved to: {}", path.display());

    Ok(())
}