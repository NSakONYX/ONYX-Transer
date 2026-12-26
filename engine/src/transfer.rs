use std::fs;
use std::io::{self, Read, Write};
use crate::approval::{self, Contents, Offer};
use crate::diagnostics::{self, Stage, timed};
use crate::file_limits::{validate_filename, validate_filesize};
use crate::folder_staging::require_bytes;
use crate::session::{Session, is_pause};
use crate::tls::ServerTls;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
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
    plain_path,
};

use crate::progress::TransferProgress;

pub const BUFFER_SIZE: usize = 256 * 1024;
/// Keeps progress and checkpoints regular when data arrives slowly.
const FILL_LIMIT: Duration = Duration::from_millis(100);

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

    let mut approved = false;
    let result = (|| -> io::Result<([u8; 32], PathBuf)> {
        let directory = approval::request(session, stream, &Offer {
            peer_id,
            filename: &header.filename,
            total_bytes: header.filesize,
            receive_directory: directory,
            resuming: false,
            contents: Contents::File,
        })?.place.of_file(&header.filename);
        approved = true;
        session.check()?;
        require_bytes(&directory, header.filesize).map_err(|failure| failure.error)?;

        let path = directory.join(&header.filename);
        fs::create_dir_all(&directory)?;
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
            .tempfile_in(&directory)?;

        emit(Event::TransferStarted {
            transfer: &info,
            offset: 0,
            files_done: None,
            reused_bytes: None,
        });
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

        Ok((calculated_hash, directory))
    })();

    match result {
        Ok((hash, directory)) => {
            let acknowledgement = send_status(stream, TransferStatus::Complete);
            emit(Event::TransferCompleted {
                transfer: &info,
                sha256: Some(&hash_to_hex(&hash)),
                location: plain_path(&directory).as_deref(),
            });
            acknowledgement?;
            Ok(directory.join(&info.filename))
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

/// The text of an error for the user. The system and the TLS library have their own
/// words for every way in which a connection can end.
pub fn describe(error: &io::Error) -> String {
    if is_pause(error) || !is_interruption(error) {
        return error.to_string();
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            "The other device did not answer in time.".to_owned()
        }
        _ => "The connection to the other device was lost.".to_owned(),
    }
}

pub fn emit_failure(info: &TransferInfo, error: &io::Error, cancelled: bool) {
    diagnostics::report_steps(info);
    if cancelled {
        emit(Event::TransferCancelled { transfer: info });
    } else if is_pause(error) {
        emit(Event::TransferPaused { transfer: info });
    } else if is_interruption(error) {
        eprintln!("Transfer interrupted: {error}");
        emit(Event::TransferInterrupted {
            transfer: info,
            message: &describe(error),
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
    copy_range(reader, writer, info, &mut hasher, 0, |_, _| check())?;
    Ok(hasher.finalize().into())
}

/// Read until the buffer is full. A TLS stream returns at most one record at a
/// time, and writing every record to the disk separately is slow. An error is
/// returned beside the data that arrived before it.
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> (usize, Option<io::Error>) {
    let start = Instant::now();
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(bytes) => filled += bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return (filled, Some(error)),
        }
        if start.elapsed() >= FILL_LIMIT {
            break;
        }
    }
    (filled, None)
}

pub fn copy_range(
    reader: &mut impl Read,
    writer: &mut impl Write,
    info: &TransferInfo,
    hasher: &mut Sha256,
    offset: u64,
    checkpoint: impl FnMut(u64, &Sha256) -> io::Result<()>,
) -> io::Result<()> {
    let mut progress = TransferProgress::new(info, offset);
    copy_file(reader, writer, &mut progress, hasher, offset..info.total_bytes, checkpoint)?;
    progress.finish();
    Ok(())
}

/// Copy the given range of one file. Its progress can be a part of a folder.
pub fn copy_file(
    reader: &mut impl Read,
    writer: &mut impl Write,
    progress: &mut TransferProgress<'_>,
    hasher: &mut Sha256,
    range: Range<u64>,
    mut checkpoint: impl FnMut(u64, &Sha256) -> io::Result<()>,
) -> io::Result<()> {
    let direction = progress.direction();
    let (reading, writing) = match direction {
        Direction::Send => (Stage::DiskRead, Stage::TlsWrite),
        Direction::Receive => (Stage::TlsRead, Stage::DiskWrite),
    };
    let size = range.end - range.start;
    let mut buffer = vec![0u8; size.min(BUFFER_SIZE as u64) as usize];
    let mut transferred = range.start;
    let mut failure = None;

    while transferred < range.end {
        checkpoint(transferred, hasher)?;
        if let Some(error) = failure {
            return Err(error);
        }
        let remaining = range.end - transferred;

        let bytes_to_read =
            remaining.min(BUFFER_SIZE as u64) as usize;

        let (bytes_read, error) = timed(reading, || fill(reader, &mut buffer[..bytes_to_read]));

        if bytes_read == 0 {
            return Err(error.unwrap_or_else(|| io::Error::new(
                match direction {
                    Direction::Send => io::ErrorKind::InvalidData,
                    Direction::Receive => io::ErrorKind::UnexpectedEof,
                },
                "Incomplete file transfer",
            )));
        }
        failure = error;

        let chunk = &buffer[..bytes_read];

        timed(writing, || writer.write_all(chunk))?;

        timed(Stage::Hash, || hasher.update(chunk));

        transferred += bytes_read as u64;

        progress.update(bytes_read as u64);
    }

    checkpoint(transferred, hasher)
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
    fn small_records_are_written_together_even_before_an_error() {
        struct Records(usize);

        impl Read for Records {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                self.0 -= 1;
                buffer[..1000].fill(7);
                Ok(1000)
            }
        }

        struct Writes(Vec<usize>);

        impl Write for Writes {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                assert!(data.iter().all(|byte| *byte == 7));
                self.0.push(data.len());
                Ok(data.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut destination = Writes(Vec::new());
        let mut hasher = Sha256::new();
        let info = TransferInfo::new(1, "test.bin", 10_000, Direction::Receive, "test");
        let mut position = 0;
        let error = copy_range(&mut Records(3), &mut destination, &info, &mut hasher, 0, |bytes, _| {
            position = bytes;
            Ok(())
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(destination.0, [3000]);
        assert_eq!(position, 3000);
        assert_eq!(hasher.finalize(), Sha256::digest([7; 3000]));
    }

    #[test]
    fn streams_only_the_tail_of_a_large_file() {
        let offset = 5 * 1024_u64.pow(3) + 1;
        let mut source = &b"tail"[..];
        let mut destination = Vec::new();
        let mut hasher = Sha256::new();
        let info = TransferInfo::new(1, "large.bin", offset + 4, Direction::Receive, "test");
        let mut checkpoints = Vec::new();
        copy_range(&mut source, &mut destination, &info, &mut hasher, offset, |position, _| {
            checkpoints.push(position);
            Ok(())
        }).unwrap();
        assert_eq!(destination, b"tail");
        assert_eq!(checkpoints, [offset, offset + 4]);
    }
}
