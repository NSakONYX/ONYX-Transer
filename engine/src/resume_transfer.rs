use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::approval;
use crate::events::{Direction, Event, TransferInfo, emit};
use crate::file_limits::{validate_filename, validate_filesize};
use crate::protocol::{
    FileHeader, ResumeHeader, TransferStatus, expect_status, receive_header, receive_offset,
    receive_resume_header, send_header, send_offset, send_resume_header, send_status,
};
use crate::resume_store::{Entry, Metadata, Store, hex, sync_directory, wire_id};
use crate::session::Session;
use crate::tls::{ClientTls, ServerTls};
use crate::transfer::{BUFFER_SIZE, copy_range, emit_failure, hash_to_hex, is_interruption};

pub const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(600);
const DATA_TIMEOUT: Duration = Duration::from_secs(30);
const CHECKPOINT_INTERVAL: u64 = 8 * 1024 * 1024;

pub fn send_new(
    stream: &mut ClientTls,
    session: &Session,
    store: &Store,
    path: &Path,
    last: bool,
) -> io::Result<()> {
    session.check()?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid source filename"))?;
    validate_filename(filename)?;
    let peer = std::env::var("ONYX_EXPECTED_PEER").map_err(io::Error::other)?;
    let path = path.canonicalize()?;
    let size = fs::metadata(&path)?.len();
    validate_filesize(size)?;
    let mut id = [0; 16];
    crate::tls::tls_provider()
        .secure_random
        .fill(&mut id)
        .map_err(|_| io::Error::other("Could not generate transfer ID"))?;
    let key = format!("s-{}", hex(&id));
    let entry = store.entry(&key)?;
    let metadata = Metadata::new(
        key,
        filename.to_owned(),
        peer,
        size,
        [0; 32],
        path,
        Some(stream.sock.peer_addr()?.to_string()),
    );
    send_file(stream, session, &entry, metadata, false, last)
}

pub fn send_file(
    stream: &mut ClientTls,
    session: &Session,
    entry: &Entry<'_>,
    mut metadata: Metadata,
    resume: bool,
    last: bool,
) -> io::Result<()> {
    let peer = stream.sock.peer_addr()?.to_string();
    let info = transfer_info(session, &metadata, Direction::Send, &peer);
    let mut retained = resume;
    let mut unavailable = false;
    let result = (|| {
        let mut file = File::open(&metadata.location).map_err(|error| {
            io::Error::new(error.kind(), format!("Cannot open source file: {error}"))
        })?;
        let properties = file.metadata()?;
        if !properties.is_file() || properties.len() != metadata.total_bytes {
            return Err(source_changed());
        }
        let actual = hash_source_prefix(&mut file, metadata.total_bytes, session)?
            .finalize()
            .into();
        if file.read(&mut [0_u8; 1])? != 0 || (resume && actual != metadata.sha256) {
            return Err(source_changed());
        }
        metadata.sha256 = actual;
        file.rewind()?;

        send_header(
            stream,
            &FileHeader {
                filename: metadata.filename.clone(),
                filesize: metadata.total_bytes,
            },
        )?;
        send_resume_header(
            stream,
            &ResumeHeader {
                id: wire_id(&metadata.key),
                sha256: actual,
                resume,
            },
        )?;
        emit(Event::TransferAwaitingReceiver { transfer: &info });

        expect_status(stream, TransferStatus::Ready).inspect_err(|error| {
            unavailable = resume
                && matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                );
        })?;
        let (offset, prefix) = receive_offset(stream, metadata.total_bytes, resume)?;
        let mut hasher = hash_source_prefix(&mut file, offset, session)?;
        if digest(&hasher) != prefix {
            let _ = send_status(stream, TransferStatus::InvalidPartial);
            unavailable = resume;
            return Err(invalid_partial());
        }
        if resume {
            metadata.address = Some(peer);
            entry.save(&metadata)?;
        } else {
            entry.create(&metadata)?;
            retained = true;
        }
        send_status(stream, TransferStatus::Ready)?;
        emit(Event::TransferStarted {
            transfer: &info,
            offset,
        });
        copy_range(&mut file, stream, &info, &mut hasher, offset, |_, _, _| {
            session.check()
        })?;
        if file.read(&mut [0_u8; 1])? != 0 || digest(&hasher) != actual {
            return Err(source_changed());
        }
        stream.write_all(&actual)?;
        expect_status(stream, TransferStatus::Complete)?;
        session.commit(last, || Ok(()))?;
        Ok(actual)
    })();

    match result {
        Ok(hash) => {
            completed(&info, &hash);
            if let Err(error) = entry.remove(&metadata) {
                eprintln!("Failed to remove completed sender metadata: {error}");
            }
            Ok(())
        }
        Err(error) => {
            let cancelled = session.finish();
            if retained
                && (cancelled || unavailable)
                && let Err(cleanup) = entry.remove(&metadata)
            {
                if cancelled {
                    session.fail_cancellation();
                }
                let cleanup = io::Error::other(format!("Cannot remove saved transfer: {cleanup}"));
                emit_failure(&info, &cleanup, false);
                return Err(cleanup);
            }
            emit_failure(&info, &error, cancelled);
            Err(error)
        }
    }
}

