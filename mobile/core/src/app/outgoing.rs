//! Selecting files and sending them.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use onyx_engine::client;
use onyx_engine::events::{OfferedFile, TransferInfo};
use onyx_engine::folder_staging::require_bytes;
use onyx_engine::resume_store::Store;
use onyx_engine::resume_transfer::Source;
use onyx_engine::session;
use onyx_engine::tls::Peer;
use onyx_engine::transfer::{describe, is_interruption};
use serde::{Deserialize, Serialize};

use super::folders::{SelectedFolder, is_seekable, source_location};
use super::queue::Obstacle;
use super::{Core, Inner, Job, State};
use crate::transfer::{
    Direction, FileStatus, Folder, MAX_FILES, Selected, Status, Transfer, TransferFile, portable_name,
    unique_name,
};

/// The same limit as on a computer.
const MAX_RECIPIENTS: usize = 32;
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

/// A file or a folder that is ready to be sent.
#[derive(Clone, Debug, Serialize)]
pub struct SelectedFile {
    pub id: u64,
    pub name: String,
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<SelectedFolder>,
    /// Changes when a folder has to be read once more.
    #[serde(skip)]
    pub(super) scan: u64,
    #[serde(skip)]
    pub(super) uri: String,
}

/// What could be prepared for sending something again.
#[derive(Debug, Serialize)]
pub struct Resent {
    pub added: usize,
    /// The user has to select these again.
    pub missing: Vec<String>,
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
            let name =
                unique_name(&portable_name(&document.name), &|name| state.is_selected(name));
            let file = SelectedFile {
                id: state.next_selection(),
                name,
                bytes: document.bytes,
                folder: None,
                scan: 0,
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
        if state.selection.is_empty() {
            // Every new selection starts without rules.
            state.exclusions = Default::default();
        }
        self.0.touch(&mut state);
        drop(state);
        let removed: Vec<SelectedFile> = removed;
        for file in &removed {
            self.0.forget_selected(file.id);
        }
        self.0.release(removed.into_iter().map(|file| file.uri).collect());
    }

    /// Offer the selection to paired devices. For each of them, the files are one transfer, and
    /// every folder is another one. An update sends only what an earlier copy of a folder lacks.
    /// Returns the identifiers of the transfers.
    pub fn send(&self, recipients: &[String], update: bool) -> Result<Vec<String>, String> {
        let mut known = HashSet::new();
        let recipients: Vec<_> =
            recipients.iter().filter(|recipient| known.insert(*recipient)).cloned().collect();
        let mut ids = Vec::new();
        let mut selected_ids = Vec::new();
        {
            let mut state = self.0.state();
            if state.selection.is_empty() {
                return Err("Select a file first.".to_owned());
            }
            if recipients.is_empty() {
                return Err("Choose a device first.".to_owned());
            }
            if recipients.len() > MAX_RECIPIENTS {
                return Err(format!("Choose at most {MAX_RECIPIENTS} devices."));
            }
            if recipients.iter().any(|recipient| !state.is_paired(recipient)) {
                return Err("Pair this device first.".to_owned());
            }
            for folder in state.selection.iter().filter_map(|item| item.folder.as_ref()) {
                if folder.reading {
                    return Err("Wait until the folder has been read.".to_owned());
                }
                if folder.error.is_some() {
                    return Err("Remove the folder that cannot be read first.".to_owned());
                }
            }
            let exclusions = std::mem::take(&mut state.exclusions);
            let rules = (!exclusions.is_empty()).then_some(exclusions);
            let mut files = Vec::new();
            let mut folders = Vec::new();
            for selected in std::mem::take(&mut state.selection) {
                selected_ids.push(selected.id);
                let mut file =
                    TransferFile::new(&selected.name, selected.bytes.unwrap_or_default());
                file.source = Some(selected.uri);
                match selected.folder {
                    None => files.push(file),
                    Some(folder) => {
                        let excluded = folder.excluded.unwrap_or_default();
                        file.folder = Some(Folder {
                            rules: rules.clone(),
                            excluded_files: excluded.files,
                            excluded_bytes: excluded.bytes,
                            files: folder.files,
                            skipped: folder.skipped,
                            update,
                            ..Folder::default()
                        });
                        folders.push((Some(selected.id), vec![file]));
                    }
                }
            }
            let files = (!files.is_empty()).then_some((None, files));
            let parts: Vec<_> = files.into_iter().chain(folders).collect();
            for recipient in &recipients {
                let name = state.peer_name(recipient);
                for (selected, files) in &parts {
                    let id = Inner::new_id().map_err(|error| error.to_string())?;
                    if let Some(selected) = selected {
                        self.0.share_listing(*selected, &id);
                    }
                    let mut transfer =
                        Transfer::new(id.clone(), Direction::Send, recipient, &name, files.clone());
                    transfer.enter_queue();
                    state.transfers.insert(0, transfer);
                    ids.push(id);
                }
            }
            if recipients.len() > 1 {
                self.0.remember_operation(&mut state, &recipients, &ids);
            }
            self.0.save_transfers(&state);
            self.0.touch(&mut state);
        }
        for id in selected_ids {
            self.0.forget_selected(id);
        }
        self.0.run_queue();
        Ok(ids)
    }

