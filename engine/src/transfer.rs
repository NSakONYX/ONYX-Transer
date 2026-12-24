use std::fs::{self, File};
use std::io::{self, Read, Write};
use crate::approval;
use crate::file_limits::{validate_filename, validate_filesize};
use crate::tls::{ClientTls, ServerTls};
use std::path::{Path, PathBuf};
use sha2::{Digest, Sha256};

use crate::protocol::{
    FileHeader,
    TransferStatus,
    send_header,
    receive_header,
    send_status,
    expect_status,
};

use crate::events::{
    Direction,
    Event,
    TransferInfo,
    emit,
};

use crate::progress::TransferProgress;

const BUFFER_SIZE: usize = 64 * 1024;

pub fn send_file(
    stream: &mut ClientTls,
    path: &Path,
) -> io::Result<()> {
    let mut file = File::open(path)?;

    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid filename",
            )
        })?
        .to_string();

    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    let filesize = metadata.len();

    validate_filename(&filename)?;
    validate_filesize(filesize)?;

    let peer = stream.sock.peer_addr()?.to_string();

    let info = TransferInfo::new(
        &filename,
        filesize,
        Direction::Send,
        &peer,
    );

    let header = FileHeader {
        filename,
        filesize,
    };

    let result = (|| -> io::Result<[u8; 32]> {
        send_header(stream, &header)?;
        emit(Event::TransferAwaitingReceiver { transfer: &info });

        expect_status(stream, TransferStatus::Ready)?;
        emit(Event::TransferStarted { transfer: &info });

        let hash = copy_with_progress(
            &mut file,
            stream,
            &info,
        )?;

        stream.write_all(&hash)?;

        expect_status(
            stream,
            TransferStatus::Complete,
        )?;

        Ok(hash)
    })();

    match result {
        Ok(hash) => {
            emit(Event::TransferCompleted {
                transfer: &info,
                sha256: &hash_to_hex(&hash),
            });

            Ok(())
        }

        Err(error) => {
            emit(Event::TransferFailed {
                transfer: &info,
                message: &error.to_string(),
            });

            Err(error)
        }
    }
}

pub fn receive_file(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
) -> io::Result<PathBuf> {
    match receive_file_inner(stream, directory, peer_id) {
        Ok(path) => Ok(path),

        Err(error) => {
            let _ = send_status(
                stream,
                TransferStatus::Rejected,
            );

            Err(error)
        }
    }
}

fn receive_file_inner(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
) -> io::Result<PathBuf> {
    let header = receive_header(stream)?;

    validate_filename(&header.filename)?;
    validate_filesize(header.filesize)?;

    approval::request(
        peer_id,
        &header.filename,
        header.filesize,
    )?;

    let peer = stream.sock.peer_addr()?.to_string();

    let mut info = TransferInfo::new(
        &header.filename,
        header.filesize,
        Direction::Receive,
        &peer,
    );
    info.peer_id = Some(peer_id.to_owned());

    let path = directory.join(&header.filename);
    let result = (|| -> io::Result<[u8; 32]> {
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

        emit(Event::TransferStarted { transfer: &info });
        send_status(stream, TransferStatus::Ready)?;

        let calculated_hash = copy_with_progress(stream, &mut file, &info)?;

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
        file.persist_noclobber(&path).map_err(io::Error::from)?;
        send_status(stream, TransferStatus::Complete)?;

        Ok(calculated_hash)
    })();

    match result {
        Ok(hash) => {
            emit(Event::TransferCompleted {
                transfer: &info,
                sha256: &hash_to_hex(&hash),
            });

            Ok(path)
        }

        Err(error) => {
            emit(Event::TransferFailed {
                transfer: &info,
                message: &error.to_string(),
            });

            Err(error)
        }
    }
}

fn copy_with_progress(
    reader: &mut impl Read,
    writer: &mut impl Write,
    info: &TransferInfo,
) -> io::Result<[u8; 32]> {
    let filesize = info.total_bytes;

    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut transferred = 0u64;

    let mut progress = TransferProgress::new(info);
    let mut hasher = Sha256::new();

    while transferred < filesize {
        let remaining = filesize - transferred;

        let bytes_to_read =
            remaining.min(BUFFER_SIZE as u64) as usize;

        let bytes_read = match reader.read(&mut buffer[..bytes_to_read]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };

        if bytes_read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete file transfer",
            ));
        }

        let chunk = &buffer[..bytes_read];

        writer.write_all(chunk)?;

        hasher.update(chunk);

        transferred += bytes_read as u64;

        progress.update(bytes_read as u64);
    }

    progress.finish();

    Ok(hasher.finalize().into())
}

fn hash_to_hex(hash: &[u8; 32]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(hash.len() * 2);
    for &byte in hash {
        hex.push(char::from(HEX_DIGITS[(byte >> 4) as usize]));
        hex.push(char::from(HEX_DIGITS[(byte & 0x0f) as usize]));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_integrity() {
        let mut source = &b"abc"[..];
        let mut destination = Vec::new();

        let info = TransferInfo::new(
            "test.txt",
            3,
            Direction::Send,
            "test",
        );

        let hash = copy_with_progress(
            &mut source,
            &mut destination,
            &info,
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
        let info = TransferInfo::new("test.txt", 3, Direction::Send, "test");

        copy_with_progress(&mut source, &mut destination, &info).unwrap();

        assert_eq!(destination, b"abc");
        assert_eq!(source.source, b"following-data");
    }

    #[test]
    fn incomplete_transfer() {
        let mut source = &b"abc"[..];
        let mut destination = Vec::new();

        let info = TransferInfo::new(
            "test.txt",
            10,
            Direction::Send,
            "test",
        );

        let result = copy_with_progress(
            &mut source,
            &mut destination,
            &info,
        );

        assert!(result.is_err());
    }
}
