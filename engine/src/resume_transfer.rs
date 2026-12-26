use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::approval::{self, Contents, Offer};
use crate::diagnostics::{self, Recording, Stage, Step, timed, within};
use crate::events::{Direction, Event, TransferInfo, emit, plain_path};
use crate::file_limits::{validate_filename, validate_filesize};
use crate::folder::{self, check_root};
use crate::folder_staging::{rename_new, require_bytes};
use crate::host;
use crate::progress::PhaseProgress;
use crate::protocol::{
    FileHeader, ResumeHeader, TransferStatus, expect_status, receive_header, receive_offset,
    receive_resume_header, resume_confirmed, send_header, send_offset, send_resume_header,
    send_status,
};
use crate::resume_store::{Entry, Metadata, Store, hex, sync_directory, wire_id};
use crate::session::{Session, is_pause};
use crate::tls::{
    ClientTls, ServerTls, has_portable_names, has_receipts, recognize_pause, settle_pause,
};
use crate::transfer::{BUFFER_SIZE, copy_range, emit_failure, hash_to_hex, is_interruption};

pub const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(600);
const DATA_TIMEOUT: Duration = Duration::from_secs(30);
pub const CHECKPOINT_INTERVAL: u64 = 8 * 1024 * 1024;
/// The most data that may follow a checkpoint before it has been saved.
const CHECKPOINT_LIMIT: u64 = 64 * 1024 * 1024;
const FAST_CHECKPOINT: Duration = Duration::from_secs(1);
/// Hashing a smaller file ends before anyone could read a message about it.
const LONG_STEP: u64 = 64 * 1024 * 1024;

/// A file that the user has selected for sending.
pub struct Source {
    pub filename: String,
    pub path: PathBuf,
    pub size: u64,
}

impl Source {
    pub fn read(path: &Path) -> io::Result<Self> {
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Invalid source filename")
            })?;
        let path = path.canonicalize()?;
        let size = fs::metadata(&path)?.len();
        Self::new(filename, path, size)
    }

    /// Describe a file whose location does not contain its name.
    pub fn new(filename: &str, path: PathBuf, size: u64) -> io::Result<Self> {
        check_root(filename).map_err(|reason| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("“{filename}” cannot be sent. {reason}."),
            )
        })?;
        validate_filesize(size)?;
        Ok(Self {
            filename: filename.to_owned(),
            path,
            size,
        })
    }
}

pub fn send_new(
    stream: &mut ClientTls,
    session: &Session,
    store: &Store,
    peer_id: &str,
    source: Source,
    last: bool,
) -> io::Result<()> {
    session.check()?;
    let (key, entry) = new_entry(store)?;
    let metadata = Metadata::new(
        key,
        source.filename,
        peer_id.to_owned(),
        source.size,
        [0; 32],
        source.path,
        Some(stream.sock.peer_addr()?.to_string()),
    );
    send_file(stream, session, &entry, metadata, false, last)
}

