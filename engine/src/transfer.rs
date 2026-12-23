use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};

use crate::protocol::{FileHeader, send_header, receive_header};
use crate::progress::TransferProgress;

const BUFFER_SIZE: usize = 64 * 1024;
const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024 * 1024;

pub fn send_file(
    stream: &mut TcpStream,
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

    let header = FileHeader {
        filename,
        filesize,
    };

    send_header(stream, &header)?;

    let bytes_sent = copy_with_progress(
        &mut file,
        stream,
        filesize,
    )?;

    if bytes_sent != filesize {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Incomplete file transfer",
        ));
    }

    println!("Sent {} bytes.", bytes_sent);

    Ok(())
}

pub fn receive_file(
    stream: &mut TcpStream,
    directory: &Path,
) -> io::Result<PathBuf> {
    let header = receive_header(stream)?;

    validate_filename(&header.filename)?;
    validate_filesize(header.filesize)?;

    fs::create_dir_all(directory)?;

    let path = directory.join(&header.filename);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;

    println!("Receiving file: {}", header.filename);
    println!("File size: {} bytes", header.filesize);

    let result = (|| -> io::Result<()> {
        let bytes_received = copy_with_progress(
            stream,
            &mut file,
            header.filesize,
        )?;

        if bytes_received != header.filesize {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete file transfer",
            ));
        }

        file.flush()?;

        Ok(())
    })();

    drop(file);

    if let Err(error) = result {
        let _ = fs::remove_file(&path);
        return Err(error);
    }

    Ok(path)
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
    filesize: u64,
) -> io::Result<u64> {
    let mut buffer = vec![0u8; BUFFER_SIZE];
    let mut transferred = 0u64;

    let mut progress = TransferProgress::new(filesize);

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

        writer.write_all(&buffer[..bytes_read])?;

        transferred += bytes_read as u64;

        progress.update(bytes_read as u64);
    }

    progress.finish();

    Ok(transferred)
}