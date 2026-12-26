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
//!
//! A Smart Folder Update is an ONB8 session. It adds a comparison with an earlier version
//! between the second and the third step, which `folder_update` describes.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::approval::{self, Contents, Offer};
use crate::diagnostics::{self, Recording, Step, within};
use crate::events::{Direction, Event, TransferInfo, emit};
use crate::folder::exclusions::Rules;
use crate::folder::{self, MAX_MANIFEST_SIZE, Manifest, scan};
use crate::folder_staging::{
    Failure, Staging, available_name, native, recover_publication, require_space,
};
use crate::folder_update::{ordered, read_reused, receive_hashes, report, send_hashes};
use crate::host;
use crate::integrity;
use crate::progress::{PhaseProgress, TransferProgress};
use crate::protocol::{
    ResumeHeader, TransferStatus, expect_status, folder_confirmed, receive_position,
    receive_resume_header, refusal, send_position, send_resume_header, send_status,
};
use crate::resume_store::{Entry, FolderState, Metadata, Store, UpdateState, hex, wire_id};
use crate::resume_transfer::{
    cleanup_published_part, completed, digest, hash_prefix, new_entry, sender_completed,
    transfer_info,
};
use crate::session::{Session, is_pause};
use crate::tls::{ClientTls, ServerTls, recognize_pause, settle_pause};
use crate::transfer::{BUFFER_SIZE, copy_file, emit_failure, is_interruption};

/// The sender may have to wait for its disk or for a file from the cloud.
const DATA_TIMEOUT: Duration = Duration::from_secs(120);
pub const HEARTBEAT: Duration = Duration::from_secs(5);
/// How often the sender looks for a refusal while it transmits data.
const REFUSAL_POLL: Duration = Duration::from_millis(500);
/// How long the receiver keeps reading, so that the sender sees a refusal.
const REFUSAL_WAIT: Duration = Duration::from_secs(3);