/// Lock an unused ID for a transfer that this device starts.
pub fn new_entry(store: &Store) -> io::Result<(String, Entry<'_>)> {
    let mut attempts = 0;
    loop {
        let mut id = [0; 16];
        crate::tls::tls_provider()
            .secure_random
            .fill(&mut id)
            .map_err(|_| io::Error::other("Could not generate transfer ID"))?;
        let key = format!("s-{}", hex(&id));
        attempts += 1;
        match store.entry(&key) {
            // Another process sends a transfer that shares the lock file of this ID.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && attempts < 16 => {}
            entry => return Ok((key, entry?)),
        }
    }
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
    let _recording = Recording::start(&info);
    let mut retained = resume;
    let mut unavailable = false;
    let recover = resume && has_receipts(stream.conn.alpn_protocol());
    let result = (|| {
        // A sender waiting for the final ACK can query with the saved digest.
        let source = if recover && metadata.awaiting_receipt {
            None
        } else {
            let (file, hash) =
                within(Step::Hash, || open_source(&metadata, session, resume, Some(&info)))?;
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

        let confirmed = within(Step::Wait, || resume_confirmed(stream, recover)).inspect_err(|error| {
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
            None => open_source(&metadata, session, true, None)?.0,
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
            files_done: None,
            reused_bytes: None,
        });
        diagnostics::copy_started(&stream.sock);
        let copied = copy_range(&mut file, stream, &info, &mut hasher, offset, |_, _| {
            session.check()
        });
        diagnostics::copy_finished(&stream.sock);
        copied?;
        if file.read(&mut [0_u8; 1])? != 0 || digest(&hasher) != actual {
            return Err(source_changed());
        }
        if !metadata.awaiting_receipt {
            metadata.awaiting_receipt = true;
            entry.save(&metadata)?;
        }
        stream.write_all(&actual)?;
        if metadata.total_bytes >= LONG_STEP {
            // The receiver reads the whole file again and does not tell how far it is.
            PhaseProgress::new(&info, "verifying", 0);
        }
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
            let error = settle_pause(stream, session, error);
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
            // Nothing is saved for a file that has not started. It stays unsent.
            if retained || cancelled || !is_pause(&error) {
                emit_failure(&info, &error, cancelled);
            }
            Err(error)
        }
    }
}

pub fn report_acknowledged_send(entry: &Entry<'_>, metadata: &Metadata, peer: &str) {
    let info = transfer_info(0, metadata, Direction::Send, peer);
    sender_completed(entry, metadata, &info);
}

pub fn sender_completed(entry: &Entry<'_>, metadata: &Metadata, info: &TransferInfo) {
    // The desktop backend removes this only after committing history.
    let stored = if host::is_managed() {
        entry.record_acknowledgement()
    } else {
        entry.remove(metadata)
    };
    if let Err(error) = stored {
        eprintln!("Failed to update completed sender metadata: {error}");
    }
    completed(info, metadata);
}

fn open_source(
    metadata: &Metadata,
    session: &Session,
    resume: bool,
    announced: Option<&TransferInfo>,
) -> io::Result<(File, [u8; 32])> {
    let mut file = host::open_source(&metadata.location).map_err(|error| {
        io::Error::new(error.kind(), format!("Cannot open source file: {error}"))
    })?;
    let properties = file.metadata()?;
    if !properties.is_file() || properties.len() != metadata.total_bytes {
        return Err(source_changed());
    }
    let mut progress = announced
        .filter(|_| metadata.total_bytes >= LONG_STEP)
        .map(|info| PhaseProgress::new(info, "hashing", metadata.total_bytes));
    let actual = digest(&changed_if_short(hash_prefix(
        &mut file,
        metadata.total_bytes,
        || {
            if let Some(progress) = &mut progress {
                progress.advance(BUFFER_SIZE as u64);
            }
            session.check()
        },
    ))?);
    if file.read(&mut [0_u8; 1])? != 0 || (resume && actual != metadata.sha256) {
        return Err(source_changed());
    }
    file.rewind()?;
    Ok((file, actual))
}

/// Receive a file. The user is asked first, unless it is one of several files that
/// they have already accepted together.
pub fn receive_file(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
    store: &Store,
    session: &Session,
    last: bool,
    accepted: Option<&folder::File<'_>>,
) -> io::Result<()> {
    let header = receive_header(stream)?;
    if has_portable_names(stream.conn.alpn_protocol()) {
        check_root(&header.filename)
            .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))?;
    } else {
        validate_filename(&header.filename)?;
    }
    validate_filesize(header.filesize)?;
    let resume = receive_resume_header(stream)?;
    if accepted.is_some_and(|file| {
        resume.resume || (file.path, file.size) != (header.filename.as_str(), header.filesize)
    }) {
        let _ = send_status(stream, TransferStatus::Rejected);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "A file differs from the accepted list",
        ));
    }
    let key = format!("r-{peer_id}-{}", hex(&resume.id));
    let entry = store.wait_for_entry(&key).inspect_err(|_| {
        let _ = send_status(stream, TransferStatus::Rejected);
    })?;
    let matches_offer = |metadata: &Metadata| {
        metadata.filename == header.filename
            && metadata.total_bytes == header.filesize
            && metadata.sha256 == resume.sha256
            && metadata.peer_id == peer_id
    };
    let use_receipt = resume.resume && has_receipts(stream.conn.alpn_protocol());
    let peer = stream.sock.peer_addr()?.to_string();
    // Drop the entry before replying with a terminal status so an immediate retry can lock it.
    match entry.receipt() {
        Ok(metadata) if use_receipt && matches_offer(&metadata) => {
            entry.sync_receipts()?;
            cleanup_published_part(&entry, &metadata);
            session.commit(last, || Ok(()))?;
            let info = transfer_info(session.id, &metadata, Direction::Receive, &peer);
            drop(entry);
            completed(&info, &metadata);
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
                completed(&info, metadata);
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
    let _recording = Recording::start(&info);
    let mut approved = false;
    let mut publishing = false;
    let mut failure_status = TransferStatus::Rejected;
    let result = (|| -> io::Result<()> {
        let directory = if accepted.is_some() {
            directory.to_owned()
        } else {
            approval::request(
                session,
                stream,
                &Offer {
                    peer_id,
                    filename: &header.filename,
                    total_bytes: header.filesize,
                    receive_directory: saved
                        .as_ref()
                        .map_or(directory, |metadata| metadata.location.as_path()),
                    resuming: saved.is_some(),
                    contents: Contents::File,
                },
            )?
            .place
            .of_file(&header.filename)
        };
        approved = true;
        session.check()?;
        // The files of a batch were checked together.
        if accepted.is_none() {
            let kept = saved.as_ref().map_or(0, |metadata| metadata.offset);
            require_bytes(&directory, header.filesize.saturating_sub(kept))
                .map_err(|failure| failure.error)?;
        }

        let (mut file, metadata) = if let Some(metadata) = &mut saved {
            let path = entry.part_path(metadata);
            (
                open_part(&path, metadata).inspect_err(|_| {
                    failure_status = TransferStatus::InvalidPartial;
                })?,
                metadata,
            )
        } else {
            fs::create_dir_all(&directory)?;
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
        let mut hasher = hash_prefix(&mut file, offset, || session.check())?;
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
            files_done: None,
            reused_bytes: None,
        });
        let mut written = offset;
        diagnostics::copy_started(&stream.sock);
        let copied = copy_with_checkpoints(
            stream,
            &mut file,
            &info,
            &mut hasher,
            &entry,
            metadata,
            |position| {
                written = position;
                session.check()
            },
        );
        diagnostics::copy_finished(&stream.sock);
        let received = copied.and_then(|()| {
            let mut trailer = [0; 32];
            stream.read_exact(&mut trailer)?;
            Ok(trailer)
        });
        stream.sock.replace_read_timeout(previous_timeout);
        let trailer = match received {
            Err(error) => {
                if is_interruption(&error) && written > metadata.offset && session.check().is_ok() {
                    metadata.offset = written;
                    metadata.prefix_sha256 = digest(&hasher);
                    checkpoint(&entry, metadata, &file)?;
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
        let mut progress = (metadata.total_bytes >= LONG_STEP)
            .then(|| PhaseProgress::new(&info, "verifying", metadata.total_bytes));
        timed(Stage::DataSync, || file.sync_all())?;
        file.rewind()?;
        let verified =
            hash_prefix(&mut file, metadata.total_bytes, || {
                if let Some(progress) = &mut progress {
                    progress.advance(BUFFER_SIZE as u64);
                }
                session.check()
            })
            .map_err(|error| {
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
            let linked = publish(&entry.part_path(metadata), &destination)?;
            publishing = true;
            let published = open_incoming_file(&destination, false)?;
            // On some volumes, a new name changes the number of a file.
            if published.metadata()?.len() != metadata.total_bytes
                || linked && file_identity(&published)? != witness
            {
                return Err(invalid_partial());
            }
            sync_directory(&metadata.location)?;
            entry.record_receipt()
        })?;
        drop(file);
        cleanup_published_part(&entry, metadata);
        Ok(())
    })();

    match result {
        Ok(()) => {
            drop(entry);
            if let Some(metadata) = &saved {
                completed(&info, metadata);
            }
            send_status(stream, TransferStatus::Complete)
        }
        Err(error) => {
            let error = recognize_pause(stream, error);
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

/// Give a verified file its own name, which never replaces anything. Returns whether it
/// also keeps its old name until the receipt is durable. Volumes without hard links, for
/// example with exFAT or on a network, only allow a rename.
fn publish(part: &Path, destination: &Path) -> io::Result<bool> {
    match fs::hard_link(part, destination) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        Err(_) => rename_new(part, destination).map(|()| false),
    }
}

/// Finish a publication that was interrupted before its receipt was saved.
/// Returns false if the file has not been published.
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
    let witness = file_identity(&published)?;
    let mut file = match open_incoming_file(&part, false) {
        Ok(file) => {
            if file_identity(&file)? != witness {
                return Err(invalid_partial());
            }
            file
        }
        // The file was renamed. Only its content can prove that now.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            open_incoming_file(&destination, false)?
        }
        Err(error) => return Err(error),
    };
    let calculated = hash_prefix(&mut file, metadata.total_bytes, || session.check())?;
    if digest(&calculated) != metadata.sha256 || file.read(&mut [0_u8; 1])? != 0 {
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

pub fn cleanup_published_part(entry: &Entry<'_>, metadata: &Metadata) {
    if let Err(error) = entry.cleanup_published_part(metadata) {
        eprintln!("Failed to clean up completed partial transfer: {error}");
    }
}

/// Checkpoints are saved on another thread, because copying would otherwise stop
/// for every disk flush. Only one runs at a time, so a disk with slow flushes gets
/// fewer of them. A crash never loses more than twice the limit. All checkpoints
/// have ended when this returns.
fn copy_with_checkpoints(
    reader: &mut impl Read,
    file: &mut File,
    info: &TransferInfo,
    hasher: &mut Sha256,
    entry: &Entry<'_>,
    metadata: &mut Metadata,
    mut advanced: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<()> {
    let offset = metadata.offset;
    // Windows runs the operations of one handle in turn, so writing would still
    // wait for a flush of the same handle.
    let flushed = if metadata.total_bytes - offset >= CHECKPOINT_INTERVAL {
        let flushed = open_incoming_file(&entry.part_path(metadata), true)?;
        if file_identity(&flushed)? != file_identity(file)? {
            return Err(invalid_partial());
        }
        Some(flushed)
    } else {
        None
    };

    thread::scope(|scope| {
        let mut scheduled = offset;
        let mut limit = CHECKPOINT_INTERVAL;
        let mut running: Option<Checkpoint<'_>> = None;
        let copied = copy_range(reader, file, info, hasher, offset, |position, hash| {
            advanced(position)?;
            let Some(flushed) = &flushed else {
                return Ok(());
            };
            let busy = running.as_ref().is_some_and(|last| !last.is_finished());
            if position - scheduled < if busy { limit } else { CHECKPOINT_INTERVAL } {
                return Ok(());
            }
            if let Some(previous) = running.take() {
                let (saved, time) = timed(Stage::CheckpointWait, || joined(previous))?;
                *metadata = saved;
                limit = next_limit(limit, time);
            }
            scheduled = position;
            let mut next = metadata.clone();
            next.offset = position;
            next.prefix_sha256 = digest(hash);
            let recording = diagnostics::current();
            running = Some(thread::Builder::new().spawn_scoped(scope, move || {
                diagnostics::adopt(recording);
                let start = Instant::now();
                checkpoint(entry, &next, flushed)?;
                Ok((next, start.elapsed()))
            })?);
            Ok(())
        });
        let saved = match running {
            Some(last) => {
                timed(Stage::CheckpointWait, || joined(last)).map(|(saved, _)| *metadata = saved)
            }
            None => Ok(()),
        };
        copied.and(saved)
    })
}

/// The saved metadata and how long saving took.
type Checkpoint<'scope> = thread::ScopedJoinHandle<'scope, io::Result<(Metadata, Duration)>>;

fn joined(checkpoint: Checkpoint<'_>) -> io::Result<(Metadata, Duration)> {
    checkpoint
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// More data per checkpoint helps when each flush has a fixed cost. When writing
/// itself is slow, waiting for a large flush could exceed the peer's timeout.
pub fn next_limit(limit: u64, time: Duration) -> u64 {
    let limit = if time < FAST_CHECKPOINT {
        limit * 2
    } else {
        limit / 2
    };
    limit.clamp(CHECKPOINT_INTERVAL, CHECKPOINT_LIMIT)
}

/// The file must be durable before a manifest claims so.
fn checkpoint(entry: &Entry<'_>, metadata: &Metadata, file: &File) -> io::Result<()> {
    timed(Stage::Checkpoint, || {
        timed(Stage::DataSync, || file.sync_data())?;
        entry.save(metadata)
    })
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

pub fn open_incoming_file(path: &Path, writable: bool) -> io::Result<File> {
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
pub type FileId = u64;
#[cfg(windows)]
pub type FileId = [u8; 16];

/// The volume and the number of a file or folder on it.
#[cfg(unix)]
pub fn file_identity(file: &File) -> io::Result<(u64, FileId)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
pub fn file_identity(file: &File) -> io::Result<(u64, FileId)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
    };
    // SAFETY: FileIdInfo fills a FILE_ID_INFO structure.
    if let Ok(info) = unsafe { windows_file_info::<FILE_ID_INFO>(file, FileIdInfo) } {
        return Ok((info.VolumeSerialNumber, info.FileId.Identifier));
    }
    // FAT volumes and some network shares only know shorter numbers.
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: The handle is live and the call fills the structure if it succeeds.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    let mut identity = [0; 16];
    identity[..8].copy_from_slice(&index.to_le_bytes());
    Ok((u64::from(info.dwVolumeSerialNumber), identity))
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

pub fn ensure_destination_available(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Destination already exists",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Hash the next bytes of a file. The check runs before every part of them.
pub fn hash_prefix(
    file: &mut File,
    mut size: u64,
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<Sha256> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; size.min(BUFFER_SIZE as u64) as usize];
    while size != 0 {
        check()?;
        let wanted = size.min(BUFFER_SIZE as u64) as usize;
        timed(Stage::DiskRead, || file.read_exact(&mut buffer[..wanted]))?;
        timed(Stage::Hash, || hash.update(&buffer[..wanted]));
        size -= wanted as u64;
    }
    Ok(hash)
}

fn hash_source_prefix(file: &mut File, size: u64, session: &Session) -> io::Result<Sha256> {
    changed_if_short(hash_prefix(file, size, || session.check()))
}

fn changed_if_short(hashed: io::Result<Sha256>) -> io::Result<Sha256> {
    hashed.map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof && !is_pause(&error) {
            source_changed()
        } else {
            error
        }
    })
}

pub fn digest(hash: &Sha256) -> [u8; 32] {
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

pub fn transfer_info(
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
    info.file_count = metadata.folder.as_ref().map(|folder| folder.files);
    info
}

pub fn completed(info: &TransferInfo, metadata: &Metadata) {
    let sha256 = info
        .file_count
        .is_none()
        .then(|| hash_to_hex(&metadata.sha256));
    // The location of a sent file is its source.
    let location = match metadata.address {
        Some(_) => None,
        None => plain_path(&metadata.location),
    };
    diagnostics::report_steps(info);
    emit(Event::TransferCompleted {
        transfer: info,
        sha256: sha256.as_deref(),
        location: location.as_deref(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// Copy `available` of `total` bytes. Returns the outcome, the metadata known
    /// to the transfer and the saved one.
    fn copy(
        available: u64,
        total: u64,
        change: impl FnOnce(&mut Metadata),
    ) -> (io::Result<()>, u64, Metadata, Metadata) {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::at(&temporary.path().join("resume")).unwrap();
        let peer = "a".repeat(64);
        let key = format!("r-{peer}-{KEY_ID}");
        let entry = store.entry(&key).unwrap();
        let location = temporary.path().canonicalize().unwrap();
        let mut metadata =
            Metadata::new(key, "file.bin".into(), peer, total, [0; 32], location, None);
        entry.create(&metadata).unwrap();
        let mut file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(entry.part_path(&metadata))
            .unwrap();
        change(&mut metadata);

        let info = transfer_info(1, &metadata, Direction::Receive, "test");
        let mut position = 0;
        let result = copy_with_checkpoints(
            &mut io::repeat(7).take(available),
            &mut file,
            &info,
            &mut Sha256::new(),
            &entry,
            &mut metadata,
            |bytes| {
                position = bytes;
                Ok(())
            },
        );
        let saved = entry.load().unwrap();
        file.rewind().unwrap();
        let mut prefix = Sha256::new();
        io::copy(&mut (&file).take(saved.offset), &mut prefix).unwrap();
        assert_eq!(digest(&prefix), saved.prefix_sha256);
        (result, position, metadata, saved)
    }

    #[test]
    fn checkpoints_have_ended_when_copying_ends() {
        let available = CHECKPOINT_LIMIT + CHECKPOINT_INTERVAL + 1000;
        let (result, position, metadata, saved) = copy(available, 2 * available, |_| {});

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(position, available);
        // Even a slow disk has started a second one by now.
        assert!(saved.offset > CHECKPOINT_INTERVAL);
        assert_eq!(metadata.offset, saved.offset);
        assert_eq!(metadata.prefix_sha256, saved.prefix_sha256);
    }

    #[test]
    fn only_a_disk_with_fast_checkpoints_gets_fewer_of_them() {
        let mut limit = CHECKPOINT_INTERVAL;
        for expected in [2, 4, 8, 8] {
            limit = next_limit(limit, Duration::from_millis(400));
            assert_eq!(limit, expected * CHECKPOINT_INTERVAL);
        }
        for expected in [4, 2, 1, 1] {
            limit = next_limit(limit, Duration::from_secs(3));
            assert_eq!(limit, expected * CHECKPOINT_INTERVAL);
        }
    }

    #[test]
    fn failed_checkpoint_stops_the_transfer() {
        let total = 4 * CHECKPOINT_INTERVAL;
        let (result, _, metadata, saved) = copy(total, total, |metadata| metadata.version = 0);

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!((metadata.offset, saved.offset), (0, 0));
    }
}