    /// Select what an earlier transfer has sent or received once more. Android may have ended
    /// the access to it in the meantime.
    pub fn resend(&self, id: &str) -> Result<Resent, String> {
        let transfer = self.0.state().history.iter().find(|transfer| transfer.id == id).cloned();
        let transfer = transfer.ok_or("This transfer is not in the history any more.")?;
        let mut resent = Resent {
            added: 0,
            missing: Vec::new(),
        };
        let mut documents = Vec::new();
        // The same folder is sent with the same rules, unless something else is selected already.
        let rules = transfer.files.iter().find_map(|file| file.folder.as_ref()?.rules.clone());
        if let Some(rules) = rules
            && self.0.state().selection.is_empty()
        {
            self.set_exclusions(rules)?;
        }
        for file in transfer.files {
            let sent = transfer.direction == Direction::Send;
            let source = if sent { file.source } else { file.uri };
            let available = match (source, &file.folder) {
                (Some(tree), Some(_)) if sent => {
                    let readable = self.0.platform.list_folder(&tree, None).is_ok();
                    if readable && self.add_folder(&tree, &file.name).is_ok() {
                        resent.added += 1;
                        continue;
                    }
                    None
                }
                (Some(uri), None) => {
                    self.0.platform.open_document(&uri).ok().map(|document| Document {
                        bytes: document.metadata().ok().filter(fs::Metadata::is_file).map(|m| m.len()),
                        name: file.name.clone(),
                        uri,
                    })
                }
                _ => None,
            };
            match available {
                Some(document) => documents.push(document),
                None => resent.missing.push(file.name),
            }
        }
        let files = documents.len();
        resent.added += files - self.add_files(documents);
        Ok(resent)
    }

    /// Continue a transfer that was paused, interrupted or has failed, or do not let a queued
    /// one wait for its next attempt.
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
            if state.jobs.contains_key(id) {
                return Ok(());
            }
            state.retries.remove(id);
            self.0.platform.withdraw(&format!("transfer:{id}"));
            if let Some(transfer) = state.transfer(id) {
                transfer.enter_queue();
                transfer.wait = None;
                transfer.message = None;
                transfer.outcome = None;
                transfer.attempts = 0;
            }
            self.0.save_transfers(&state);
            self.0.touch(&mut state);
        }
        self.0.run_queue();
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
            self.0.platform.withdraw(&format!("transfer:{id}"));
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
    pub(super) fn start_over(&mut self) {
        self.status = FileStatus::Pending;
        self.transferred = 0;
        self.resume_key = None;
        if let Some(folder) = &mut self.folder {
            folder.files_done = 0;
            (folder.unchanged, folder.reused_bytes) = (None, None);
        }
    }
}

