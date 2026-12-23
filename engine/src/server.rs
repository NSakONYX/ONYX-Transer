use std::net::{TcpListener, TcpStream};
use std::io::Read;

pub fn start_server() -> std::io::Result<()> {
    let listener = TcpListener::bind("0.0.0.0:7878")?;

    println!("Server started on port 7878.");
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
    let mut buffer = [0u8; 4096];
    let mut received_data = Vec::new();

    loop {
        let bytes_read = stream.read(&mut buffer)?;

        if bytes_read == 0 {
            break;
        }

        received_data.extend_from_slice(&buffer[..bytes_read]);
    }

    println!(
        "Received message: {}",
        String::from_utf8_lossy(&received_data)
    );

    println!("Received bytes: {}", received_data.len());

    Ok(())
}