pub fn receive_file(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
    store: &Store,
    session: &Session,
    last: bool,
) -> io::Result<()> {
    let header = receive_header(stream)?;
    validate_filename(&header.filename)?;
    validate_filesize(header.filesize)?;
    let resume = receive_resume_header(stream)?;
    let key = format!("r-{peer_id}-{}", hex(&resume.id));
    let entry = store.entry(&key).inspect_err(|_| {
        let _ = send_status(stream, TransferStatus::Rejected);
    })?;
    let mut saved = match entry.load() {
        Ok(metadata) if metadata.discarded => {
            send_status(stream, TransferStatus::ResumeUnavailable)?;
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Partial transfer was discarded",
            ));
        }
        Ok(metadata) if resume.resume => Some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !resume.resume => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            send_status(stream, TransferStatus::ResumeUnavailable)?;
            return Err(error);
        }
        _ => {
            send_status(stream, TransferStatus::InvalidPartial)?;
            return Err(invalid_partial());
        }
    };
    if saved.as_ref().is_some_and(|metadata| {
        metadata.filename != header.filename
            || metadata.total_bytes != header.filesize
            || metadata.sha256 != resume.sha256
            || metadata.peer_id != peer_id
    }) {
        send_status(stream, TransferStatus::InvalidPartial)?;
        return Err(invalid_partial());
    }

    let peer = stream.sock.peer_addr()?.to_string();
    let mut info = TransferInfo::new(
        session.id,
        &header.filename,
        header.filesize,
        Direction::Receive,
        &peer,
    );
    info.resume_key = Some(key.clone());
    info.peer_id = Some(peer_id.to_owned());
    let mut approved = false;
    let mut failure_status = TransferStatus::Rejected;
    let result = (|| -> io::Result<[u8; 32]> {
        approval::request(
            session,
            stream,
            peer_id,
            &header.filename,
            header.filesize,
            saved.as_ref().map(|metadata| metadata.location.as_path()),
        )?;
        approved = true;
        session.check()?;

        let (mut file, metadata) = if let Some(metadata) = &mut saved {
            let path = entry.part_path(metadata);
            (
                open_part(&path, metadata).inspect_err(|_| {
                    failure_status = TransferStatus::InvalidPartial;
                })?,
                metadata,
            )
        } else {
            fs::create_dir_all(directory)?;
            let location = directory.canonicalize()?;
            ensure_destination_available(&location.join(&header.filename))?;
            let metadata = Metadata::new(
                key,
                header.filename,
                peer_id.to_owned(),
                header.filesize,
                resume.sha256,
                location,
                None,
            );
            entry.create(&metadata).inspect_err(|error| {
                if error.kind() == io::ErrorKind::StorageFull {
                    failure_status = TransferStatus::StorageLimit;
                }
            })?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = options.open(entry.part_path(&metadata)).inspect_err(|_| {
                let _ = entry.forget();
            })?;
            let metadata = saved.insert(metadata);
            sync_directory(&metadata.location)?;
            (file, metadata)
        };
        let destination = metadata.location.join(&metadata.filename);
        ensure_destination_available(&destination)?;
        let offset = metadata.offset;
        let mut hasher = hash_prefix(&mut file, offset, session)?;
        if digest(&hasher) != metadata.prefix_sha256 {
            failure_status = TransferStatus::InvalidPartial;
            return Err(invalid_partial());
        }
        // A crash can leave extra bytes after the last synchronized checkpoint.
        file.set_len(offset)?;
        send_status(stream, TransferStatus::Ready)?;
        send_offset(stream, offset, &metadata.prefix_sha256)?;
        expect_status(stream, TransferStatus::Ready).inspect_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData {
                failure_status = TransferStatus::InvalidPartial;
            }
        })?;
        let previous_timeout = stream.sock.replace_read_timeout(DATA_TIMEOUT);
        emit(Event::TransferStarted {
            transfer: &info,
            offset,
        });
        let mut written = offset;
        let copied = copy_range(
            stream,
            &mut file,
            &info,
            &mut hasher,
            offset,
            |file, position, hash| {
                written = position;
                session.check()?;
                if position > metadata.offset
                    && (metadata.offset == 0 || position - metadata.offset >= CHECKPOINT_INTERVAL)
                {
                    checkpoint(&entry, metadata, file, position, hash)?;
                }
                Ok(())
            },
        );
        let received = copied.and_then(|()| {
            let mut trailer = [0; 32];
            stream.read_exact(&mut trailer)?;
            Ok(trailer)
        });
        stream.sock.replace_read_timeout(previous_timeout);
        let trailer = match received {
            Err(error) => {
                if is_interruption(&error) && written > metadata.offset && session.check().is_ok() {
                    checkpoint(&entry, metadata, &file, written, &hasher)?;
                }
                return Err(error);
            }
            Ok(trailer) => trailer,
        };
        let calculated = digest(&hasher);
        if calculated != metadata.sha256 || trailer != calculated {
            failure_status = TransferStatus::InvalidPartial;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SHA-256 integrity verification failed",
            ));
        }
        file.sync_all()?;
        file.rewind()?;
        let verified = hash_prefix(&mut file, metadata.total_bytes, session).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                failure_status = TransferStatus::InvalidPartial;
                invalid_partial()
            } else {
                error
            }
        })?;
        if digest(&verified) != calculated || file.read(&mut [0_u8; 1])? != 0 {
            failure_status = TransferStatus::InvalidPartial;
            return Err(invalid_partial());
        }
        metadata.offset = metadata.total_bytes;
        metadata.prefix_sha256 = calculated;
        entry.save(metadata)?;
        drop(file);
        session.commit(last, || {
            let part = tempfile::TempPath::try_from_path(entry.part_path(metadata))?;
            if let Err(error) = part.persist_noclobber(&destination) {
                let _ = error.path.keep();
                return Err(error.error);
            }
            Ok(())
        })?;
        if let Err(error) = sync_directory(&metadata.location).and_then(|()| entry.forget()) {
            eprintln!("Failed to clean up completed partial transfer: {error}");
        }
        Ok(calculated)
    })();

    match result {
        Ok(hash) => {
            let acknowledgement = send_status(stream, TransferStatus::Complete);
            completed(&info, &hash);
            acknowledgement
        }
        Err(error) => {
            let cancelled = session.finish();
            if let Some(metadata) = saved.as_ref()
                && (cancelled || failure_status == TransferStatus::InvalidPartial)
                && let Err(cleanup) = entry.remove(metadata)
            {
                if cancelled {
                    session.fail_cancellation();
                }
                let cleanup =
                    io::Error::other(format!("Cannot remove partial transfer: {cleanup}"));
                emit_failure(&info, &cleanup, false);
                let _ = send_status(stream, failure_status);
                return Err(cleanup);
            }
            if approved || cancelled {
                emit_failure(&info, &error, cancelled);
            }
            if !cancelled && !is_interruption(&error) {
                let _ = send_status(stream, failure_status);
            }
            Err(error)
        }
    }
}

