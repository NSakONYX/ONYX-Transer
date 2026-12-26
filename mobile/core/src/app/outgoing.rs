//! Selecting files and sending them.
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use onyx_engine::client;
use onyx_engine::events::TransferInfo;
use onyx_engine::folder_staging::require_bytes;
use onyx_engine::resume_store::Store;
use onyx_engine::resume_transfer::Source;
use onyx_engine::session;
use onyx_engine::tls::Peer;
use onyx_engine::transfer::{describe, is_interruption};
use serde::{Deserialize, Serialize};

use super::{Core, Inner, Job, State};
use crate::network::now;
use crate::transfer::{
    Direction, FileStatus, MAX_FILES, Status, Transfer, TransferFile, portable_name, unique_name,
};

const MAX_RUNNING: usize = 4;
const REJECTED: &str = "Transfer rejected by receiver";

thread_local! {
    /// The transfer that this thread works on.
    static CURRENT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A document that the user has picked or another application has shared.
#[derive(Clone, Debug, Deserialize)]
pub struct Document {
    pub uri: String,
    pub name: String,
    /// Some applications do not know the size of what they share.
    pub bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SelectedFile {
    pub id: u64,
    pub name: String,
    pub bytes: Option<u64>,
    #[serde(skip)]
    uri: String,
}

/// Why the work on a transfer has stopped.
enum Stop {
    /// The user has paused or cancelled it.
    Requested,
    Error(io::Error),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Error(error)
    }
}

impl Core {
    /// Prepare documents for sending. Nothing is sent before the user chooses a device.
    /// Returns how many could not be added.
    pub fn add_files(&self, documents: Vec<Document>) -> usize {
        let mut state = self.0.state();
        let mut refused = 0;
        for document in documents {
            if state.selection.iter().any(|file| file.uri == document.uri) {
                continue;
            }
            if state.selection.len() >= MAX_FILES {
                refused += 1;
                continue;
            }
            let taken = |name: &str| {
                let name = name.to_lowercase();
                state.selection.iter().any(|file| file.name.to_lowercase() == name)
            };
            let file = SelectedFile {
                id: state.selection.last().map_or(0, |last| last.id + 1),
                name: unique_name(&portable_name(&document.name), &taken),
                bytes: document.bytes,
                uri: document.uri,
            };
            state.selection.push(file);
        }
        self.0.touch(&mut state);
        refused
    }

    /// Remove one file from the selection, or all of them.
    pub fn deselect(&self, id: Option<u64>) {
        let mut state = self.0.state();
        let (kept, removed) = std::mem::take(&mut state.selection)
            .into_iter()
            .partition(|file: &SelectedFile| id.is_some_and(|id| file.id != id));
        state.selection = kept;
        self.0.touch(&mut state);
        drop(state);
        let removed: Vec<SelectedFile> = removed;
        self.0.release(removed.into_iter().map(|file| file.uri).collect());
    }

    /// Offer the selected files to a paired device.
    pub fn send(&self, fingerprint: &str) -> Result<String, String> {
        let id = Inner::new_id().map_err(|error| error.to_string())?;
        {
            let mut state = self.0.state();
            if state.selection.is_empty() {
                return Err("Select a file first.".to_owned());
            }
            if !state.is_paired(fingerprint) {
                return Err("Pair this device first.".to_owned());
            }
            let files = std::mem::take(&mut state.selection)
                .into_iter()
                .map(|selected| TransferFile {
                    source: Some(selected.uri),
                    ..TransferFile::new(&selected.name, selected.bytes.unwrap_or_default())
                })
                .collect();
            let transfer = Transfer {
                id: id.clone(),
                direction: Direction::Send,
                peer_id: fingerprint.to_owned(),
                peer_name: state.peer_name(fingerprint),
                status: Status::Preparing,
                message: None,
                files,
                created_at: now(),
                finished_at: None,
                speed: 0.0,
                outcome: None,
            };
            state.transfers.insert(0, transfer);
        }
        self.0.start_sending(&id);
        Ok(id)
    }

    /// Continue a transfer that was paused, interrupted or has failed.
    pub fn resume(&self, id: &str) -> Result<(), String> {
        {
            let mut state = self.0.state();
            let paired: Vec<_> =
                state.devices.iter().map(|device| device.identity.fingerprint.clone()).collect();
            let transfer = state.transfer(id).ok_or("This transfer does not exist any more.")?;
            if transfer.status.is_running() || transfer.direction != Direction::Send {
                return Err("This transfer cannot be continued now.".to_owned());
            }
            if !paired.contains(&transfer.peer_id) {
                return Err("This device is not paired any more.".to_owned());
            }
        }
        self.0.start_sending(id);
        Ok(())
    }

    /// Stop sending in order to continue later.
    pub fn pause(&self, id: &str) {
        let session = {
            let mut state = self.0.state();
            let Some(job) = state.jobs.get_mut(id) else {
                return;
            };
            job.pause = true;
            let session = job.session;
            if let Some(transfer) = state.transfer(id)
                && transfer.status != Status::Cancelling
            {
                transfer.status = Status::Pausing;
            }
            self.0.touch(&mut state);
            session
        };
        if let Some(session) = session {
            session::pause(session);
        }
    }

    /// End a transfer for good. Both devices delete what is incomplete.
    pub fn cancel(&self, id: &str) {
        let mut state = self.0.state();
        let sessions: Vec<_> = state
            .sessions
            .iter()
            .filter(|(_, transfer)| *transfer == id)
            .map(|(session, _)| *session)
            .collect();
        if let Some(job) = state.jobs.get_mut(id) {
            job.cancel = true;
        }
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        if transfer.status == Status::Saving {
            // Everything has arrived. Only the last step on this device is missing.
            return;
        }
        if !transfer.status.is_running() {
            drop(state);
            self.0.give_up(id);
            return;
        }
        transfer.status = Status::Cancelling;
        self.0.touch(&mut state);
        drop(state);
        for session in sessions {
            session::cancel(session);
        }
    }
}

impl Transfer {
    /// The process ended while files were being sent.
    pub(super) fn recover_sending(&mut self, resumable: &HashMap<String, u64>) {
        for file in &mut self.files {
            if !matches!(file.status, FileStatus::Active | FileStatus::Partial) {
                continue;
            }
            match file.resume_key.as_ref().and_then(|key| resumable.get(key)) {
                Some(offset) => {
                    file.status = FileStatus::Partial;
                    // The receiver decides where to continue. This is only what is known here.
                    file.transferred = file.transferred.max(*offset);
                }
                None => file.start_over(),
            }
        }
        if self.status.is_running() {
            self.speed = 0.0;
            self.status = Status::Interrupted;
            self.message = Some("The app was closed during the transfer.".to_owned());
        }
    }
}

impl TransferFile {
    fn start_over(&mut self) {
        self.status = FileStatus::Pending;
        self.transferred = 0;
        self.resume_key = None;
    }
}

impl Inner {
    fn start_sending(self: &Arc<Self>, id: &str) {
        let mut state = self.state();
        if state.jobs.contains_key(id) {
            return;
        }
        let full = state.jobs.len() >= MAX_RUNNING;
        if let Some(transfer) = state.transfer(id) {
            transfer.message = None;
            transfer.outcome = None;
            transfer.status = Status::Preparing;
            if full {
                transfer.status = Status::Failed;
                transfer.message =
                    Some("Wait until another transfer has finished, then try again.".to_owned());
            }
        }
        if !full {
            state.jobs.insert(id.to_owned(), Job::default());
        }
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);
        if full {
            return;
        }
        let inner = Arc::clone(self);
        let transfer = id.to_owned();
        let started = thread::Builder::new().name("onyx-send".to_owned()).spawn(move || {
            CURRENT.set(Some(transfer.clone()));
            let result = inner.send_files(&transfer);
            inner.finish_sending(&transfer, result);
        });
        if let Err(error) = started {
            self.finish_sending(id, Err(error.into()));
        }
    }

    fn check(&self, id: &str) -> Result<(), Stop> {
        match self.state().jobs.get(id) {
            Some(job) if !job.cancel && !job.pause && job.ended.is_none() => Ok(()),
            _ => Err(Stop::Requested),
        }
    }

    fn set_status(&self, id: &str, status: Status) {
        let mut state = self.state();
        if let Some(transfer) = state.transfer(id)
            && !matches!(transfer.status, Status::Pausing | Status::Cancelling)
        {
            transfer.status = status;
            self.touch(&mut state);
        }
    }

    fn send_files(&self, id: &str) -> Result<(), Stop> {
        self.prepare(id)?;
        self.set_status(id, Status::Connecting);
        let (fingerprint, address) = {
            let mut state = self.state();
            let peer_id = state.transfer(id).map(|transfer| transfer.peer_id.clone());
            let peer_id = peer_id.ok_or(Stop::Requested)?;
            let seen = state.observations.get(&peer_id).map(|seen| seen.address);
            let address = seen.or_else(|| state.addresses.get(&peer_id).copied());
            (peer_id, address)
        };
        let peer = self.trust.peer(&fingerprint)?;
        let address = address.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "The device has not been found in this network. Open ONYX Transfer there, or connect by its IP address.",
            )
        })?;
        let address = address.to_string();

        for key in self.partial_keys(id) {
            self.check(id)?;
            let result = client::resume(&address, &peer, &key);
            // Without its saved state, the file can only be sent from the beginning.
            if !is_saved(&key) && self.restart_file(id, &key) && result.is_err() {
                self.check(id)?;
                continue;
            }
            result?;
            self.check(id)?;
        }
        self.send_new(id, &address, &peer)
    }

    fn send_new(&self, id: &str, address: &str, peer: &Peer) -> Result<(), Stop> {
        let sources = {
            let mut state = self.state();
            let transfer = state.transfer(id).ok_or(Stop::Requested)?;
            let pending = transfer.files.iter().enumerate().filter(|(_, file)| {
                !matches!(file.status, FileStatus::Done | FileStatus::Partial)
            });
            pending
                .map(|(index, file)| {
                    Source::new(&file.name, self.source_location(id, index), file.bytes)
                })
                .collect::<io::Result<Vec<_>>>()?
        };
        if sources.is_empty() {
            return Ok(());
        }
        self.check(id)?;
        client::send_files(address, peer, sources)?;
        self.check(id)
    }

    fn partial_keys(&self, id: &str) -> Vec<String> {
        let mut state = self.state();
        let files = state.transfer(id).map(|transfer| transfer.files.iter());
        files
            .into_iter()
            .flatten()
            .filter(|file| file.status == FileStatus::Partial)
            .filter_map(|file| file.resume_key.clone())
            .collect()
    }

    /// Returns whether the file has not been completed.
    fn restart_file(&self, id: &str, key: &str) -> bool {
        let mut state = self.state();
        let files = state.transfer(id).map(|transfer| transfer.files.iter_mut());
        let file = files
            .into_iter()
            .flatten()
            .find(|file| file.resume_key.as_deref() == Some(key));
        match file {
            Some(file) if file.status != FileStatus::Done => {
                file.start_over();
                true
            }
            _ => false,
        }
    }

    /// Find out the real size of every document, and copy those that can be read only once.
    fn prepare(&self, id: &str) -> Result<(), Stop> {
        let count = self.state().transfer(id).map_or(0, |transfer| transfer.files.len());
        for index in 0..count {
            self.check(id)?;
            let file = self.state().transfer(id).map(|transfer| transfer.files[index].clone());
            let file = file.ok_or(Stop::Requested)?;
            let copied = file.copy.as_deref().is_some_and(Path::is_file);
            if file.status == FileStatus::Done || copied {
                continue;
            }
            let uri = file.source.as_deref().unwrap_or_default();
            let mut document = self.platform.open_document(uri).map_err(|error| {
                io::Error::new(error.kind(), format!("“{}” cannot be read: {error}", file.name))
            })?;
            // The engine reads every file twice, first for its checksum.
            let (bytes, copy) = match document.metadata() {
                Ok(properties) if properties.is_file() && document.rewind().is_ok() => {
                    (properties.len(), None)
                }
                _ => {
                    let path = self.outbox.join(id).join(index.to_string());
                    let bytes = self.copy_document(id, &mut document, &path, file.bytes)?;
                    (bytes, Some(path))
                }
            };
            if file.status == FileStatus::Partial && bytes != file.bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("“{}” has changed since the transfer started.", file.name),
                )
                .into());
            }
            let mut state = self.state();
            if let Some(transfer) = state.transfer(id) {
                transfer.files[index].bytes = bytes;
                transfer.files[index].copy = copy;
            }
            self.touch(&mut state);
        }
        self.save_transfers(&self.state());
        Ok(())
    }

    fn copy_document(
        &self,
        id: &str,
        document: &mut File,
        path: &Path,
        expected: u64,
    ) -> Result<u64, Stop> {
        let directory = path.parent().unwrap_or(&self.outbox);
        fs::create_dir_all(directory)?;
        require_bytes(directory, expected).map_err(|failure| failure.error)?;
        let copied = (|| {
            let mut file = File::create(path)?;
            let mut buffer = vec![0; 256 * 1024];
            let mut bytes = 0;
            loop {
                self.check(id)?;
                match document.read(&mut buffer)? {
                    0 => break,
                    length => {
                        file.write_all(&buffer[..length])?;
                        bytes += length as u64;
                    }
                }
            }
            file.sync_all()?;
            Ok(bytes)
        })();
        if copied.is_err() {
            let _ = fs::remove_file(path);
        }
        copied
    }

    /// The engine knows a source only by this path, which does not exist.
    fn source_location(&self, id: &str, index: usize) -> PathBuf {
        self.config.data.join("sources").join(id).join(index.to_string())
    }

    pub(super) fn open_source(&self, location: &Path) -> io::Result<File> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let part = |path: &Path| path.file_name().and_then(|name| name.to_str()).map(str::to_owned);
        let index: usize = part(location).and_then(|name| name.parse().ok()).ok_or_else(missing)?;
        let id = location.parent().and_then(part).ok_or_else(missing)?;
        let (source, copy) = {
            let mut state = self.state();
            let file = state.transfer(&id).and_then(|transfer| transfer.files.get(index));
            file.map(|file| (file.source.clone(), file.copy.clone())).ok_or_else(missing)?
        };
        match copy {
            Some(path) => File::open(path),
            None => self.platform.open_document(&source.ok_or_else(missing)?),
        }
    }

    fn finish_sending(self: &Arc<Self>, id: &str, result: Result<(), Stop>) {
        let mut state = self.state();
        let job = state.jobs.remove(id).unwrap_or_default();
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        for file in &mut transfer.files {
            match file.status {
                FileStatus::Active if file.resume_key.as_deref().is_some_and(is_saved) => {
                    file.status = FileStatus::Partial;
                }
                FileStatus::Active | FileStatus::Failed => file.start_over(),
                _ => {}
            }
        }
        transfer.speed = 0.0;
        let partial = transfer.has(FileStatus::Partial);
        let (status, message) = if transfer.is_complete() {
            (Status::Completed, None)
        } else if job.cancel || job.ended == Some(Status::Cancelled) {
            (Status::Cancelled, None)
        } else {
            match result {
                Ok(()) | Err(Stop::Requested) => (Status::Paused, None),
                Err(Stop::Error(error)) if error.to_string() == REJECTED && !partial => (
                    Status::Declined,
                    Some("The other device declined the transfer or could not save the files.".to_owned()),
                ),
                Err(Stop::Error(error)) => {
                    let status = if is_interruption(&error) || partial {
                        Status::Interrupted
                    } else {
                        Status::Failed
                    };
                    (status, Some(describe(&error)))
                }
            }
        };
        transfer.status = status;
        transfer.message = message;
        let (peer, title) = (transfer.peer_name.clone(), transfer.title());
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);

        match status {
            Status::Completed => {
                self.notify_hidden(&format!("Sent to {peer}"), &title);
            }
            Status::Interrupted | Status::Failed | Status::Declined => {
                self.notify_hidden(&format!("Not sent to {peer}"), &title);
            }
            _ => {}
        }
        if matches!(status, Status::Completed | Status::Cancelled | Status::Declined) {
            self.give_up(id);
        }
    }

    /// Delete everything that is only needed to continue a transfer, and move it to the
    /// history.
    pub(super) fn give_up(&self, id: &str) {
        let mut state = self.state();
        let Some(position) = state.transfers.iter().position(|transfer| transfer.id == id) else {
            return;
        };
        if state.transfers[position].status.is_running() {
            return;
        }
        let mut transfer = state.transfers.remove(position);
        if matches!(transfer.status, Status::Paused | Status::Interrupted | Status::Unsaved) {
            transfer.status = Status::Cancelled;
        }
        let files = transfer.files.clone();
        self.archive(&mut state, transfer);
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);

        for file in &files {
            if let Some(key) = &file.resume_key
                && let Err(error) = discard(key)
            {
                eprintln!("Could not discard a partial transfer: {error}");
            }
            if let Some(directory) = &file.directory {
                let _ = fs::remove_dir_all(directory);
            }
        }
        let _ = fs::remove_dir_all(self.outbox.join(id));
        self.release(files.into_iter().filter_map(|file| file.source).collect());
    }

    /// Give up the access to documents that nothing uses any more.
    fn release(&self, uris: Vec<String>) {
        for uri in uris {
            let used = {
                let state = self.state();
                let sources = state.transfers.iter().flat_map(|transfer| &transfer.files);
                state.selection.iter().any(|file| file.uri == uri)
                    || sources.filter_map(|file| file.source.as_ref()).any(|other| *other == uri)
            };
            if !used {
                self.platform.release_document(&uri);
            }
        }
    }

    pub(super) fn sending_started(&self, session: u64) {
        let Some(id) = CURRENT.with_borrow(Clone::clone) else {
            return;
        };
        let (pause, cancel) = {
            let mut state = self.state();
            let Some(job) = state.jobs.get_mut(&id) else {
                return;
            };
            job.session = Some(session);
            job.batch = false;
            let wanted = (job.pause, job.cancel);
            state.sessions.insert(session, id);
            wanted
        };
        if cancel {
            session::cancel(session);
        } else if pause {
            session::pause(session);
        }
    }

    pub(super) fn sending_finished(state: &mut State, id: &str, cancelled: bool, paused: bool) {
        if let Some(job) = state.jobs.get_mut(id) {
            job.session = None;
            if cancelled {
                job.ended = Some(Status::Cancelled);
            } else if paused {
                job.ended = Some(Status::Paused);
            }
        }
    }

    pub(super) fn batch_awaiting(&self, session: u64, awaiting: bool) {
        let id = {
            let mut state = self.state();
            let Some(id) = state.sessions.get(&session).cloned() else {
                return;
            };
            if let Some(job) = state.jobs.get_mut(&id) {
                job.batch = true;
            }
            id
        };
        self.set_status(&id, if awaiting { Status::Waiting } else { Status::Active });
    }

    pub(super) fn file_awaiting(&self, info: &TransferInfo) {
        let id = {
            let state = self.state();
            let id = state.sessions.get(&info.session_id).cloned();
            // Files that were accepted together do not need another answer.
            id.filter(|id| state.jobs.get(id).is_some_and(|job| !job.batch))
        };
        if let Some(id) = id {
            self.set_status(&id, Status::Waiting);
        }
    }
}

fn is_saved(key: &str) -> bool {
    Store::open()
        .and_then(|store| store.wait_for_entry(key)?.load().map(|metadata| !metadata.discarded))
        .unwrap_or(false)
}

fn discard(key: &str) -> io::Result<()> {
    let store = Store::open()?;
    let entry = store.wait_for_entry(key)?;
    match entry.load() {
        Ok(metadata) => entry.discard(&metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
