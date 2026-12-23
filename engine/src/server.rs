use std::net::TcpListener;
use std::io::Read;

pub fn start_server() -> std::io::Result<()> {
    let listener = TcpListener::bind("0.0.0.0:7878")?;

    println!("Server started on port 7878.");
    println!("Waiting for connection...");

    let (mut stream, address) = listener.accept()?;

    println!("Connected device: {}", address);

    let mut buffer = [0u8; 1024];

    let bytes_read = stream.read(&mut buffer)?;

    println!(
        "Received message: {}",
        String::from_utf8_lossy(&buffer[..bytes_read])
    );

    Ok(())
}