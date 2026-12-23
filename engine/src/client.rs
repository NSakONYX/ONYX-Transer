use std::net::TcpStream;
use std::path::Path;

use crate::transfer::send_file;

pub fn start_client(
    address: &str,
    filepath: &str,
) -> std::io::Result<()> {
    let mut stream = TcpStream::connect(address)?;

    println!("Connected to server: {}", address);

    send_file(&mut stream, Path::new(filepath))?;

    println!("File data sent successfully.");

    Ok(())
}