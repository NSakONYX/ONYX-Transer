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
    receive_resume_header, resume_confirmed, send_header, send_offset, send_resume_header,
    send_status,
};
use crate::resume_store::{Entry, Metadata, Store, hex, sync_directory, wire_id};
use crate::session::Session;
use crate::tls::{ClientTls, RECEIPT_ALPN, ServerTls};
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
    let info = transfer_info(session.id, &metadata, Direction::Send, &peer);
    let mut retained = resume;
    let mut unavailable = false;
    let recover = resume && stream.conn.alpn_protocol() == Some(RECEIPT_ALPN);
    let result = (|| {
        // A sender waiting for the final ACK can query with the saved digest.
        let source = if recover && metadata.awaiting_receipt {
            None
        } else {
            let (file, hash) = open_source(&metadata, session, resume)?;
            metadata.sha256 = hash;
            Some(file)
        };
        let actual = metadata.sha256;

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

        let confirmed = resume_confirmed(stream, recover).inspect_err(|error| {
            unavailable = resume
                && matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                );
        })?;
        if confirmed {
            session.commit(last, || Ok(()))?;
            return Ok(());
        }
        let (offset, prefix) = receive_offset(stream, metadata.total_bytes, resume)?;
        let mut file = match source {
            Some(file) => file,
            None => open_source(&metadata, session, true)?.0,
        };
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
        if !metadata.awaiting_receipt {
            metadata.awaiting_receipt = true;
            entry.save(&metadata)?;
        }
        stream.write_all(&actual)?;
        expect_status(stream, TransferStatus::Complete)?;
        session.commit(last, || Ok(()))?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            sender_completed(entry, &metadata, &info);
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

pub fn report_acknowledged_send(entry: &Entry<'_>, metadata: &Metadata, peer: &str) {
    let info = transfer_info(0, metadata, Direction::Send, peer);
    sender_completed(entry, metadata, &info);
}

fn sender_completed(entry: &Entry<'_>, metadata: &Metadata, info: &TransferInfo) {
    // The desktop backend removes this only after committing history.
    let stored = if std::env::var("ONYX_MANAGED_ENGINE").is_ok_and(|value| value == "1") {
        entry.record_acknowledgement()
    } else {
        entry.remove(metadata)
    };
    if let Err(error) = stored {
        eprintln!("Failed to update completed sender metadata: {error}");
    }
    completed(info, &metadata.sha256);
}

fn open_source(
    metadata: &Metadata,
    session: &Session,
    resume: bool,
) -> io::Result<(File, [u8; 32])> {
    let mut file = File::open(&metadata.location).map_err(|error| {
        io::Error::new(error.kind(), format!("Cannot open source file: {error}"))
    })?;
    let properties = file.metadata()?;
    if !properties.is_file() || properties.len() != metadata.total_bytes {
        return Err(source_changed());
    }
    let actual = digest(&hash_source_prefix(
        &mut file,
        metadata.total_bytes,
        session,
    )?);
    if file.read(&mut [0_u8; 1])? != 0 || (resume && actual != metadata.sha256) {
        return Err(source_changed());
    }
    file.rewind()?;
    Ok((file, actual))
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
    let matches_offer = |metadata: &Metadata| {
        metadata.filename == header.filename
            && metadata.total_bytes == header.filesize
            && metadata.sha256 == resume.sha256
            && metadata.peer_id == peer_id
    };
    let use_receipt = resume.resume && stream.conn.alpn_protocol() == Some(RECEIPT_ALPN);
    let peer = stream.sock.peer_addr()?.to_string();
    // Drop the entry before replying with a terminal status so an immediate retry can lock it.
    match entry.receipt() {
        Ok(metadata) if use_receipt && matches_offer(&metadata) => {
            entry.sync_receipts()?;
            cleanup_published_part(&entry, &metadata);
            session.commit(last, || Ok(()))?;
            let info = transfer_info(session.id, &metadata, Direction::Receive, &peer);
            drop(entry);
            completed(&info, &metadata.sha256);
            return send_status(stream, TransferStatus::Complete);
        }
        Ok(_) if resume.resume && !use_receipt => {
            drop(entry);
            send_status(stream, TransferStatus::ResumeUnavailable)?;
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Peer did not negotiate receipts",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => {
            drop(entry);
            send_status(stream, TransferStatus::InvalidPartial)?;
            return Err(invalid_partial());
        }
    }
    let mut saved = match entry.load() {
        Ok(metadata) if metadata.discarded => {
            drop(entry);
            send_status(stream, TransferStatus::ResumeUnavailable)?;
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Partial transfer was discarded",
            ));
        }
        Ok(metadata) if resume.resume => Some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !resume.resume => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            drop(entry);
            send_status(stream, TransferStatus::ResumeUnavailable)?;
            return Err(error);
        }
        _ => {
            drop(entry);
            send_status(stream, TransferStatus::InvalidPartial)?;
            return Err(invalid_partial());
        }
    };
    if saved
        .as_ref()
        .is_some_and(|metadata| !matches_offer(metadata))
    {
        drop(entry);
        send_status(stream, TransferStatus::InvalidPartial)?;
        return Err(invalid_partial());
    }

    if let Some(metadata) = &saved
        && metadata.verified
    {
        match recover_publication(&entry, metadata, session, last) {
            Ok(true) => {
                let info = transfer_info(session.id, metadata, Direction::Receive, &peer);
                drop(entry);
                completed(&info, &metadata.sha256);
                return send_status(
                    stream,
                    if use_receipt {
                        TransferStatus::Complete
                    } else {
                        TransferStatus::ResumeUnavailable
                    },
                );
            }
            Ok(false) => {}
            Err(error) => {
                drop(entry);
                let _ = send_status(stream, TransferStatus::Rejected);
                return Err(error);
            }
        }
    }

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
    let mut publishing = false;
    let mut failure_status = TransferStatus::Rejected;
    let result = (|| -> io::Result<[u8; 32]> {
        approval::request(
            session,
            stream,
            peer_id,
            &header.filename,
            header.filesize,
            saved.as_ref().map_or(directory, |metadata| metadata.location.as_path()),
            saved.is_some(),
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
        metadata.verified = true;
        entry.save(metadata)?;
        let witness = file_identity(&file)?;
        session.commit(last, || {
            // Keep a second name for the verified file until its receipt is durable.
            // hard_link fails if another transfer has already claimed the destination.
            fs::hard_link(entry.part_path(metadata), &destination)?;
            publishing = true;
            if file_identity(&open_incoming_file(&destination, false)?)? != witness {
                return Err(invalid_partial());
            }
            sync_directory(&metadata.location)?;
            entry.record_receipt()
        })?;
        drop(file);
        cleanup_published_part(&entry, metadata);
        Ok(calculated)
    })();

    match result {
        Ok(hash) => {
            drop(entry);
            completed(&info, &hash);
            send_status(stream, TransferStatus::Complete)
        }
        Err(error) => {
            let cancelled = session.finish();
            if let Some(metadata) = saved.as_ref()
                && !publishing
                && (cancelled || failure_status == TransferStatus::InvalidPartial)
                && let Err(cleanup) = entry.remove(metadata)
            {
                if cancelled {
                    session.fail_cancellation();
                }
                let cleanup =
                    io::Error::other(format!("Cannot remove partial transfer: {cleanup}"));
                drop(entry);
                emit_failure(&info, &cleanup, false);
                let _ = send_status(stream, failure_status);
                return Err(cleanup);
            }
            drop(entry);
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

fn recover_publication(
    entry: &Entry<'_>,
    metadata: &Metadata,
    session: &Session,
    last: bool,
) -> io::Result<bool> {
    let destination = metadata.location.join(&metadata.filename);
    let part = entry.part_path(metadata);
    let published = match open_incoming_file(&destination, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // A linked part can outlive the destination name after a local move.
            // Only a private partial file can go through normal resume again.
            open_part(&part, metadata)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let mut file = open_incoming_file(&part, false)?;
    let witness = file_identity(&file)?;
    if file_identity(&published)? != witness {
        return Err(invalid_partial());
    }
    if digest(&hash_prefix(&mut file, metadata.total_bytes, session)?) != metadata.sha256
        || file.read(&mut [0_u8; 1])? != 0
    {
        return Err(invalid_partial());
    }
    session.commit(last, || {
        if file_identity(&open_incoming_file(&destination, false)?)? != witness {
            return Err(invalid_partial());
        }
        sync_directory(&metadata.location)?;
        entry.record_receipt()
    })?;
    drop(file);
    drop(published);
    cleanup_published_part(entry, metadata);
    Ok(true)
}

fn cleanup_published_part(entry: &Entry<'_>, metadata: &Metadata) {
    if let Err(error) = entry.cleanup_published_part(metadata) {
        eprintln!("Failed to clean up completed partial transfer: {error}");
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
    let file = open_incoming_file(path, true)?;
    let statistics = file.metadata()?;
    if statistics.len() < metadata.offset || statistics.len() > metadata.total_bytes {
        return Err(invalid_partial());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if statistics.nlink() != 1 {
            return Err(invalid_partial());
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{FILE_STANDARD_INFO, FileStandardInfo};
        // SAFETY: FileStandardInfo fills a FILE_STANDARD_INFO structure.
        let info = unsafe { windows_file_info::<FILE_STANDARD_INFO>(&file, FileStandardInfo)? };
        if info.NumberOfLinks != 1 {
            return Err(invalid_partial());
        }
    }
    Ok(file)
}

fn open_incoming_file(path: &Path, writable: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(writable);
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
    if !file.metadata()?.is_file() {
        return Err(invalid_partial());
    }
    Ok(file)
}

#[cfg(unix)]
fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo};
    // SAFETY: FileIdInfo fills a FILE_ID_INFO structure.
    let info = unsafe { windows_file_info::<FILE_ID_INFO>(file, FileIdInfo)? };
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

#[cfg(windows)]
// The caller must pass the output struct corresponding to the information class.
unsafe fn windows_file_info<T>(
    file: &File,
    class: windows_sys::Win32::Storage::FileSystem::FILE_INFO_BY_HANDLE_CLASS,
) -> io::Result<T> {
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandleEx;

    let mut info = MaybeUninit::<T>::uninit();
    // SAFETY: The handle is live and the buffer has the size required for this class.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as _,
            class,
            info.as_mut_ptr().cast(),
            size_of::<T>() as u32,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: On success, the call initialized the output struct for this class.
    Ok(unsafe { info.assume_init() })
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
    session_id: u64,
    metadata: &Metadata,
    direction: Direction,
    peer: &str,
) -> TransferInfo {
    let mut info = TransferInfo::new(
        session_id,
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
