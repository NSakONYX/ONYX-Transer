use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::events::Direction;
use crate::protocol::{TransferStatus, expect_status, send_session_header};
use crate::session::{Session, Transport};
use crate::tls;
use crate::transfer::send_file;

pub fn start_client(
    address: &str,
    filepaths: &[String],
) -> std::io::Result<()> {
    let mut socket = Transport::new(
        TcpStream::connect(address)?,
        Duration::from_secs(120),
        Duration::from_secs(30),
    )?;

    let peer = socket.peer_addr()?.to_string();
    let session = Session::register(&mut socket)?;
    session.execute(Direction::Send, filepaths.len(), &peer, move |session| {
        let mut stream = tls::connect(socket)?;
        eprintln!("Encrypted connection established: {}", address);

        send_session_header(&mut stream, filepaths.len())?;
        expect_status(&mut stream, TransferStatus::Ready)?;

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
                session,
                index + 1 == filepaths.len(),
            )?;
        }

        eprintln!("All files transferred successfully.");
        Ok(())
    })
}
