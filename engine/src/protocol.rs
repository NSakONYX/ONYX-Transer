use std::io::{self, Read, Write};

const MAGIC_BYTES: &[u8; 4] = b"ONX4";
const SESSION_MAGIC: &[u8; 4] = b"ONB4";
const RESUME_SESSION_MAGIC: &[u8; 4] = b"ONB5";
const FOLDER_SESSION_MAGIC: &[u8; 4] = b"ONB6";
const BATCH_SESSION_MAGIC: &[u8; 4] = b"ONB7";
const UPDATE_SESSION_MAGIC: &[u8; 4] = b"ONB8";
const SELECTION_SESSION_MAGIC: &[u8; 4] = b"ONB9";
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
    /// One folder instead of a number of files.
    V6,
    /// Several files that the receiver accepts together.
    V7,
    /// One folder of which the receiver can have an earlier version.
    V8,
    /// Several files of which the receiver chooses some.
    V9,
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

/// Where a folder transfer continues. The files before it are complete.
pub struct FolderPosition {
    pub files_done: u32,
    /// Bytes of the next file that the receiver already has, and their digest.
    pub offset: u64,
    pub prefix_sha256: [u8; 32],
}

pub fn send_position(stream: &mut impl Write, position: &FolderPosition) -> io::Result<()> {
    stream.write_all(&position.files_done.to_be_bytes())?;
    send_offset(stream, position.offset, &position.prefix_sha256)
}

/// The caller must compare the position with its manifest.
pub fn receive_position(stream: &mut impl Read) -> io::Result<FolderPosition> {
    let mut files_done = [0; 4];
    stream.read_exact(&mut files_done)?;
    let (offset, prefix_sha256) = receive_offset(stream, u64::MAX, true)?;
    Ok(FolderPosition {
        files_done: u32::from_be_bytes(files_done),
        offset,
        prefix_sha256,
    })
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
    // Only receivers of ONB6 and later sessions send these.
    NameCollision = 7,
    DiskFull = 8,
    /// The receiver is still checking data. Another status follows.
    Working = 9,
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

    if allow_receipt && buffer[0] == TransferStatus::Complete as u8 {
        return Ok(true);
    }
    if buffer[0] != expected as u8 {
        return Err(refusal(buffer[0]));
    }

    Ok(false)
}

/// The error for a status that ends a transfer.
pub fn refusal(status: u8) -> io::Error {
    const REJECTED: u8 = TransferStatus::Rejected as u8;
    const INCOMPATIBLE: u8 = TransferStatus::Incompatible as u8;
    const RESUME_UNAVAILABLE: u8 = TransferStatus::ResumeUnavailable as u8;
    const INVALID_PARTIAL: u8 = TransferStatus::InvalidPartial as u8;
    const STORAGE_LIMIT: u8 = TransferStatus::StorageLimit as u8;
    const NAME_COLLISION: u8 = TransferStatus::NameCollision as u8;
    const DISK_FULL: u8 = TransferStatus::DiskFull as u8;
    let (kind, message) = match status {
        REJECTED => (io::ErrorKind::Other, "Transfer rejected by receiver"),
        INCOMPATIBLE => (
            io::ErrorKind::Unsupported,
            "The other device has an incompatible version. Update ONYX Transfer on both devices",
        ),
        RESUME_UNAVAILABLE => (io::ErrorKind::NotFound, "Receiver has no matching resumable transfer"),
        INVALID_PARTIAL => (io::ErrorKind::InvalidData, "Receiver rejected partial transfer integrity"),
        STORAGE_LIMIT => (io::ErrorKind::StorageFull, "Receiver partial transfer storage limit reached"),
        NAME_COLLISION => (
            io::ErrorKind::Unsupported,
            "The receiver's disk cannot store two of these names side by side",
        ),
        DISK_FULL => (io::ErrorKind::StorageFull, "The receiver does not have enough free disk space"),
        _ => (io::ErrorKind::InvalidData, "Unexpected transfer status"),
    };
    io::Error::new(kind, message)
}

/// Wait until an ONB6 receiver is ready to continue. Returns true if it already
/// has the whole folder.
pub fn folder_confirmed(stream: &mut impl Read) -> io::Result<bool> {
    let mut status = [TransferStatus::Working as u8];
    while status[0] == TransferStatus::Working as u8 {
        stream.read_exact(&mut status)?;
    }
    if status[0] == TransferStatus::Complete as u8 {
        return Ok(true);
    }
    if status[0] != TransferStatus::Ready as u8 {
        return Err(refusal(status[0]));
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
        Version::V6 => FOLDER_SESSION_MAGIC,
        Version::V7 => BATCH_SESSION_MAGIC,
        Version::V8 => UPDATE_SESSION_MAGIC,
        Version::V9 => SELECTION_SESSION_MAGIC,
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
        FOLDER_SESSION_MAGIC => Version::V6,
        BATCH_SESSION_MAGIC => Version::V7,
        UPDATE_SESSION_MAGIC => Version::V8,
        SELECTION_SESSION_MAGIC => Version::V9,
        _ => return Err(io::Error::new(io::ErrorKind::Unsupported, "Incompatible transfer protocol version")),
    };

    stream.read_exact(&mut file_count)?;

    let file_count =
        u16::from_be_bytes(file_count) as usize;

    if file_count == 0
        || file_count > MAX_FILES_PER_SESSION
        || (matches!(version, Version::V6 | Version::V8) && file_count != 1)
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
        buffer.clear();
        send_session_header(&mut buffer, 1, Version::V6).unwrap();
        assert_eq!(buffer, b"ONB6\0\x01");
        assert!(matches!(receive_session_header(&mut &buffer[..]), Ok((Version::V6, 1))));
        // One session holds one folder.
        assert!(receive_session_header(&mut &b"ONB6\0\x02"[..]).is_err());
        buffer.clear();
        send_session_header(&mut buffer, 256, Version::V7).unwrap();
        assert_eq!(buffer, b"ONB7\x01\0");
        assert!(matches!(receive_session_header(&mut &buffer[..]), Ok((Version::V7, 256))));
        buffer.clear();
        send_session_header(&mut buffer, 1, Version::V8).unwrap();
        assert_eq!(buffer, b"ONB8\0\x01");
        assert!(matches!(receive_session_header(&mut &buffer[..]), Ok((Version::V8, 1))));
        assert!(receive_session_header(&mut &b"ONB8\0\x02"[..]).is_err());
        for signature in [b"ONB3", b"ONBA"] {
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

    #[test]
    fn a_folder_sender_waits_through_long_steps_and_understands_refusals() {
        let position = FolderPosition {
            files_done: 70_000,
            offset: 3,
            prefix_sha256: [9; 32],
        };
        let mut data = vec![TransferStatus::Working as u8, 9, TransferStatus::Ready as u8];
        send_position(&mut data, &position).unwrap();
        let mut data = &data[..];
        assert!(!folder_confirmed(&mut data).unwrap());
        let received = receive_position(&mut data).unwrap();
        assert_eq!((received.files_done, received.offset), (70_000, 3));
        assert_eq!(received.prefix_sha256, position.prefix_sha256);

        assert!(folder_confirmed(&mut &[9, 2][..]).unwrap());
        for (status, kind) in [
            (TransferStatus::NameCollision, io::ErrorKind::Unsupported),
            (TransferStatus::DiskFull, io::ErrorKind::StorageFull),
            (TransferStatus::ResumeUnavailable, io::ErrorKind::NotFound),
        ] {
            let error = folder_confirmed(&mut &[status as u8][..]).unwrap_err();
            assert_eq!(error.kind(), kind);
        }
    }
}
