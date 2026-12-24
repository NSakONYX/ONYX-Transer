use std::io::{self, Read, Write};

const MAGIC_BYTES: &[u8; 4] = b"ONX4";
const SESSION_MAGIC: &[u8; 4] = b"ONB4";
use crate::file_limits::MAX_FILENAME_LENGTH;
const FILE_HEADER_SIZE: usize = 14;
const MAX_FILES_PER_SESSION: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub filename: String,
    pub filesize: u64,
}

pub fn send_header(
    stream: &mut impl Write,
    header: &FileHeader,
) -> io::Result<()> {
    let filename_bytes = header.filename.as_bytes();

    if filename_bytes.is_empty()
        || filename_bytes.len() > MAX_FILENAME_LENGTH
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid filename length",
        ));
    }

    let filename_length = filename_bytes.len() as u16;
    let header_end = FILE_HEADER_SIZE + filename_bytes.len();
    let mut buffer = [0; FILE_HEADER_SIZE + MAX_FILENAME_LENGTH];
    buffer[..4].copy_from_slice(MAGIC_BYTES);
    buffer[4..6].copy_from_slice(&filename_length.to_be_bytes());
    buffer[6..FILE_HEADER_SIZE].copy_from_slice(&header.filesize.to_be_bytes());
    buffer[FILE_HEADER_SIZE..header_end].copy_from_slice(filename_bytes);

    stream.write_all(&buffer[..header_end])
}

pub fn receive_header(
    stream: &mut impl Read,
) -> io::Result<FileHeader> {
    let mut magic = [0u8; 4];
    let mut filename_length = [0u8; 2];
    let mut filesize = [0u8; 8];

    stream.read_exact(&mut magic)?;

    if &magic != MAGIC_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid protocol signature",
        ));
    }

    stream.read_exact(&mut filename_length)?;
    stream.read_exact(&mut filesize)?;

    let filename_length =
        u16::from_be_bytes(filename_length) as usize;

    let filesize = u64::from_be_bytes(filesize);

    if filename_length == 0
        || filename_length > MAX_FILENAME_LENGTH
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid filename length",
        ));
    }

    let mut filename_buffer = vec![0u8; filename_length];

    stream.read_exact(&mut filename_buffer)?;

    let filename = String::from_utf8(filename_buffer)
        .map_err(|error| {
            io::Error::new(io::ErrorKind::InvalidData, error)
        })?;

    Ok(FileHeader {
        filename,
        filesize,
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let original = FileHeader {
            filename: String::from("photo.png"),
            filesize: 2048,
        };

        let mut buffer = Vec::new();

        send_header(&mut buffer, &original).unwrap();

        let mut data = buffer.as_slice();

        let received = receive_header(&mut data).unwrap();

        assert_eq!(original, received);
        assert_eq!(buffer, b"ONX4\0\x09\0\0\0\0\0\0\x08\0photo.png");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TransferStatus {
    Rejected = 0,
    Ready = 1,
    Complete = 2,
}

pub fn send_status(
    stream: &mut impl Write,
    status: TransferStatus,
) -> io::Result<()> {
    stream.write_all(&[status as u8])?;
    stream.flush()
}

pub fn expect_status(
    stream: &mut impl Read,
    expected: TransferStatus,
) -> io::Result<()> {
    let mut buffer = [0u8; 1];

    stream.read_exact(&mut buffer)?;

    if buffer[0] == TransferStatus::Rejected as u8 {
        return Err(io::Error::other("Transfer rejected by receiver"));
    }

    if buffer[0] != expected as u8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected transfer status",
        ));
    }

    Ok(())
}

pub fn send_session_header(
    stream: &mut impl Write,
    file_count: usize,
) -> io::Result<()> {
    if file_count == 0
        || file_count > MAX_FILES_PER_SESSION
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid file count",
        ));
    }

    let mut buffer = [0; 6];
    buffer[..4].copy_from_slice(SESSION_MAGIC);
    buffer[4..].copy_from_slice(&(file_count as u16).to_be_bytes());

    stream.write_all(&buffer)
}

pub fn receive_session_header(
    stream: &mut impl Read,
) -> io::Result<usize> {
    let mut magic = [0u8; 4];
    let mut file_count = [0u8; 2];

    stream.read_exact(&mut magic)?;

    if &magic != SESSION_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid session signature",
        ));
    }

    stream.read_exact(&mut file_count)?;

    let file_count =
        u16::from_be_bytes(file_count) as usize;

    if file_count == 0
        || file_count > MAX_FILES_PER_SESSION
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid file count",
        ));
    }

    Ok(file_count)
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn session_header_roundtrip() {
        let mut buffer = Vec::new();

        send_session_header(&mut buffer, 3).unwrap();

        let mut data = buffer.as_slice();

        let count =
            receive_session_header(&mut data).unwrap();

        assert_eq!(count, 3);
        assert_eq!(buffer, b"ONB4\0\x03");
    }

    #[test]
    fn empty_session_rejected() {
        let mut buffer = Vec::new();

        assert!(
            send_session_header(&mut buffer, 0).is_err()
        );
    }

    #[test]
    fn oversized_session_rejected() {
        let mut buffer = Vec::new();

        assert!(
            send_session_header(&mut buffer, 257).is_err()
        );
    }
}