pub fn send_new(
    stream: &mut ClientTls,
    session: &Session,
    store: &Store,
    peer_id: &str,
    path: &Path,
    update: bool,
    exclusions: Rules,
) -> io::Result<()> {
    let (location, manifest) = read_source(path, &exclusions, session)?;
    let (key, entry) = new_entry(store)?;
    let mut metadata = Metadata::new(
        key,
        manifest.root().to_owned(),
        peer_id.to_owned(),
        manifest.total_bytes(),
        Sha256::digest(manifest.encode()).into(),
        location,
        Some(stream.sock.peer_addr()?.to_string()),
    );
    metadata.folder = Some(FolderState {
        exclusions: (!exclusions.is_empty()).then_some(exclusions),
        ..new_state(&manifest, update)
    });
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
    let update = metadata
        .folder
        .as_ref()
        .is_some_and(|folder| folder.update.is_some());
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
            within(Step::Wait, || folder_confirmed(stream)).inspect_err(|error| {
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

        let mut files: Vec<_> = manifest.files().collect();
        let mut found = UpdateState::default();
        let mut announced = None;
        if update {
            let mut based = [0];
            stream.read_exact(&mut based)?;
            found.based = based[0] == 1;
            if found.based {
                let hashes = within(Step::Compare, || {
                    let hashes = send_hashes(stream, session, &metadata.location, &files, &info)?;
                    PhaseProgress::new(&info, "copying", 0);
                    if folder_confirmed(stream)? {
                        return Err(refusal(TransferStatus::Complete as u8));
                    }
                    Ok(hashes)
                })?;
                let reused = read_reused(stream, files.len())?;
                files = ordered(&files, &reused);
                announced = Some(ordered(&hashes, &reused));
                let identical = reused.iter().filter(|reused| **reused).count();
                found.identical_files = identical as u32;
                found.identical_bytes = files[..identical].iter().map(|file| file.size).sum();
            } else if confirmed(stream)? {
                return Err(refusal(TransferStatus::Complete as u8));
            }
            report(&info, &found, false);
        }

        let position = receive_position(stream)?;
        let done = position.files_done as usize;
        let next = files.get(done);
        if done > files.len()
            || position.offset > next.map_or(0, |file| file.size)
            || (!resume && (position.files_done, position.offset) != (found.identical_files, 0))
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
            let hasher = hash_prefix(&mut source.file, position.offset, || session.check())?;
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
        let reused = done.min(found.identical_files as usize);
        emit(Event::TransferStarted {
            transfer: &info,
            offset,
            files_done: Some(position.files_done),
            reused_bytes: update.then(|| files[..reused].iter().map(|file| file.size).sum()),
        });
        let mut progress = TransferProgress::of_folder(&info, offset, position.files_done);
        diagnostics::copy_started(&stream.sock);
        // Small files share their records.
        let mut writer = BufWriter::with_capacity(BUFFER_SIZE, Watched::new(stream));
        let copied = files
            .iter()
            .enumerate()
            .skip(done)
            .try_for_each(|(index, file)| {
                let (mut source, mut hasher, offset) = match partial.take() {
                    Some(partial) => partial,
                    None => (open_source(&metadata.location, file)?, Sha256::new(), 0),
                };
                copy_file(
                    &mut source.file,
                    &mut writer,
                    &mut progress,
                    &mut hasher,
                    offset..file.size,
                    |_, _| session.check(),
                )
                .map_err(|error| {
                    if source.is_unchanged() {
                        error
                    } else {
                        changed(file)
                    }
                })?;
                if source.file.read(&mut [0_u8; 1])? != 0 || !source.is_unchanged() {
                    return Err(changed(file));
                }
                let sha256 = digest(&hasher);
                // The receiver has compared its files with the announced digests.
                if announced
                    .as_ref()
                    .is_some_and(|hashes| hashes[index] != sha256)
                {
                    return Err(changed(file));
                }
                writer.write_all(&sha256)?;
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
        PhaseProgress::new(&info, "verifying", 0);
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
pub struct Watched<'a> {
    stream: &'a mut ClientTls,
    checked: Instant,
}

impl<'a> Watched<'a> {
    pub fn new(stream: &'a mut ClientTls) -> Self {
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

fn new_state(manifest: &Manifest, update: bool) -> FolderState {
    FolderState {
        files: manifest.files().count() as u32,
        update: update.then(UpdateState::default),
        ..FolderState::default()
    }
}

fn read_source(
    path: &Path,
    exclusions: &Rules,
    session: &Session,
) -> io::Result<(PathBuf, Manifest)> {
    within(Step::Scan, || list_source(path, exclusions, session))
}

fn list_source(
    path: &Path,
    exclusions: &Rules,
    session: &Session,
) -> io::Result<(PathBuf, Manifest)> {
    let exclusions = exclusions
        .compile()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if let Some(manifest) = host::read_folder(path, &exclusions, &mut || session.check()) {
        return Ok((path.to_owned(), manifest?));
    }
    let scan = scan::scan_selected(path, &exclusions, false, || session.check())?;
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
    // The same rules apply for the whole life of a transfer.
    let exclusions = metadata.folder.as_ref().and_then(|folder| folder.exclusions.clone());
    let (_, manifest) = read_source(&metadata.location, &exclusions.unwrap_or_default(), session)?;
    if Sha256::digest(manifest.encode())[..] != metadata.sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The contents of the source folder changed",
        ));
    }
    Ok(manifest)
}

/// An open file of the folder that is sent.
pub struct Source {
    pub file: File,
    size: u64,
    modified: i64,
}

impl Source {
    pub fn is_unchanged(&self) -> bool {
        self.file.metadata().is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.len() == self.size
                && scan::modified(&metadata) == self.modified
        })
    }
}

/// Open a source file if it is still the one in the manifest.
pub fn open_source(root: &Path, file: &folder::File<'_>) -> io::Result<Source> {
    let cannot_open = |error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("Cannot open “{}”: {error}", file.path),
        )
    };
    if let Some(opened) = host::open_folder_file(root, file) {
        let opened = opened.map_err(cannot_open)?;
        let source = Source {
            size: file.size,
            // The program that owns the folder can tell another time than the system.
            modified: scan::modified(&opened.metadata()?),
            file: opened,
        };
        return if source.is_unchanged() { Ok(source) } else { Err(changed(file)) };
    }
    let path = native(root, file.path);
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
    let source = Source {
        file: options.open(&path).map_err(cannot_open)?,
        size: file.size,
        modified: file.modified,
    };
    if !source.is_unchanged() {
        return Err(changed(file));
    }
    Ok(source)
}

