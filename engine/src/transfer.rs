use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use crate::approval;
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
const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024 * 1024;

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

    let filesize = file.metadata()?.len();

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

    emit(Event::TransferStarted {
        transfer: &info,
    });

    let result = (|| -> io::Result<[u8; 32]> {
        send_header(stream, &header)?;

        expect_status(
            stream,
            TransferStatus::Ready,
        )?;

        let (_, hash) = copy_with_progress(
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
        Ok(path) => {
            send_status(
                stream,
                TransferStatus::Complete,
            )?;

            Ok(path)
        }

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

    let info = TransferInfo::new(
        &header.filename,
        header.filesize,
        Direction::Receive,
        &peer,
    );

    fs::create_dir_all(directory)?;

    let path = directory.join(&header.filename);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;

    emit(Event::TransferStarted {
        transfer: &info,
    });

    let result = (|| -> io::Result<[u8; 32]> {
        send_status(stream, TransferStatus::Ready)?;

        let (_, calculated_hash) = copy_with_progress(
            stream,
            &mut file,
            &info,
        )?;

        let mut received_hash = [0u8; 32];

        stream.read_exact(&mut received_hash)?;

        if calculated_hash != received_hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SHA-256 integrity verification failed",
            ));
        }

        file.flush()?;
        file.sync_all()?;

        Ok(calculated_hash)
    })();

    drop(file);

    match result {
        Ok(hash) => {
            emit(Event::TransferCompleted {
                transfer: &info,
                sha256: &hash_to_hex(&hash),
            });

            Ok(path)
        }

        Err(error) => {
            let _ = fs::remove_file(&path);

            emit(Event::TransferFailed {
                transfer: &info,
                message: &error.to_string(),
            });

            Err(error)
        }
    }
}

fn validate_filename(filename: &str) -> io::Result<()> {
    let valid_characters = filename.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '.' | '_' | '-' | ' ')
    });

    let stem = filename
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();

    let reserved_names = [
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5",
        "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5",
        "LPT6", "LPT7", "LPT8", "LPT9",
    ];

    if filename.is_empty()
        || filename.starts_with('.')
        || filename.ends_with('.')
        || filename.ends_with(' ')
        || !valid_characters
        || reserved_names.contains(&stem.as_str())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsafe filename",
        ));
    }

    Ok(())
}

fn validate_filesize(filesize: u64) -> io::Result<()> {
    if filesize > MAX_FILE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "File exceeds size limit",
        ));
    }

    Ok(())
}

fn copy_with_progress(
    reader: &mut impl Read,
    writer: &mut impl Write,
    info: &TransferInfo,
) -> io::Result<(u64, [u8; 32])> {
    let filesize = info.total_bytes;

    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut transferred = 0u64;

    let mut progress = TransferProgress::new(info);
    let mut hasher = Sha256::new();

    while transferred < filesize {
        let remaining = filesize - transferred;

        let bytes_to_read =
            remaining.min(BUFFER_SIZE as u64) as usize;

        let bytes_read =
            reader.read(&mut buffer[..bytes_to_read])?;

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

    let hash: [u8; 32] = hasher.finalize().into();

    Ok((transferred, hash))
}

fn hash_to_hex(hash: &[u8; 32]) -> String {
    hash.iter()
        .map(|byte| format!("{:02x}", byte))
        .collect::<Vec<_>>()
        .join("")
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

        let (bytes, hash) = copy_with_progress(
            &mut source,
            &mut destination,
            &info,
        )
        .unwrap();

        assert_eq!(bytes, 3);

        assert_eq!(destination.as_slice(), b"abc");

        assert_eq!(
            hash_to_hex(&hash),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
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