//! The private directory where an incoming folder is put together. The folder
//! appears under its own name only after all of its contents have been verified.
use std::collections::VecDeque;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::diagnostics::{self, Stage, timed};
use crate::file_limits::MAX_FILENAME_LENGTH;
use crate::folder::{self, Manifest};
use crate::progress::TransferProgress;
use crate::protocol::{FolderPosition, TransferStatus};
use crate::resume_store::{Entry, Metadata, sync_directory};
use crate::resume_transfer::{
    CHECKPOINT_INTERVAL, FileId, digest, file_identity, hash_prefix, next_limit, open_incoming_file,
};
use crate::session::Session;
use crate::transfer::{copy_file, is_interruption};

/// Received files that are not durable yet.
const MAX_PENDING: usize = 64;
/// Small files share one update of the saved state.
const SAVE_INTERVAL: Duration = Duration::from_secs(1);
/// Another program, such as a virus scanner, can hold a new file for a moment.
const PUBLISH_RETRY: Duration = Duration::from_secs(15);
/// The usual allocation unit of a disk.
const BLOCK: u64 = 4096;

/// Why a folder cannot be received, and what the sender is told about it.
pub struct Failure {
    pub status: TransferStatus,
    pub error: io::Error,
    /// The saved part is of no more use.
    pub discard: bool,
}

impl Failure {
    pub fn new(status: TransferStatus, kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self {
            status,
            error: io::Error::new(kind, message.into()),
            discard: false,
        }
    }

    pub fn invalid_partial() -> Self {
        Self::new(
            TransferStatus::InvalidPartial,
            io::ErrorKind::InvalidData,
            "Partial transfer integrity check failed",
        )
    }

    fn discard(self) -> Self {
        Self {
            discard: true,
            ..self
        }
    }

    /// Creating an entry of a new folder fails this way only if the disk treats
    /// its name like that of an earlier one.
    pub fn creating(path: &str, error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::AlreadyExists {
            return Self::new(
                TransferStatus::NameCollision,
                io::ErrorKind::AlreadyExists,
                format!("This disk cannot store “{path}” beside an entry with a similar name"),
            )
            .discard();
        }
        if error.kind() == io::ErrorKind::StorageFull {
            return error.into();
        }
        io::Error::new(error.kind(), format!("Cannot create “{path}”: {error}")).into()
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::StorageFull {
            return Self::new(TransferStatus::DiskFull, error.kind(), "The disk is full");
        }
        Self {
            status: TransferStatus::Rejected,
            error,
            discard: false,
        }
    }
}

pub struct Staging<'a> {
    entry: &'a Entry<'a>,
    manifest: &'a Manifest,
    files: Vec<folder::File<'a>>,
    metadata: &'a mut Metadata,
    contents: PathBuf,
}

impl<'a> Staging<'a> {
    /// Create the directories of a new folder. Its metadata is already saved.
    pub fn create(
        entry: &'a Entry<'a>,
        manifest: &'a Manifest,
        metadata: &'a mut Metadata,
        beat: &mut dyn FnMut() -> io::Result<()>,
    ) -> Result<Self, Failure> {
        let part = entry.part_path(metadata);
        let builder = &mut DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(builder, 0o700);
        builder.create(&part)?;
        if let Some((_, second)) = manifest.case_collisions().first()
            && ignores_case(&part)?
        {
            let error = io::ErrorKind::AlreadyExists.into();
            return Err(Failure::creating(second, error));
        }
        // Only the outer directory is private. The inner one keeps the usual
        // permissions, because it becomes the received folder.
        let contents = part.join("data");
        fs::create_dir(&contents)?;
        for path in manifest.directories() {
            beat()?;
            fs::create_dir(native(&contents, path))
                .map_err(|error| Failure::creating(path, error))?;
        }
        sync_directory(&part)?;
        sync_directory(&metadata.location)?;
        Ok(Self::new(entry, manifest, metadata, contents))
    }

