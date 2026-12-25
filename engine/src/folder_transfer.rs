//! ONB6 sessions, which transfer one folder.
//!
//! 1. The sender offers a transfer ID and the digest of its manifest. The
//!    receiver answers `Ready`, or `Complete` if it already has the folder.
//! 2. The sender transmits the manifest. The receiver checks it, asks its user
//!    once and answers `Ready` with the position where the data continues.
//! 3. The sender compares the partly received file and answers `Ready`. Then it
//!    transmits the remaining files, each followed by its SHA-256 digest.
//! 4. The sender repeats the manifest digest. The receiver reads the whole folder
//!    again, publishes it and answers `Complete`.
//!
//! `Working` tells the sender that a long step of the receiver goes on.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::approval::{self, Contents, Offer};
use crate::diagnostics::{self, Recording};
use crate::events::{Direction, Event, TransferInfo, emit};
use crate::folder::{self, MAX_MANIFEST_SIZE, Manifest, scan};
use crate::folder_staging::{
    Failure, Staging, available_name, native, recover_publication, require_space,
};
use crate::progress::TransferProgress;
use crate::protocol::{
    ResumeHeader, TransferStatus, expect_status, folder_confirmed, receive_position,
    receive_resume_header, refusal, send_position, send_resume_header, send_status,
};
use crate::resume_store::{Entry, FolderState, Metadata, Store, hex, wire_id};
use crate::resume_transfer::{
    cleanup_published_part, completed, digest, hash_prefix, new_entry, sender_completed,
    transfer_info,
};
use crate::session::{Session, is_pause};
use crate::tls::{ClientTls, ServerTls, recognize_pause, settle_pause};
use crate::transfer::{BUFFER_SIZE, copy_file, emit_failure, is_interruption};

/// The sender may have to wait for its disk or for a file from the cloud.
const DATA_TIMEOUT: Duration = Duration::from_secs(120);
const HEARTBEAT: Duration = Duration::from_secs(5);
/// How often the sender looks for a refusal while it transmits data.
const REFUSAL_POLL: Duration = Duration::from_millis(500);
/// How long the receiver keeps reading, so that the sender sees a refusal.
const REFUSAL_WAIT: Duration = Duration::from_secs(3);

pub fn send_new(
    stream: &mut ClientTls,
    session: &Session,
    store: &Store,
    path: &Path,
) -> io::Result<()> {
    let peer = std::env::var("ONYX_EXPECTED_PEER").map_err(io::Error::other)?;
    let (location, manifest) = read_source(path, session)?;
    let (key, entry) = new_entry(store)?;
    let mut metadata = Metadata::new(
        key,
        manifest.root().to_owned(),
        peer,
        manifest.total_bytes(),
        Sha256::digest(manifest.encode()).into(),
        location,
        Some(stream.sock.peer_addr()?.to_string()),
    );
    metadata.folder = Some(new_state(&manifest));
    send(stream, session, &entry, metadata, Some(manifest))
}

pub fn resume(
    stream: &mut ClientTls,
    session: &Session,
    entry: &Entry<'_>,
    metadata: Metadata,
) -> io::Result<()> {
    send(stream, session, entry, metadata, None)
}

