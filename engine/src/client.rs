use std::net::TcpStream;
use std::io::Write;

pub fn start_client(address: &str) -> std::io::Result<()> {
    let mut stream = TcpStream::connect(address)?;

    println!("Connected to server: {}", address);

    let message = "Hello from ONYX-Transfer!";

    stream.write_all(message.as_bytes())?;

    println!("Message sent successfully.");

    Ok(())
}