fn checkpoint(
    entry: &Entry<'_>,
    metadata: &mut Metadata,
    file: &File,
    offset: u64,
    hash: &Sha256,
) -> io::Result<()> {
    file.sync_data()?;
    metadata.offset = offset;
    metadata.prefix_sha256 = digest(hash);
    entry.save(metadata)
}

fn open_part(path: &Path, metadata: &Metadata) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let statistics = file.metadata()?;
    if !statistics.is_file()
        || statistics.len() < metadata.offset
        || statistics.len() > metadata.total_bytes
    {
        return Err(invalid_partial());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if statistics.nlink() != 1 {
            return Err(invalid_partial());
        }
    }
    Ok(file)
}

fn ensure_destination_available(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Destination already exists",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn hash_prefix(file: &mut File, mut size: u64, session: &Session) -> io::Result<Sha256> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; BUFFER_SIZE];
    while size != 0 {
        session.check()?;
        let wanted = size.min(BUFFER_SIZE as u64) as usize;
        file.read_exact(&mut buffer[..wanted])?;
        hash.update(&buffer[..wanted]);
        size -= wanted as u64;
    }
    Ok(hash)
}

fn hash_source_prefix(file: &mut File, size: u64, session: &Session) -> io::Result<Sha256> {
    hash_prefix(file, size, session).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            source_changed()
        } else {
            error
        }
    })
}

fn digest(hash: &Sha256) -> [u8; 32] {
    hash.clone().finalize().into()
}

fn source_changed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Source file contents changed")
}

fn invalid_partial() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Partial transfer integrity check failed",
    )
}

fn transfer_info(
    session: &Session,
    metadata: &Metadata,
    direction: Direction,
    peer: &str,
) -> TransferInfo {
    let mut info = TransferInfo::new(
        session.id,
        &metadata.filename,
        metadata.total_bytes,
        direction,
        peer,
    );
    info.resume_key = Some(metadata.key.clone());
    info.peer_id = Some(metadata.peer_id.clone());
    info
}

fn completed(info: &TransferInfo, hash: &[u8; 32]) {
    emit(Event::TransferCompleted {
        transfer: info,
        sha256: &hash_to_hex(hash),
    });
}