/// Only a new transfer already has its manifest.
fn send(
    stream: &mut ClientTls,
    session: &Session,
    entry: &Entry<'_>,
    mut metadata: Metadata,
    mut manifest: Option<Manifest>,
) -> io::Result<()> {
    let resume = manifest.is_none();
    let peer = stream.sock.peer_addr()?.to_string();
    let info = transfer_info(session.id, &metadata, Direction::Send, &peer);
    let _recording = Recording::start(&info);
    let mut retained = resume;
    let mut unavailable = false;
    let result = (|| {
        // A sender waiting for the final status can ask without its source.
        if resume && !metadata.awaiting_receipt {
            manifest = Some(read_same_source(&metadata, session)?);
        }
        send_resume_header(
            stream,
            &ResumeHeader {
                id: wire_id(&metadata.key),
                sha256: metadata.sha256,
                resume,
            },
        )?;
        emit(Event::TransferAwaitingReceiver { transfer: &info });

        let mut confirmed = |stream: &mut ClientTls| {
            folder_confirmed(stream).inspect_err(|error| {
                unavailable = resume
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    );
            })
        };
        if confirmed(stream)? {
            return session.commit(true, || Ok(()));
        }
        let manifest = match manifest {
            Some(manifest) => manifest,
            None => read_same_source(&metadata, session)?,
        };
        send_encoded(stream, &manifest.encode())?;
        if confirmed(stream)? {
            return Err(refusal(TransferStatus::Complete as u8));
        }

        let position = receive_position(stream)?;
        let files: Vec<_> = manifest.files().collect();
        let done = position.files_done as usize;
        let next = files.get(done);
        if done > files.len()
            || position.offset > next.map_or(0, |file| file.size)
            || (!resume && (done, position.offset) != (0, 0))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid folder resume position",
            ));
        }
        let mut partial = None;
        if let Some(file) = next
            && position.offset != 0
        {
            let mut source = open_source(&metadata.location, file)?;
            let hasher = hash_prefix(&mut source, position.offset, || session.check())?;
            if digest(&hasher) != position.prefix_sha256 {
                let _ = send_status(stream, TransferStatus::InvalidPartial);
                unavailable = resume;
                return Err(refusal(TransferStatus::InvalidPartial as u8));
            }
            partial = Some((source, hasher, position.offset));
        }
        if resume {
            metadata.address = Some(peer);
            entry.save(&metadata)?;
        } else {
            entry.create(&metadata)?;
            retained = true;
        }
        send_status(stream, TransferStatus::Ready)?;

        let offset = files[..done].iter().map(|file| file.size).sum::<u64>() + position.offset;
        emit(Event::TransferStarted {
            transfer: &info,
            offset,
            files_done: Some(position.files_done),
        });
        let mut progress = TransferProgress::of_folder(&info, offset, position.files_done);
        diagnostics::copy_started(&stream.sock);
        // Small files share their records.
        let mut writer = BufWriter::with_capacity(BUFFER_SIZE, Watched::new(stream));
        let copied = files[done..]
            .iter()
            .try_for_each(|file| {
                let (mut source, mut hasher, offset) = match partial.take() {
                    Some(partial) => partial,
                    None => (open_source(&metadata.location, file)?, Sha256::new(), 0),
                };
                copy_file(
                    &mut source,
                    &mut writer,
                    &mut progress,
                    &mut hasher,
                    offset..file.size,
                    |_, _| session.check(),
                )
                .map_err(|error| {
                    if is_unchanged(&source, file) {
                        error
                    } else {
                        changed(file)
                    }
                })?;
                if source.read(&mut [0_u8; 1])? != 0 || !is_unchanged(&source, file) {
                    return Err(changed(file));
                }
                writer.write_all(&digest(&hasher))?;
                progress.file_done();
                Ok(())
            })
            .and_then(|()| writer.flush());
        // Unsent data must not follow a failure.
        drop(writer.into_parts());
        diagnostics::copy_finished(&stream.sock);
        copied.inspect_err(|error| {
            // The receiver's disk can never hold this folder.
            unavailable = error.kind() == io::ErrorKind::Unsupported;
        })?;
        progress.finish();

        if !metadata.awaiting_receipt {
            metadata.awaiting_receipt = true;
            entry.save(&metadata)?;
        }
        stream.write_all(&metadata.sha256)?;
        stream.flush()?;
        if !folder_confirmed(stream)? {
            return Err(refusal(TransferStatus::Ready as u8));
        }
        session.commit(true, || Ok(()))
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
            // Nothing is saved for a folder that has not started. It stays unsent.
            if retained || cancelled || !is_pause(&error) {
                emit_failure(&info, &error, cancelled);
            }
            Err(error)
        }
    }
}

/// The receiver sends nothing while it receives data, unless it has to stop.
struct Watched<'a> {
    stream: &'a mut ClientTls,
    checked: Instant,
}

impl<'a> Watched<'a> {
    fn new(stream: &'a mut ClientTls) -> Self {
        Self {
            stream,
            checked: Instant::now(),
        }
    }

