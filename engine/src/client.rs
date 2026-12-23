use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::protocol::{
    TransferStatus,
    send_session_header,
    expect_status,
};

use crate::tls;
use crate::transfer::send_file;

pub fn start_client(
    address: &str,
    filepaths: &[String],
) -> std::io::Result<()> {
    let socket = TcpStream::connect(address)?;

    socket.set_read_timeout(
        Some(Duration::from_secs(120)),
    )?;

    socket.set_write_timeout(
        Some(Duration::from_secs(30)),
    )?;

    let mut stream = tls::connect(socket)?;

    eprintln!(
        "Encrypted connection established: {}",
        address
    );

    send_session_header(
        &mut stream,
        filepaths.len(),
    )?;

    expect_status(
        &mut stream,
        TransferStatus::Ready,
    )?;

    for (index, filepath) in filepaths.iter().enumerate() {
        eprintln!(
            "Sending file {}/{}: {}",
            index + 1,
            filepaths.len(),
            filepath
        );

        send_file(
            &mut stream,
            Path::new(filepath),
        )?;
    }

    eprintln!("All files transferred successfully.");

    Ok(())
}