impl Inner {
    /// Work on a transfer that has left the queue.
    pub(super) fn start_sending(self: &Arc<Self>, id: &str) {
        let mut state = self.state();
        if state.jobs.contains_key(id) {
            return;
        }
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        if transfer.status != Status::Queued {
            return;
        }
        transfer.message = None;
        transfer.outcome = None;
        transfer.wait = None;
        transfer.leave_queue();
        transfer.status = Status::Preparing;
        let job = Job {
            automatic: transfer.attempts > 0,
            ..Job::default()
        };
        state.jobs.insert(id.to_owned(), job);
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);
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
            self.obstructed(Obstacle::Unreachable);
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
                if self.state().jobs.get(id).is_some_and(|job| job.automatic) {
                    // Whoever has cancelled it there must not be asked again and again.
                    let error = "The other device does not continue this transfer.";
                    return Err(io::Error::other(error).into());
                }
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
            if let Some(TransferFile { status, folder: Some(folder), .. }) =
                transfer.files.first()
            {
                let (done, update) = (*status == FileStatus::Done, folder.update);
                let rules = folder.rules.clone().unwrap_or_default();
                drop(state);
                if done {
                    return Ok(());
                }
                self.check(id)?;
                let location = self.source_location(id, 0);
                let location = location.to_str().ok_or(io::ErrorKind::InvalidInput);
                let location = location.map_err(io::Error::from)?;
                client::send_folder(address, peer, location, update, rules)?;
                return self.check(id);
            }
            let pending = transfer.files.iter().enumerate().filter(|(_, file)| {
                !matches!(
                    file.status,
                    FileStatus::Done | FileStatus::Partial | FileStatus::Skipped
                )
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
            let settled = matches!(file.status, FileStatus::Done | FileStatus::Skipped);
            if settled || copied || file.folder.is_some() {
                continue;
            }
            let uri = file.source.as_deref().unwrap_or_default();
            let mut document = self.platform.open_document(uri).map_err(|error| {
                io::Error::new(error.kind(), format!("“{}” cannot be read: {error}", file.name))
            })?;
            // The engine reads every file twice, first for its checksum.
            let (bytes, copy) = if is_seekable(&mut document) {
                (document.metadata()?.len(), None)
            } else {
                let path = self.outbox.join(id).join(index.to_string());
                let bytes = self.copy_document(id, &mut document, &path, file.bytes)?;
                (bytes, Some(path))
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
        source_location(&self.config.data, id, index)
    }

    /// Find the transfer and the file for such a path.
    pub(super) fn source(&self, location: &Path) -> io::Result<(String, TransferFile)> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let part = |path: &Path| path.file_name().and_then(|name| name.to_str()).map(str::to_owned);
        let index: usize = part(location).and_then(|name| name.parse().ok()).ok_or_else(missing)?;
        let id = location.parent().and_then(part).ok_or_else(missing)?;
        let mut state = self.state();
        let file = state.transfer(&id).and_then(|transfer| transfer.files.get(index)).cloned();
        file.map(|file| (id, file)).ok_or_else(missing)
    }

    pub(super) fn open_source(&self, location: &Path) -> io::Result<File> {
        let (_, file) = self.source(location)?;
        match (file.copy, file.source) {
            (Some(path), _) => File::open(path),
            (None, Some(uri)) => self.platform.open_document(&uri),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// The transfer of this thread has met something that waiting can solve.
    fn obstructed(&self, obstacle: Obstacle) {
        if let Some(id) = CURRENT.with_borrow(Clone::clone)
            && let Some(job) = self.state().jobs.get_mut(&id)
        {
            job.obstacle = Some(obstacle);
        }
    }

    /// The engine could not even offer anything.
    pub(super) fn not_offered(&self, context: &str) {
        match context {
            "connect" => self.obstructed(Obstacle::Unreachable),
            "busy" => self.obstructed(Obstacle::Busy),
            _ => {}
        }
    }

    fn finish_sending(self: &Arc<Self>, id: &str, result: Result<(), Stop>) {
        self.forget_listing(id);
        let mut state = self.state();
        let job = state.jobs.remove(id).unwrap_or_default();
        state.meters.remove(id);
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        let mut abandoned = Vec::new();
        for file in &mut transfer.files {
            match file.status {
                FileStatus::Active if file.resume_key.as_deref().is_some_and(is_saved) => {
                    file.status = FileStatus::Partial;
                }
                FileStatus::Active | FileStatus::Failed => {
                    abandoned.extend(file.resume_key.clone());
                    file.start_over();
                }
                _ => {}
            }
        }
        transfer.speed = 0.0;
        transfer.phase = None;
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
                    let interrupted = is_interruption(&error);
                    let lost = interrupted.then_some(Obstacle::Interrupted);
                    let status = match job.obstacle.or(lost) {
                        Some(obstacle) if state.retry(id, obstacle, job.moved) => Status::Queued,
                        _ if interrupted || partial => Status::Interrupted,
                        _ => Status::Failed,
                    };
                    (status, Some(describe(&error)))
                }
            }
        };
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        transfer.status = status;
        transfer.message = message;
        let notice = transfer.notice_of_end();
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);