    fn check(&mut self) -> io::Result<()> {
        self.checked = Instant::now();
        let mut status = [0];
        let timeout = self.stream.sock.replace_read_timeout(Duration::ZERO);
        let result = self.stream.read(&mut status);
        self.stream.sock.replace_read_timeout(timeout);
        match result {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => Err(refusal(status[0])),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl Write for Watched<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.checked.elapsed() >= REFUSAL_POLL {
            self.check()?;
        }
        self.stream.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn new_state(manifest: &Manifest) -> FolderState {
    FolderState {
        files: manifest.files().count() as u32,
        ..FolderState::default()
    }
}

fn read_source(path: &Path, session: &Session) -> io::Result<(PathBuf, Manifest)> {
    let scan = scan::scan(path, || session.check())?;
    if let Some(manifest) = scan.manifest {
        return Ok((scan.location, manifest));
    }
    let mut problems = scan
        .issues
        .iter()
        .filter(|issue| !issue.problem.is_skipped());
    let first = problems.next().map_or(String::new(), |issue| {
        format!(" “{}”: {}.", issue.path, issue.problem)
    });
    let more = match problems.count() {
        0 => String::new(),
        count => format!(" {count} more entries have problems."),
    };
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("This folder cannot be sent.{first}{more}"),
    ))
}

fn read_same_source(metadata: &Metadata, session: &Session) -> io::Result<Manifest> {
    let (_, manifest) = read_source(&metadata.location, session)?;
    if Sha256::digest(manifest.encode())[..] != metadata.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The contents of the source folder changed",
        ));
    }
    Ok(manifest)
}

/// Open a source file if it is still the one in the manifest.
fn open_source(root: &Path, file: &folder::File<'_>) -> io::Result<File> {
    let path = native(root, file.path);
    let cannot_open = |error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("Cannot open “{}”: {error}", file.path),
        )
    };
    if !fs::symlink_metadata(&path).map_err(cannot_open)?.is_file() {
        return Err(changed(file));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // Something can still replace the file after the check above.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let source = options.open(&path).map_err(cannot_open)?;
    if !is_unchanged(&source, file) {
        return Err(changed(file));
    }
    Ok(source)
}

fn is_unchanged(source: &File, file: &folder::File<'_>) -> bool {
    source.metadata().is_ok_and(|metadata| {
        metadata.is_file()
            && metadata.len() == file.size
            && scan::modified(&metadata) == file.modified
    })
}

fn changed(file: &folder::File<'_>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("“{}” changed while the folder was being sent", file.path),
    )
}

/// Keeps the sender waiting during a long step, and notices a cancellation.
struct Heartbeat<'a> {
    stream: &'a mut ServerTls,
    session: &'a Session,
    last: Instant,
}

impl<'a> Heartbeat<'a> {
    fn new(stream: &'a mut ServerTls, session: &'a Session) -> Self {
        Self {
            stream,
            session,
            last: Instant::now(),
        }
    }

    fn beat(&mut self) -> io::Result<()> {
        self.session.check()?;
        if self.last.elapsed() >= HEARTBEAT {
            send_status(self.stream, TransferStatus::Working)?;
            self.last = Instant::now();
        }
        Ok(())
    }
}

