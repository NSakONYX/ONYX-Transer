use std::fs;
use std::io::{self, Read, Write};
use crate::approval;
use crate::file_limits::{validate_filename, validate_filesize};
use crate::session::Session;
use crate::tls::ServerTls;
use std::path::{Path, PathBuf};
use sha2::{Digest, Sha256};

use crate::protocol::{
    TransferStatus,
    receive_header,
    send_status,
};

use crate::events::{
    Direction,
    Event,
    TransferInfo,
    emit,
};

use crate::progress::TransferProgress;

pub const BUFFER_SIZE: usize = 64 * 1024;

pub fn receive_file(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
    session: &Session,
    last: bool,
) -> io::Result<PathBuf> {
    session.check()?;
    let header = receive_header(stream)
        .and_then(|header| {
            validate_filename(&header.filename)?;
            validate_filesize(header.filesize)?;
            Ok(header)
        })
        .inspect_err(|error| {
            if !session.finish() && !is_interruption(error) {
                let _ = send_status(stream, TransferStatus::Rejected);
            }
        })?;

    let peer = stream.sock.peer_addr()?.to_string();

    let mut info = TransferInfo::new(
        session.id,
        &header.filename,
        header.filesize,
        Direction::Receive,
        &peer,
    );
    info.peer_id = Some(peer_id.to_owned());

    let path = directory.join(&header.filename);
    let mut approved = false;
    let result = (|| -> io::Result<[u8; 32]> {
        approval::request(session, stream, peer_id, &header.filename, header.filesize, directory, false)?;
        approved = true;
        session.check()?;

        fs::create_dir_all(directory)?;
        match path.symlink_metadata() {
            Ok(_) => return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Destination already exists: {}", path.display()),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let mut file = tempfile::Builder::new()
            .prefix(".onyx-")
            .suffix(".part")
            .tempfile_in(directory)?;

        emit(Event::TransferStarted { transfer: &info, offset: 0 });
        send_status(stream, TransferStatus::Ready)?;

        let calculated_hash = copy_with_progress(stream, &mut file, &info, || session.check())?;

        let mut received_hash = [0u8; 32];
        stream.read_exact(&mut received_hash)?;

        if calculated_hash != received_hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SHA-256 integrity verification failed",
            ));
        }

        file.flush()?;
        file.as_file().sync_all()?;
        session.commit(last, || {
            file.persist_noclobber(&path).map_err(io::Error::from)?;
            Ok(())
        })?;

        Ok(calculated_hash)
    })();

    match result {
        Ok(hash) => {
            let acknowledgement = send_status(stream, TransferStatus::Complete);
            emit(Event::TransferCompleted {
                transfer: &info,
                sha256: &hash_to_hex(&hash),
            });
            acknowledgement?;
            Ok(path)
        }

        Err(error) => {
            // The temporary file has been dropped before publishing the outcome.
            let cancelled = session.finish();
            if approved || cancelled {
                emit_failure(&info, &error, cancelled);
            }
            if !cancelled && !is_interruption(&error) {
                let _ = send_status(stream, TransferStatus::Rejected);
            }
            Err(error)
        }
    }
}

pub fn is_interruption(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
    )
}

pub fn emit_failure(info: &TransferInfo, error: &io::Error, cancelled: bool) {
    if cancelled {
        emit(Event::TransferCancelled { transfer: info });
    } else if is_interruption(error) {
        emit(Event::TransferInterrupted {
            transfer: info,
            message: &error.to_string(),
        });
    } else {
        emit(Event::TransferFailed {
            transfer: info,
            message: &error.to_string(),
        });
    }
}

fn copy_with_progress(
    reader: &mut impl Read,
    writer: &mut impl Write,
    info: &TransferInfo,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    copy_range(reader, writer, info, &mut hasher, 0, |_, _, _| check())?;
    Ok(hasher.finalize().into())
}

pub fn copy_range<W: Write>(
    reader: &mut impl Read,
    writer: &mut W,
    info: &TransferInfo,
    hasher: &mut Sha256,
    offset: u64,
    mut checkpoint: impl FnMut(&mut W, u64, &Sha256) -> io::Result<()>,
) -> io::Result<()> {
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut transferred = offset;
    let mut progress = TransferProgress::new(info, offset);

    while transferred < info.total_bytes {
        checkpoint(writer, transferred, hasher)?;
        let remaining = info.total_bytes - transferred;

        let bytes_to_read =
            remaining.min(BUFFER_SIZE as u64) as usize;

        let bytes_read = match reader.read(&mut buffer[..bytes_to_read]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };

        if bytes_read == 0 {
            return Err(io::Error::new(
                match info.direction {
                    Direction::Send => io::ErrorKind::InvalidData,
                    Direction::Receive => io::ErrorKind::UnexpectedEof,
                },
                "Incomplete file transfer",
            ));
        }

        let chunk = &buffer[..bytes_read];

        writer.write_all(chunk)?;

        hasher.update(chunk);

        transferred += bytes_read as u64;

        progress.update(bytes_read as u64);
    }

    checkpoint(writer, transferred, hasher)?;
    progress.finish();
    Ok(())
}

pub fn hash_to_hex(hash: &[u8; 32]) -> String {
    crate::resume_store::hex(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_integrity() {
        let mut source = &b"abc"[..];
        let mut destination = Vec::new();

        let info = TransferInfo::new(
            1,
            "test.txt",
            3,
            Direction::Send,
            "test",
        );

        let hash = copy_with_progress(
            &mut source,
            &mut destination,
            &info,
            || Ok(()),
        )
        .unwrap();

        assert_eq!(destination.as_slice(), b"abc");

        assert_eq!(
            hash_to_hex(&hash),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn interrupted_read_is_retried() {
        struct InterruptedReader<'a> {
            source: &'a [u8],
            interrupted: bool,
        }

        impl Read for InterruptedReader<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                self.source.read(buffer)
            }
        }

        let mut source = InterruptedReader {
            source: b"abcfollowing-data",
            interrupted: false,
        };
        let mut destination = Vec::new();
        let info = TransferInfo::new(1, "test.txt", 3, Direction::Send, "test");

        copy_with_progress(&mut source, &mut destination, &info, || Ok(())).unwrap();

        assert_eq!(destination, b"abc");
        assert_eq!(source.source, b"following-data");
    }

    #[test]
    fn incomplete_transfer() {
        let mut source = &b"abc"[..];
        let mut destination = Vec::new();

        let info = TransferInfo::new(
            1,
            "test.txt",
            10,
            Direction::Send,
            "test",
        );

        let result = copy_with_progress(
            &mut source,
            &mut destination,
            &info,
            || Ok(()),
        );

        assert!(result.is_err());
    }

    #[test]
    fn streams_only_the_tail_of_a_large_file() {
        let offset = 5 * 1024_u64.pow(3) + 1;
        let mut source = &b"tail"[..];
        let mut destination = Vec::new();
        let mut hasher = Sha256::new();
        let info = TransferInfo::new(1, "large.bin", offset + 4, Direction::Receive, "test");
        let mut checkpoints = Vec::new();
        copy_range(&mut source, &mut destination, &info, &mut hasher, offset, |_, position, _| {
            checkpoints.push(position);
            Ok(())
        }).unwrap();
        assert_eq!(destination, b"tail");
        assert_eq!(checkpoints, [offset, offset + 4]);
    }
}
