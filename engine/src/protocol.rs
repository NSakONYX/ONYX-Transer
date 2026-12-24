use std::io::{self, Read, Write};

const MAGIC_BYTES: &[u8; 4] = b"ONX4";
const SESSION_MAGIC: &[u8; 4] = b"ONB4";
const RESUME_SESSION_MAGIC: &[u8; 4] = b"ONB5";
use crate::file_limits::MAX_FILENAME_LENGTH;
const FILE_HEADER_SIZE: usize = 14;
const MAX_FILES_PER_SESSION: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub filename: String,
    pub filesize: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Version {
    V4,
    V5,
}

pub struct ResumeHeader {
    pub id: [u8; 16],
    pub sha256: [u8; 32],
    pub resume: bool,
}

pub fn send_resume_header(stream: &mut impl Write, header: &ResumeHeader) -> io::Result<()> {
    let mut buffer = [0; 49];
    buffer[..16].copy_from_slice(&header.id);
    buffer[16..48].copy_from_slice(&header.sha256);
    buffer[48] = u8::from(header.resume);
    stream.write_all(&buffer)
}

pub fn receive_resume_header(stream: &mut impl Read) -> io::Result<ResumeHeader> {
    let mut buffer = [0; 49];
    stream.read_exact(&mut buffer)?;
    if buffer[48] > 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Unknown resume mode"));
    }
    Ok(ResumeHeader {
        id: buffer[..16].try_into().unwrap(),
        sha256: buffer[16..48].try_into().unwrap(),
        resume: buffer[48] == 1,
    })
}

pub fn send_offset(stream: &mut impl Write, offset: u64, hash: &[u8; 32]) -> io::Result<()> {
    let mut buffer = [0; 40];
    buffer[..8].copy_from_slice(&offset.to_be_bytes());
    buffer[8..].copy_from_slice(hash);
    stream.write_all(&buffer)
}

pub fn receive_offset(
    stream: &mut impl Read,
    size: u64,
    resume: bool,
) -> io::Result<(u64, [u8; 32])> {
    let mut buffer = [0; 40];
    stream.read_exact(&mut buffer)?;
    let offset = u64::from_be_bytes(buffer[..8].try_into().unwrap());
    if offset > size || (!resume && offset != 0) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid resume offset"));
    }
    Ok((offset, buffer[8..].try_into().unwrap()))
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
    Incompatible = 3,
    ResumeUnavailable = 4,
    InvalidPartial = 5,
    StorageLimit = 6,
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
    read_status(stream, expected, false).map(|_| ())
}

pub fn resume_confirmed(stream: &mut impl Read, allow_receipt: bool) -> io::Result<bool> {
    read_status(stream, TransferStatus::Ready, allow_receipt)
}

fn read_status(
    stream: &mut impl Read,
    expected: TransferStatus,
    allow_receipt: bool,
) -> io::Result<bool> {
    let mut buffer = [0u8; 1];

    stream.read_exact(&mut buffer)?;

    if buffer[0] == TransferStatus::Rejected as u8 {
        return Err(io::Error::other("Transfer rejected by receiver"));
    }
    if buffer[0] == TransferStatus::Incompatible as u8 {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "Incompatible transfer protocol version"));
    }
    if buffer[0] == TransferStatus::ResumeUnavailable as u8 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Receiver has no matching resumable transfer"));
    }
    if buffer[0] == TransferStatus::InvalidPartial as u8 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Receiver rejected partial transfer integrity"));
    }
    if buffer[0] == TransferStatus::StorageLimit as u8 {
        return Err(io::Error::new(io::ErrorKind::StorageFull, "Receiver partial transfer storage limit reached"));
    }

    if allow_receipt && buffer[0] == TransferStatus::Complete as u8 {
        return Ok(true);
    }
    if buffer[0] != expected as u8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected transfer status",
        ));
    }

    Ok(false)
}

pub fn send_session_header(
    stream: &mut impl Write,
    file_count: usize,
    version: Version,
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
    buffer[..4].copy_from_slice(match version {
        Version::V4 => SESSION_MAGIC,
        Version::V5 => RESUME_SESSION_MAGIC,
    });
    buffer[4..].copy_from_slice(&(file_count as u16).to_be_bytes());

    stream.write_all(&buffer)
}

pub fn receive_session_header(
    stream: &mut impl Read,
) -> io::Result<(Version, usize)> {
    let mut magic = [0u8; 4];
    let mut file_count = [0u8; 2];

    stream.read_exact(&mut magic)?;

    let version = match &magic {
        SESSION_MAGIC => Version::V4,
        RESUME_SESSION_MAGIC => Version::V5,
        _ => return Err(io::Error::new(io::ErrorKind::Unsupported, "Incompatible transfer protocol version")),
    };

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

    Ok((version, file_count))
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn an_early_complete_requires_receipt_negotiation() {
        let status = [TransferStatus::Complete as u8];
        assert!(resume_confirmed(&mut &status[..], true).unwrap());
        assert!(resume_confirmed(&mut &status[..], false).is_err());
    }

    #[test]
    fn session_header_roundtrip() {
        let mut buffer = Vec::new();

        send_session_header(&mut buffer, 3, Version::V4).unwrap();

        let mut data = buffer.as_slice();

        let (_, count) =
            receive_session_header(&mut data).unwrap();

        assert_eq!(count, 3);
        assert_eq!(buffer, b"ONB4\0\x03");
    }

    #[test]
    fn empty_session_rejected() {
        let mut buffer = Vec::new();

        assert!(
            send_session_header(&mut buffer, 0, Version::V5).is_err()
        );
    }

    #[test]
    fn oversized_session_rejected() {
        let mut buffer = Vec::new();

        assert!(
            send_session_header(&mut buffer, 257, Version::V5).is_err()
        );
    }

    #[test]
    fn protocol_versions_and_resume_mode_are_explicit() {
        let mut buffer = Vec::new();
        send_session_header(&mut buffer, 1, Version::V5).unwrap();
        assert!(matches!(receive_session_header(&mut &buffer[..]), Ok((Version::V5, 1))));
        for signature in [b"ONB3", b"ONB6"] {
            let error = receive_session_header(&mut &signature[..]).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        }
        assert!(receive_resume_header(&mut &[2; 49][..]).is_err());
    }

    #[test]
    fn offsets_preserve_u64_and_are_bounded_by_the_file_and_mode() {
        let offset = 5 * 1024_u64.pow(3) + 17;
        let digest = [9; 32];
        let mut data = Vec::new();
        send_offset(&mut data, offset, &digest).unwrap();
        assert_eq!(receive_offset(&mut &data[..], offset, true).unwrap(), (offset, digest));
        assert!(receive_offset(&mut &data[..], offset - 1, true).is_err());
        assert!(receive_offset(&mut &data[..], offset, false).is_err());
    }
}