pub fn receive_folder(
    stream: &mut ServerTls,
    directory: &Path,
    peer_id: &str,
    store: &Store,
    session: &Session,
) -> io::Result<()> {
    let offer = receive_resume_header(stream)?;
    let key = format!("r-{peer_id}-{}", hex(&offer.id));
    let entry = store.wait_for_entry(&key).inspect_err(|_| {
        let _ = send_status(stream, TransferStatus::Rejected);
    })?;
    let peer = stream.sock.peer_addr()?.to_string();
    // Drop the entry before replying with a terminal status so an immediate retry can lock it.
    let saved = match find_saved(&entry, &offer, peer_id, session) {
        Ok(Saved::Published(metadata)) => {
            drop(entry);
            let info = transfer_info(session.id, &metadata, Direction::Receive, &peer);
            completed(&info, &metadata);
            return send_status(stream, TransferStatus::Complete);
        }
        Ok(Saved::Partial(metadata)) => metadata,
        Err(failure) => {
            drop(entry);
            let _ = send_status(stream, failure.status);
            return Err(failure.error);
        }
    };
    send_status(stream, TransferStatus::Ready)?;
    let manifest = match receive_manifest(stream, &offer.sha256) {
        Ok(manifest) => manifest,
        Err(error) => {
            drop(entry);
            if !is_interruption(&error) {
                refuse(stream, TransferStatus::Rejected);
            }
            return Err(error);
        }
    };

    let resuming = saved.is_some();
    let mut metadata = match saved {
        Some(metadata) => metadata,
        None => {
            let mut metadata = Metadata::new(
                key,
                available_name(directory, manifest.root())?,
                peer_id.to_owned(),
                manifest.total_bytes(),
                offer.sha256,
                directory.to_owned(),
                None,
            );
            metadata.folder = Some(new_state(&manifest));
            metadata
        }
    };
    let mut info = transfer_info(session.id, &metadata, Direction::Receive, &peer);
    let mut approved = false;
    let mut stored = resuming;
    let mut started = resuming;
    let mut published = false;
    let result = (|| -> Result<(), Failure> {
        let _recording = Recording::start(&info);
        require_space(&metadata.location, &manifest, metadata.offset)?;
        let chosen = approval::request(
            session,
            stream,
            &Offer {
                peer_id,
                filename: manifest.root(),
                total_bytes: info.total_bytes,
                receive_directory: &metadata.location,
                resuming,
                contents: Contents::Folder {
                    file_count: info.file_count.unwrap_or(0),
                    saved_name: resuming.then_some(&metadata.filename),
                },
            },
        )?;
        approved = true;
        session.check()?;
        if chosen != metadata.location {
            require_space(&chosen, &manifest, 0)?;
            metadata.filename = available_name(&chosen, manifest.root())?;
            metadata.location = chosen;
        }
        let info = &TransferInfo {
            filename: metadata.filename.clone(),
            ..info.clone()
        };

        let mut heartbeat = Heartbeat::new(stream, session);
        let mut beat = || heartbeat.beat();
        let mut staging = if resuming {
            Staging::open(&entry, &manifest, &mut metadata, &mut beat)?
        } else {
            fs::create_dir_all(&metadata.location)?;
            metadata.location = metadata.location.canonicalize()?;
            entry.create(&metadata).map_err(|error| {
                let full = error.kind() == io::ErrorKind::StorageFull;
                let mut failure = Failure::from(error);
                if full {
                    // The number of saved transfers is limited, not the disk.
                    failure = Failure::new(
                        TransferStatus::StorageLimit,
                        io::ErrorKind::StorageFull,
                        "Partial transfer storage limit reached",
                    );
                }
                failure
            })?;
            stored = true;
            Staging::create(&entry, &manifest, &mut metadata, &mut beat)?
        };

        let position = staging.position();
        send_status(stream, TransferStatus::Ready)?;
        send_position(stream, &position)?;
        expect_status(stream, TransferStatus::Ready).map_err(|error| {
            let mismatch = error.kind() == io::ErrorKind::InvalidData;
            Failure {
                discard: mismatch,
                ..Failure::from(error)
            }
        })?;
        started = true;
        let offset = staging.received_bytes();
        emit(Event::TransferStarted {
            transfer: info,
            offset,
            files_done: Some(position.files_done),
        });
        let mut progress = TransferProgress::of_folder(info, offset, position.files_done);
        stream.sock.replace_read_timeout(DATA_TIMEOUT);
        diagnostics::copy_started(&stream.sock);
        let received = staging.receive(stream, &mut progress, session);
        diagnostics::copy_finished(&stream.sock);
        received?;
        progress.finish();

        let mut end = [0; 32];
        stream.read_exact(&mut end)?;
        if end != offer.sha256 {
            return Err(Failure::invalid_partial());
        }
        let mut heartbeat = Heartbeat::new(stream, session);
        let mut beat = || heartbeat.beat();
        staging.verify(&mut beat)?;
        staging.publish(session, &mut beat, &mut published)
    })();

    match result {
        Ok(()) => {
            cleanup_published_part(&entry, &metadata);
            drop(entry);
            // Another name can have been chosen since the approval.
            info.filename.clone_from(&metadata.filename);
            completed(&info, &metadata);
            send_status(stream, TransferStatus::Complete)
        }
        Err(Failure {
            status,
            error,
            discard,
        }) => {
            let error = recognize_pause(stream, error);
            let cancelled = session.finish();
            // The sender cannot resume a transfer that it never started.
            let unused = !started && !is_interruption(&error);
            if stored
                && !published
                && (cancelled || discard || unused)
                && let Err(cleanup) = entry.remove(&metadata)
            {
                if cancelled {
                    session.fail_cancellation();
                }
                let cleanup =
                    io::Error::other(format!("Cannot remove partial transfer: {cleanup}"));
                drop(entry);
                emit_failure(&info, &cleanup, false);
                refuse(stream, status);
                return Err(cleanup);
            }
            drop(entry);
            // The user must also learn why there was nothing to approve.
            if approved || cancelled || status == TransferStatus::DiskFull {
                emit_failure(&info, &error, cancelled);
            }
            if !cancelled && !is_interruption(&error) {
                refuse(stream, status);
            }
            Err(error)
        }
    }
}

