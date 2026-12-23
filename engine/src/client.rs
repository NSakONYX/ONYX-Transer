use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::transfer::send_file;

pub fn start_client(
    address: &str,
    filepath: &str,
) -> std::io::Result<()> {
    let mut stream = TcpStream::connect(address)?;

    stream.set_read_timeout(
        Some(Duration::from_secs(120)),
    )?;

    stream.set_write_timeout(
        Some(Duration::from_secs(30)),
    )?;

    println!("Connected to server: {}", address);

    send_file(&mut stream, Path::new(filepath))?;

    println!("File transferred successfully.");

    Ok(())
}