    /// Continue with the files that are still intact.
    pub fn open(
        entry: &'a Entry<'a>,
        manifest: &'a Manifest,
        metadata: &'a mut Metadata,
        beat: &mut dyn FnMut() -> io::Result<()>,
    ) -> Result<Self, Failure> {
        let part = entry.part_path(metadata);
        let contents = part.join("data");
        for directory in [&part, &contents] {
            require_directory(directory)?;
        }
        for path in manifest.directories() {
            beat()?;
            let directory = native(&contents, path);
            // A crash can lose a directory that was not durable yet.
            match fs::create_dir(&directory) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    require_directory(&directory)?;
                }
                result => result?,
            }
        }

        let mut staging = Self::new(entry, manifest, metadata, contents);
        let done = staging.state().files_done as usize;
        let intact = staging.intact_files(beat)?;
        let mut offset = 0;
        if intact == done && staging.state().file_offset != 0 {
            offset = staging.intact_prefix(beat)?;
        }
        staging.roll_back(intact, offset)?;
        // Remove what a crash left after the last saved state.
        for file in &staging.files[intact + usize::from(offset != 0)..] {
            beat()?;
            match fs::remove_file(native(&staging.contents, file.path)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        Ok(staging)
    }

    fn new(
        entry: &'a Entry<'a>,
        manifest: &'a Manifest,
        metadata: &'a mut Metadata,
        contents: PathBuf,
    ) -> Self {
        Self {
            entry,
            manifest,
            files: manifest.files().collect(),
            metadata,
            contents,
        }
    }

    fn state(&self) -> &crate::resume_store::FolderState {
        self.metadata.folder.as_ref().expect("a folder has a state")
    }

    pub fn received_bytes(&self) -> u64 {
        self.metadata.offset
    }

    pub fn position(&self) -> FolderPosition {
        FolderPosition {
            files_done: self.state().files_done,
            offset: self.state().file_offset,
            prefix_sha256: self.metadata.prefix_sha256,
        }
    }

    /// The number of complete files before the first missing or changed one.
    fn intact_files(&self, beat: &mut dyn FnMut() -> io::Result<()>) -> io::Result<usize> {
        let mut hashes = Vec::new();
        self.entry.open_hashes()?.read_to_end(&mut hashes)?;
        let done = self.state().files_done as usize;
        let (hashes, _) = hashes.as_chunks::<32>();
        for (index, (file, expected)) in self.files[..done].iter().zip(hashes).enumerate() {
            beat()?;
            let Some(mut opened) = self.open_file(file, file.size)? else {
                return Ok(index);
            };
            if digest(&hash_prefix(&mut opened, file.size, &mut *beat)?) != *expected {
                return Ok(index);
            }
        }
        Ok(done.min(hashes.len()))
    }

    /// How much of the file after the complete ones can be kept.
    fn intact_prefix(&self, beat: &mut dyn FnMut() -> io::Result<()>) -> io::Result<u64> {
        let offset = self.state().file_offset;
        let Some(file) = self.files.get(self.state().files_done as usize) else {
            return Ok(0);
        };
        if offset > file.size {
            return Ok(0);
        }
        let Some(mut opened) = self.open_file(file, offset)? else {
            return Ok(0);
        };
        if digest(&hash_prefix(&mut opened, offset, beat)?) != self.metadata.prefix_sha256 {
            return Ok(0);
        }
        // A crash can leave extra bytes after the last synchronized checkpoint.
        opened.set_len(offset)?;
        Ok(offset)
    }

    /// Open a received file without following a link. Returns nothing if it is
    /// not a file with at least the given size and at most its final size.
    fn open_file(&self, file: &folder::File<'_>, least: u64) -> io::Result<Option<File>> {
        match open_incoming_file(&native(&self.contents, file.path), true) {
            Ok(opened) => {
                let size = opened.metadata()?.len();
                Ok((least..=file.size).contains(&size).then_some(opened))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                Ok(None)
            }
            // A link that replaced the file.
            #[cfg(unix)]
            Err(error) if error.raw_os_error() == Some(libc::ELOOP) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Save that only this part of the folder is present.
    fn roll_back(&mut self, files: usize, offset: u64) -> io::Result<()> {
        let bytes: u64 = self.files[..files].iter().map(|file| file.size).sum();
        self.metadata.verified = false;
        self.metadata.offset = bytes + offset;
        if offset == 0 {
            self.metadata.prefix_sha256 = Sha256::digest([]).into();
        }
        let state = self.metadata.folder.as_mut().expect("a folder has a state");
        state.files_done = files as u32;
        state.file_offset = offset;
        state.identity = None;
        self.entry.save(self.metadata)?;
        self.entry.open_hashes()?.set_len(files as u64 * 32)
    }

    /// Receive the remaining files. Every one is followed by its SHA-256 digest.
    pub fn receive(
        &mut self,
        stream: &mut impl Read,
        progress: &mut TransferProgress<'_>,
        session: &Session,
    ) -> Result<(), Failure> {
        let mut hashes = self.entry.open_hashes()?;
        hashes.seek(SeekFrom::End(0))?;
        let (entry, metadata) = (self.entry, self.metadata.clone());
        let recording = diagnostics::current();
        let (saved, received) = thread::scope(|scope| {
            let (jobs, queue) = mpsc::channel();
            let (report, finished) = mpsc::channel();
            let saver = thread::Builder::new().spawn_scoped(scope, move || {
                diagnostics::adopt(recording);
                let mut metadata = metadata;
                let result = save_files(entry, &mut metadata, &mut hashes, &queue, &report);
                (metadata, result)
            })?;
            let mut pending = Pending {
                jobs,
                finished,
                sizes: VecDeque::new(),
                bytes: 0,
                limit: CHECKPOINT_INTERVAL,
            };
            let received = self.receive_files(stream, progress, session, &mut pending);
            drop(pending);
            let saved = saver
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            Ok::<_, io::Error>((saved, received))
        })?;
        let (metadata, result) = saved;
        *self.metadata = metadata;
        // Receiving also stops when saving has failed, but only this says why.
        result?;
        received
    }

    fn receive_files(
        &self,
        stream: &mut impl Read,
        progress: &mut TransferProgress<'_>,
        session: &Session,
        pending: &mut Pending,
    ) -> Result<(), Failure> {
        let mut offset = self.state().file_offset;
        for file in &self.files[self.state().files_done as usize..] {
            let path = native(&self.contents, file.path);
            let mut hasher = Sha256::new();
            let mut output = if offset == 0 {
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(|error| Failure::creating(file.path, error))?
            } else {
                let mut output = open_incoming_file(&path, true)?;
                // This also moves to the position where the data continues.
                hasher = hash_prefix(&mut output, offset, || session.check())?;
                output
            };
            let mut scheduled = offset;
            let mut written = offset;
            let mut trailer = [0; 32];
            let received = copy_file(
                stream,
                &mut output,
                progress,
                &mut hasher,
                offset..file.size,
                |position, hash| {
                    session.check()?;
                    written = position;
                    let size = position - scheduled;
                    if position == file.size || size < pending.next_checkpoint()? {
                        return Ok(());
                    }
                    scheduled = position;
                    // Windows runs the operations of one handle in turn, so
                    // writing would wait for a flush of the same handle.
                    let file = open_incoming_file(&path, true)?;
                    pending.submit(size, Job::checkpoint(file, position, hash))
                },
            )
            .and_then(|()| stream.read_exact(&mut trailer));
            if let Err(error) = received {
                if is_interruption(&error) && written > scheduled && session.check().is_ok() {
                    let job = Job::checkpoint(output, written, &hasher);
                    pending.submit(written - scheduled, job)?;
                }
                return Err(error.into());
            }
            let sha256 = digest(&hasher);
            if trailer != sha256 {
                return Err(Failure::new(
                    TransferStatus::InvalidPartial,
                    io::ErrorKind::InvalidData,
                    format!("SHA-256 integrity verification failed for “{}”", file.path),
                ));
            }
            pending.submit(
                file.size - scheduled,
                Job::Finished {
                    file: output,
                    size: file.size,
                    modified: file.modified,
                    sha256,
                },
            )?;
            progress.file_done();
            offset = 0;
        }
        Ok(())
    }

    /// Read the whole folder again. A damaged file is received once more when the
    /// transfer is resumed.
    pub fn verify(&mut self, beat: &mut dyn FnMut() -> io::Result<()>) -> Result<(), Failure> {
        for path in self.manifest.directories() {
            require_directory(&native(&self.contents, path))?;
        }
        let intact = self.intact_files(beat)?;
        if intact != self.files.len() {
            self.roll_back(intact, 0)?;
            return Err(Failure::invalid_partial());
        }
        Ok(())
    }

    /// Move the verified folder to its own name, which never replaces anything.
    pub fn publish(
        self,
        session: &Session,
        beat: &mut dyn FnMut() -> io::Result<()>,
        published: &mut bool,
    ) -> Result<(), Failure> {
        #[cfg(unix)]
        for path in self.manifest.directories().chain([""]) {
            beat()?;
            sync_directory(&native(&self.contents, path))?;
        }
        let (entry, metadata) = (self.entry, self.metadata);
        metadata.prefix_sha256 = metadata.sha256;
        metadata.verified = true;
        let state = metadata.folder.as_mut().expect("a folder has a state");
        state.identity = directory_identity(&self.contents).ok();
        entry.save(metadata)?;

        let deadline = Instant::now() + PUBLISH_RETRY;
        loop {
            let destination = metadata.location.join(&metadata.filename);
            let result = session.commit(true, || {
                rename_new(&self.contents, &destination)?;
                *published = true;
                sync_directory(&metadata.location)?;
                entry.record_receipt()
            });
            match result {
                Err(error) if *published => return Err(error.into()),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    // Something took the name since the user approved it.
                    metadata.filename = available_name(&metadata.location, self.manifest.root())?;
                    entry.save(metadata)?;
                }
                Err(error) if is_in_use(&error) && Instant::now() < deadline => {
                    beat()?;
                    thread::sleep(Duration::from_millis(200));
                }
                result => return Ok(result?),
            }
        }
    }
}

/// Finish a publication that was interrupted before its receipt was saved.
/// Returns false if the folder has not been published.
pub fn recover_publication(
    entry: &Entry<'_>,
    metadata: &Metadata,
    session: &Session,
) -> io::Result<bool> {
    let identity = metadata.folder.as_ref().and_then(|state| state.identity);
    if !metadata.verified
        || identity.is_none()
        || entry.part_path(metadata).join("data").try_exists()?
        || directory_identity(&metadata.location.join(&metadata.filename)).ok() != identity
    {
        return Ok(false);
    }
    session.commit(true, || {
        sync_directory(&metadata.location)?;
        entry.record_receipt()
    })?;
    Ok(true)
}

enum Job {
    /// A part of a large file.
    Checkpoint {
        file: File,
        offset: u64,
        prefix_sha256: [u8; 32],
    },
    Finished {
        file: File,
        size: u64,
        modified: i64,
        sha256: [u8; 32],
    },
}

impl Job {
    fn checkpoint(file: File, offset: u64, hasher: &Sha256) -> Self {
        Self::Checkpoint {
            file,
            offset,
            prefix_sha256: digest(hasher),
        }
    }
}

/// Files that another thread makes durable while more data arrives.
struct Pending {
    jobs: Sender<Job>,
    /// How long each job took.
    finished: Receiver<Duration>,
    sizes: VecDeque<u64>,
    bytes: u64,
    /// The most data that may wait. A slow disk gets less, because the sender does
    /// not wait for a long flush.
    limit: u64,
}

impl Pending {
    /// How much of a file must follow its last checkpoint before the next one.
    fn next_checkpoint(&mut self) -> io::Result<u64> {
        while !self.sizes.is_empty() {
            match self.finished.try_recv() {
                Ok(time) => self.job_finished(time),
                Err(mpsc::TryRecvError::Empty) => return Ok(self.limit),
                Err(mpsc::TryRecvError::Disconnected) => return Err(saving_stopped()),
            }
        }
        Ok(CHECKPOINT_INTERVAL)
    }

    fn submit(&mut self, size: u64, job: Job) -> io::Result<()> {
        while self.sizes.len() >= MAX_PENDING || self.bytes > self.limit {
            let time = timed(Stage::CheckpointWait, || self.finished.recv())
                .map_err(|_| saving_stopped())?;
            self.job_finished(time);
        }
        self.sizes.push_back(size);
        self.bytes += size;
        self.jobs.send(job).map_err(|_| saving_stopped())
    }

    fn job_finished(&mut self, time: Duration) {
        self.bytes -= self.sizes.pop_front().unwrap_or(0);
        self.limit = next_limit(self.limit, time);
    }
}

fn saving_stopped() -> io::Error {
    io::Error::other("Received files could not be saved")
}

/// Make files durable before the saved state says that they are.
fn save_files(
    entry: &Entry<'_>,
    metadata: &mut Metadata,
    hashes: &mut File,
    queue: &Receiver<Job>,
    report: &Sender<Duration>,
) -> io::Result<()> {
    let mut unsaved = false;
    let save = |metadata: &Metadata, hashes: &File| {
        hashes.sync_data()?;
        entry.save(metadata)
    };
    let mut due = Instant::now() + SAVE_INTERVAL;
    for job in queue {
        let start = Instant::now();
        timed(Stage::Checkpoint, || {
            let state = metadata.folder.as_mut().expect("a folder has a state");
            let complete = metadata.offset - state.file_offset;
            match job {
                Job::Checkpoint {
                    file,
                    offset,
                    prefix_sha256,
                } => {
                    timed(Stage::DataSync, || file.sync_data())?;
                    state.file_offset = offset;
                    metadata.offset = complete + offset;
                    metadata.prefix_sha256 = prefix_sha256;
                    due = start;
                }
                Job::Finished {
                    file,
                    size,
                    modified,
                    sha256,
                } => {
                    set_modified(&file, modified);
                    timed(Stage::DataSync, || file.sync_all())?;
                    hashes.write_all(&sha256)?;
                    state.files_done += 1;
                    state.file_offset = 0;
                    metadata.offset = complete + size;
                    metadata.prefix_sha256 = Sha256::digest([]).into();
                }
            }
            unsaved = true;
            if Instant::now() >= due {
                save(metadata, hashes)?;
                unsaved = false;
                due = Instant::now() + SAVE_INTERVAL;
            }
            Ok::<_, io::Error>(())
        })?;
        let _ = report.send(start.elapsed());
    }
    if unsaved {
        save(metadata, hashes)?;
    }
    Ok(())
}

/// Not every disk can store every time, and the time is not essential.
fn set_modified(file: &File, milliseconds: i64) {
    let distance = Duration::from_millis(milliseconds.unsigned_abs());
    let time: Option<SystemTime> = match milliseconds {
        0 => None,
        1.. => UNIX_EPOCH.checked_add(distance),
        _ => UNIX_EPOCH.checked_sub(distance),
    };
    if let Some(time) = time {
        let _ = file.set_modified(time);
    }
}

/// The verbatim paths that Windows needs for long names do not allow `/`.
pub fn native(root: &Path, path: &str) -> PathBuf {
    let mut result = root.to_owned();
    result.extend(path.split('/').filter(|name| !name.is_empty()));
    result
}

fn require_directory(path: &Path) -> Result<(), Failure> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Err(Failure::invalid_partial().discard()),
    }
}