enum Saved {
    Published(Metadata),
    Partial(Option<Metadata>),
}

fn find_saved(
    entry: &Entry<'_>,
    offer: &ResumeHeader,
    peer_id: &str,
    session: &Session,
) -> Result<Saved, Failure> {
    let matches_offer = |metadata: &Metadata| {
        offer.resume
            && metadata.folder.is_some()
            && metadata.sha256 == offer.sha256
            && metadata.peer_id == peer_id
    };
    let unavailable = |message| {
        Err(Failure::new(
            TransferStatus::ResumeUnavailable,
            io::ErrorKind::NotFound,
            message,
        ))
    };
    match entry.receipt() {
        Ok(metadata) if matches_offer(&metadata) => {
            entry.sync_receipts()?;
            cleanup_published_part(entry, &metadata);
            session.commit(true, || Ok(()))?;
            return Ok(Saved::Published(metadata));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(Failure::invalid_partial()),
    }
    match entry.load() {
        Ok(metadata) if metadata.discarded => unavailable("Partial transfer was discarded"),
        Ok(metadata) if matches_offer(&metadata) => {
            if recover_publication(entry, &metadata, session)? {
                cleanup_published_part(entry, &metadata);
                return Ok(Saved::Published(metadata));
            }
            Ok(Saved::Partial(Some(metadata)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound && !offer.resume => {
            Ok(Saved::Partial(None))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            unavailable("No matching partial transfer")
        }
        _ => Err(Failure::invalid_partial()),
    }
}

fn receive_manifest(stream: &mut ServerTls, sha256: &[u8; 32]) -> io::Result<Manifest> {
    let encoded = read_encoded(stream, MAX_MANIFEST_SIZE)?;
    if Sha256::digest(&encoded)[..] != *sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The folder manifest does not match its offer",
        ));
    }
    Manifest::decode(&encoded)
}

/// Transmit an encoded manifest after its length.
pub fn send_encoded(stream: &mut ClientTls, encoded: &[u8]) -> io::Result<()> {
    stream.write_all(&(encoded.len() as u32).to_be_bytes())?;
    stream.write_all(encoded)?;
    stream.flush()
}

pub fn read_encoded(stream: &mut ServerTls, limit: usize) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length);
    if length as usize > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The list of files is too large",
        ));
    }
    // The length is a claim, so memory grows only with the received data.
    let mut encoded = Vec::new();
    stream.take(length.into()).read_to_end(&mut encoded)?;
    if encoded.len() != length as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(encoded)
}

/// Closing a connection with unread data can discard the status on its way.
pub fn refuse(stream: &mut ServerTls, status: TransferStatus) {
    if send_status(stream, status).is_err() {
        return;
    }
    stream
        .sock
        .set_deadline(Some(Instant::now() + REFUSAL_WAIT));
    let mut buffer = vec![0; BUFFER_SIZE];
    while stream.read(&mut buffer).is_ok_and(|bytes| bytes != 0) {}
}