        for key in abandoned {
            if let Err(error) = discard(&key) {
                eprintln!("Could not discard a partial transfer: {error}");
            }
        }
        if let Some(notice) = notice {
            self.notify_hidden(&notice);
        }
        if matches!(status, Status::Completed | Status::Cancelled | Status::Declined) {
            self.give_up(id);
        }
        self.run_queue();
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
        transfer.status = match transfer.status {
            Status::Queued | Status::Paused | Status::Unsaved => Status::Cancelled,
            Status::Interrupted => Status::Failed,
            status => status,
        };
        state.retries.remove(id);
        state.meters.remove(id);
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
        self.forget_listing(id);
        let _ = fs::remove_dir_all(self.outbox.join(id));
        self.release(files.into_iter().filter_map(|file| file.source).collect());
        self.release_unused();
    }

    /// Give up the access to documents that nothing uses any more.
    pub(super) fn release(&self, uris: Vec<String>) {
        for uri in uris {
            let used = {
                let state = self.state();
                let transfers = state.transfers.iter().chain(&state.history);
                let mut sources = transfers.flat_map(|transfer| &transfer.files);
                state.selection.iter().any(|file| file.uri == uri)
                    || state.is_in_preset(&uri)
                    || state.is_offered(&uri)
                    || sources.any(|file| {
                        file.source.as_ref() == Some(&uri)
                            || file.folder.as_ref().is_some_and(|it| it.base.as_ref() == Some(&uri))
                    })
                    || state.saves_to(&uri)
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

    /// The other user wants only a part of the files.
    pub(super) fn files_selected(&self, session: u64, skipped: &[OfferedFile<'_>]) {
        let mut state = self.state();
        let Some(id) = state.sessions.get(&session).cloned() else {
            return;
        };
        // The receiving device knows this from the answer of its user.
        let sending = |transfer: &&mut Transfer| transfer.direction == Direction::Send;
        let Some(transfer) = state.transfer(&id).filter(sending) else {
            return;
        };
        for file in &mut transfer.files {
            if file.status == FileStatus::Pending
                && skipped.iter().any(|skipped| skipped.name == file.name)
            {
                file.status = FileStatus::Skipped;
            }
        }
        transfer.selected = Some(Selected {
            offered_files: transfer.files.len() as u32,
            offered_bytes: transfer.files.iter().map(|file| file.bytes).sum(),
            accepted_files: transfer.wanted().count() as u32,
            accepted_bytes: transfer.total_bytes(),
        });
        self.save_transfers(&state);
        self.touch(&mut state);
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
        Ok(metadata) => entry.remove(&metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