/// Find out how the disk treats names. The directory must be a private one.
pub fn ignores_case(directory: &Path) -> io::Result<bool> {
    let probe = directory.join("case");
    fs::create_dir(&probe)?;
    let result = directory.join("CASE").try_exists();
    fs::remove_dir(&probe)?;
    result
}

/// The name itself, or the first free name with a number after it.
pub fn available_name(directory: &Path, name: &str) -> io::Result<String> {
    for number in 1..1000 {
        let candidate = if number == 1 {
            name.to_owned()
        } else {
            let suffix = format!(" ({number})");
            let end = name.floor_char_boundary(MAX_FILENAME_LENGTH - suffix.len());
            format!("{}{suffix}", &name[..end])
        };
        match directory.join(&candidate).symlink_metadata() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "Destination already exists",
    ))
}

/// Check the space for everything after the saved part. Nothing is refused if
/// the system does not know the free space.
pub fn require_space(directory: &Path, manifest: &Manifest, saved: u64) -> Result<(), Failure> {
    let directories = manifest.directories().count() as u64 * BLOCK;
    let files: u64 = manifest
        .files()
        .map(|file| file.size.next_multiple_of(BLOCK))
        .sum();
    let needed = (directories + files).saturating_sub(saved);
    let Some(available) = directory
        .ancestors()
        .find(|path| path.is_dir())
        .and_then(|path| available_space(path).ok())
    else {
        return Ok(());
    };
    if needed > available {
        let mebibytes = (needed - available).div_ceil(1024 * 1024);
        return Err(Failure::new(
            TransferStatus::DiskFull,
            io::ErrorKind::StorageFull,
            format!("Not enough disk space. {mebibytes} MiB more is needed."),
        ));
    }
    Ok(())
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // The types differ between systems.
fn available_space(directory: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(directory.as_os_str().as_bytes())?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: The path ends with a zero byte and the buffer has the right type.
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: On success, the call initialized the structure.
    let info = unsafe { info.assume_init() };
    Ok((info.f_bavail as u64).saturating_mul(info.f_frsize as u64))
}

#[cfg(windows)]
fn available_space(directory: &Path) -> io::Result<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut available = 0;
    // SAFETY: The path ends with a zero and the call accepts missing outputs.
    let success = unsafe {
        GetDiskFreeSpaceExW(
            wide(directory).as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Rename a directory without replacing anything. `fs::rename` can replace an
/// empty directory.
#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    // SAFETY: Both paths end with a zero.
    let success = unsafe {
        MoveFileExW(
            wide(from).as_ptr(),
            wide(to).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Claim the name first. The new directory is empty, or renaming fails.
#[cfg(unix)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    fs::rename(from, to).inspect_err(|_| {
        let _ = fs::remove_dir(to);
    })
}

/// Windows does not rename a directory while a file in it is open.
fn is_in_use(error: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ACCESS_DENIED | SHARING_VIOLATION)
        )
}

