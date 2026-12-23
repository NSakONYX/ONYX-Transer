use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::protocol::{
    TransferStatus,
    send_session_header,
    expect_status,
};

use crate::transfer::send_file;

pub fn start_client(
    address: &str,
    filepaths: &[String],
) -> std::io::Result<()> {
    let mut stream = TcpStream::connect(address)?;

    stream.set_read_timeout(
        Some(Duration::from_secs(120)),
    )?;

    stream.set_write_timeout(
        Some(Duration::from_secs(30)),
    )?;

    println!("Connected to server: {}", address);

    send_session_header(
        &mut stream,
        filepaths.len(),
    )?;

    expect_status(
        &mut stream,
        TransferStatus::Ready,
    )?;

    println!(
        "Starting transfer of {} file(s).",
        filepaths.len()
    );

    for (index, filepath) in filepaths.iter().enumerate() {
        println!(
            "\nSending file {}/{}: {}",
            index + 1,
            filepaths.len(),
            filepath
        );

        send_file(
            &mut stream,
            Path::new(filepath),
        )?;

        println!("File transferred successfully.");
    }

    println!("\nAll files transferred successfully.");

    Ok(())
}