pub fn changed(file: &folder::File<'_>) -> io::Error {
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
    update: bool,
) -> io::Result<()> {
    let offer = receive_resume_header(stream)?;
    let key = format!("r-{peer_id}-{}", hex(&offer.id));
    let entry = store.wait_for_entry(&key).inspect_err(|_| {
        let _ = send_status(stream, TransferStatus::Rejected);
    })?;
    let record_key = key.clone();
    let peer = stream.sock.peer_addr()?.to_string();
    // Drop the entry before replying with a terminal status so an immediate retry can lock it.
    let saved = match find_saved(&entry, &offer, peer_id, session, update) {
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
            metadata.folder = Some(new_state(&manifest, update));
            metadata
        }
    };
    let mut info = transfer_info(session.id, &metadata, Direction::Receive, &peer);
    let recorded = info.clone();
    // The user must see the times whatever becomes of the folder.
    let _recording = Recording::start(&recorded);
    let mut approved = false;
    let mut stored = resuming;
    let mut started = resuming;
    let mut published = false;
    let result = (|| -> Result<(), Failure> {
        require_space(&metadata.location, &manifest, metadata.offset)?;
        let approval = approval::request(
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
                    update,
                },
            },
        )?;
        approved = true;
        session.check()?;
        let directory = approval.place.directory;
        if directory != metadata.location {
            require_space(&directory, &manifest, 0)?;
            metadata.filename = available_name(&directory, manifest.root())?;
            metadata.location = directory;
        }
        let info = &TransferInfo {
            filename: metadata.filename.clone(),
            ..info.clone()
        };

        let mut announced = None;
        if update {
            // The copies of a resumed transfer are already there. Only their digests
            // are needed again.
            let based = match (&metadata.folder, resuming) {
                (Some(state), true) => state.update.as_ref().is_some_and(|update| update.based),
                _ => approval.base.is_some(),
            };
            send_status(stream, TransferStatus::Ready)?;
            stream.write_all(&[u8::from(based)])?;
            stream.flush()?;
            if based {
                stream.sock.replace_read_timeout(DATA_TIMEOUT);
                announced = Some(within(Step::Compare, || {
                    receive_hashes(stream, session, &manifest, info)
                })?);
            }
        }

        let mut heartbeat = Heartbeat::new(stream, session);
        let mut beat = || heartbeat.beat();
        let mut staging = if resuming {
            Staging::open(&entry, &manifest, &mut metadata, announced, &mut beat)?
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
            let mut staging = Staging::create(&entry, &manifest, &mut metadata, &mut beat)?;
            if let (Some(base), Some(announced)) = (&approval.base, &announced) {
                let mut phase = PhaseProgress::new(info, "copying", info.total_bytes);
                within(Step::Compare, || {
                    staging.reuse(base, announced, &mut phase, &mut beat)
                })?;
            }
            staging
        };
        if let Some(found) = staging.update() {
            report(info, found, true);
        }

        let position = staging.position();
        send_status(stream, TransferStatus::Ready)?;
        if let Some(reused) = staging.reused_files() {
            stream.write_all(&reused)?;
        }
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
            reused_bytes: staging.reused_bytes(),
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
        PhaseProgress::new(info, "verifying", 0);
        let digests = staging.verify(&mut beat)?;
        host::folder_verified(staging.directory(), &manifest, &digests)?;
        integrity::record(&record_key, &manifest, &digests);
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
            // The sender cannot resume a transfer that it never started. Copies from an
            // earlier version take much space, so they do not wait for their expiry.
            let unused = !started && (update || !is_interruption(&error));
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
    update: bool,
) -> Result<Saved, Failure> {
    let matches_offer = |metadata: &Metadata| {
        offer.resume
            && metadata
                .folder
                .as_ref()
                .is_some_and(|folder| folder.update.is_some() == update)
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