/// The number of a directory on its volume. Renaming keeps it.
fn directory_identity(path: &Path) -> io::Result<FileId> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_DIRECTORY,
    );
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        std::os::windows::fs::OpenOptionsExt::custom_flags(
            &mut options,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        );
    }
    Ok(file_identity(&options.open(path)?)?.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::Entry as FolderEntry;
    use crate::folder::Kind;

    #[test]
    fn a_folder_gets_the_first_free_name_and_never_replaces_another() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let name = |name| available_name(root, name).unwrap();
        assert_eq!(name("Photos"), "Photos");
        fs::create_dir(root.join("Photos")).unwrap();
        fs::write(root.join("Photos (2)"), b"").unwrap();
        assert_eq!(name("Photos"), "Photos (3)");
        assert_eq!(available_name(&root.join("missing"), "a").unwrap(), "a");
        let long = "ż".repeat(127);
        fs::create_dir(root.join(&long)).unwrap();
        let shortened = name(&long);
        assert!(shortened.ends_with("ż (2)") && shortened.len() <= MAX_FILENAME_LENGTH);

        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file"), b"data").unwrap();
        // An empty folder is the case that an ordinary rename would replace.
        for taken in ["Photos", "Photos (2)"] {
            let error = rename_new(&source, &root.join(taken)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        let identity = directory_identity(&source).unwrap();
        rename_new(&source, &root.join("Photos (3)")).unwrap();
        assert_eq!(
            directory_identity(&root.join("Photos (3)")).unwrap(),
            identity
        );
        assert_eq!(fs::read(root.join("Photos (3)/file")).unwrap(), b"data");
    }

    #[test]
    fn a_folder_that_does_not_fit_is_refused() {
        let temporary = tempfile::tempdir().unwrap();
        let manifest = |size| {
            let entry = FolderEntry {
                path: "large.bin".to_owned(),
                kind: Kind::File { size, modified: 0 },
            };
            Manifest::new("Root".to_owned(), vec![entry]).unwrap()
        };
        let location = temporary.path().join("not/created/yet");
        let available = available_space(temporary.path()).unwrap();
        assert!(require_space(&location, &manifest(1), 0).is_ok());
        let size = available + 1024 * 1024 * 1024;
        if size <= folder::MAX_TOTAL_SIZE {
            let failure = require_space(&location, &manifest(size), 0).err().unwrap();
            assert_eq!(failure.error.kind(), io::ErrorKind::StorageFull);
            assert!(failure.status == TransferStatus::DiskFull);
            // The part that is already there needs no more space.
            assert!(require_space(&location, &manifest(size), size).is_ok());
        }
    }
}
