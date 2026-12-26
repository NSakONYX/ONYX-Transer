//! Receiving files. They arrive in a private directory and are saved for other applications
//! only after the engine has verified them.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use onyx_engine::approval;
use onyx_engine::events::{Direction as EngineDirection, Event, TransferInfo};
use serde::Serialize;
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use super::{Core, Inner, State};
use crate::identity::hex;
use crate::network::{now, timestamp};
use crate::platform::Saved;
use crate::transfer::{Direction, FileStatus, Status, Transfer, TransferFile, describe_files};

/// How long the engine waits for an answer.
const ANSWER_TIME: Duration = Duration::seconds(60);

#[derive(Clone, Debug, Serialize)]
pub struct OfferedFile {
    pub name: String,
    pub bytes: u64,
}

/// A paired device wants to send files.
#[derive(Clone, Debug, Serialize)]
pub struct Request {
    pub id: u64,
    pub peer_id: String,
    pub peer_name: String,
    pub files: Vec<OfferedFile>,
    pub total_bytes: u64,
    /// A part of the file is already on this phone.
    pub resuming: bool,
    pub expires_at: String,
    /// The user has answered, but the engine has not noticed it yet.
    pub answered: bool,
    #[serde(skip)]
    session: u64,
    #[serde(skip)]
    directory: PathBuf,
}

impl Core {
    /// Accept or decline a request.
    pub fn answer(&self, request: u64, accept: bool) {
        {
            let mut state = self.0.state();
            let Some(request) = state.requests.iter_mut().find(|other| other.id == request) else {
                return;
            };
            request.answered = true;
            self.0.touch(&mut state);
        }
        approval::decide(request, accept, None);
    }

    /// Try again to save received files, for example in another folder.
    pub fn save_again(&self, id: &str) {
        let indexes: Vec<_> = {
            let mut state = self.0.state();
            let Some(transfer) = state.transfer(id) else {
                return;
            };
            if transfer.status != Status::Unsaved {
                return;
            }
            for file in &mut transfer.files {
                if file.status == FileStatus::Unsaved {
                    file.status = FileStatus::Received;
                }
            }
            transfer.message = None;
            transfer.settle();
            let indexes = transfer.received_indexes().collect();
            self.0.touch(&mut state);
            indexes
        };
        for index in indexes {
            let _ = self.0.exports.send((id.to_owned(), index));
        }
    }
}

impl Transfer {
    pub(super) fn received_indexes(&self) -> impl Iterator<Item = usize> {
        let files = self.files.iter().enumerate();
        files.filter(|(_, file)| file.status == FileStatus::Received).map(|(index, _)| index)
    }

    /// The process ended while files were arriving. The engine knows how much of a file is safe.
    pub(super) fn recover_receiving(&mut self, resumable: &HashMap<String, u64>) {
        for file in &mut self.files {
            if !matches!(file.status, FileStatus::Active | FileStatus::Partial) {
                continue;
            }
            let arrived = file.directory.as_ref().map(|directory| directory.join(&file.name));
            let known = file.resume_key.as_ref().and_then(|key| resumable.get(key));
            file.status = if let Some(offset) = known {
                file.transferred = *offset;
                FileStatus::Partial
            } else if arrived.is_some_and(|path| path.is_file()) {
                // A file gets its name only after it was verified.
                FileStatus::Received
            } else {
                FileStatus::Failed
            };
        }
        if self.status.is_running() {
            self.message = Some("The app was closed during the transfer.".to_owned());
        }
        if self.status.is_running() || self.has(FileStatus::Failed) {
            self.outcome = Some(Status::Failed);
            self.settle();
        }
    }
}

impl Inner {
    pub(super) fn offered(&self, event: &Event<'_>) {
        let Event::IncomingRequest {
            request_id,
            session_id,
            peer_id,
            filename,
            total_bytes,
            receive_directory,
            resuming,
            files,
            ..
        } = event
        else {
            return;
        };
        let directory = PathBuf::from(receive_directory);
        if !resuming && directory == self.inbox {
            // Every transfer gets a directory of its own, so names never collide. The
            // engine then asks again.
            let private = Self::new_id().map(|name| self.inbox.join(name));
            match private.and_then(|path| fs::create_dir(&path).map(|()| path)) {
                Ok(path) => approval::relocate(*request_id, path),
                Err(error) => {
                    eprintln!("Could not prepare a directory for a transfer: {error}");
                    approval::decide(*request_id, false, None);
                }
            }
            return;
        }
        let files = match files {
            Some(files) => files
                .iter()
                .map(|file| OfferedFile {
                    name: file.name.to_owned(),
                    bytes: file.bytes,
                })
                .collect(),
            None => vec![OfferedFile {
                name: (*filename).to_owned(),
                bytes: *total_bytes,
            }],
        };
        let mut state = self.state();
        let request = Request {
            id: *request_id,
            peer_id: (*peer_id).to_owned(),
            peer_name: state.peer_name(peer_id),
            files,
            total_bytes: *total_bytes,
            resuming: *resuming,
            expires_at: timestamp(OffsetDateTime::now_utc() + ANSWER_TIME),
            answered: false,
            session: *session_id,
            directory,
        };
        let title = format!("{} wants to send files", request.peer_name);
        let text = describe_files(request.files.iter().map(|file| file.name.as_str()));
        state.requests.retain(|other| other.id != request.id);
        state.requests.push(request);
        self.touch(&mut state);
        drop(state);
        self.notify_hidden(&title, &text);
    }

    pub(super) fn request_closed(&self, id: u64, decision: &str) {
        let mut state = self.state();
        let Some(position) = state.requests.iter().position(|request| request.id == id) else {
            return;
        };
        let request = state.requests.remove(position);
        if decision == "accepted" {
            self.accepted(&mut state, request);
        } else if !request.resuming {
            let _ = fs::remove_dir_all(&request.directory);
            let mut transfer = request.transfer();
            let (status, message) = match decision {
                "rejected" => (Status::Declined, None),
                "expired" => (Status::Declined, Some("The request was not answered in time.")),
                _ => (Status::Cancelled, Some("The other device withdrew the request.")),
            };
            transfer.status = status;
            transfer.message = message.map(str::to_owned);
            self.archive(&mut state, transfer);
        }
        self.touch(&mut state);
    }

    fn accepted(&self, state: &mut State, request: Request) {
        // A resumed file belongs to the transfer that was interrupted. Older devices ask
        // for every file of a session.
        let id = state.sessions.get(&request.session).cloned().or_else(|| {
            let name = &request.files.first()?.name;
            let mut transfers = state.transfers.iter();
            transfers
                .find(|transfer| transfer.received_file(&request.directory, name))
                .map(|transfer| transfer.id.clone())
        });
        let session = request.session;
        let known = id.and_then(|id| state.transfer(&id));
        let id = if let Some(transfer) = known {
            if !request.resuming {
                transfer.files.extend(request.transfer().files);
            }
            transfer.status = Status::Active;
            transfer.message = None;
            transfer.outcome = None;
            transfer.id.clone()
        } else {
            let transfer = request.transfer();
            let id = transfer.id.clone();
            state.transfers.insert(0, transfer);
            id
        };
        state.sessions.insert(session, id);
        self.save_transfers(state);
    }

    pub(super) fn session_finished(&self, session: u64, cancelled: bool, paused: bool) {
        let mut state = self.state();
        let Some(id) = state.sessions.remove(&session) else {
            return;
        };
        let Some(transfer) = state.transfer(&id) else {
            return;
        };
        if transfer.direction == Direction::Send {
            Self::sending_finished(&mut state, &id, cancelled, paused);
            return;
        }
        for file in &mut transfer.files {
            if matches!(file.status, FileStatus::Pending | FileStatus::Active) {
                file.status = FileStatus::Failed;
            }
        }
        transfer.outcome = Some(match (cancelled, paused) {
            (true, _) => Status::Cancelled,
            (_, true) => Status::Paused,
            _ => Status::Failed,
        });
        if cancelled {
            transfer.message = None;
        }
        self.settle_receiving(state, &id);
    }

    /// Decide what happens to an incoming transfer that has no session any more.
    fn settle_receiving(&self, mut state: std::sync::MutexGuard<'_, State>, id: &str) {
        if state.sessions.values().any(|other| other == id) {
            self.save_transfers(&state);
            self.touch(&mut state);
            return;
        }
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        transfer.settle();
        let (status, peer, title) =
            (transfer.status, transfer.peer_name.clone(), transfer.title());
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);
        match status {
            Status::Completed => self.notify_hidden(&format!("Received from {peer}"), &title),
            Status::Interrupted | Status::Failed | Status::Unsaved => {
                self.notify_hidden(&format!("Not received from {peer}"), &title);
            }
            _ => {}
        }
        if matches!(status, Status::Completed | Status::Cancelled | Status::Failed) {
            self.give_up(id);
        }
    }

    /// Change the file that the engine reports about.
    fn update_file(
        &self,
        info: &TransferInfo,
        change: impl FnOnce(&mut Transfer, usize),
    ) -> Option<(String, usize)> {
        let mut state = self.state();
        let id = state.sessions.get(&info.session_id)?.clone();
        let transfer = state.transfer(&id)?;
        let file = transfer.file_mut(info.resume_key.as_deref(), &info.filename)?;
        let position = std::ptr::from_ref(file);
        let index = transfer.files.iter().position(|file| std::ptr::eq(file, position))?;
        change(transfer, index);
        self.touch(&mut state);
        Some((id, index))
    }

    pub(super) fn file_started(&self, info: &TransferInfo, offset: u64) {
        let started = self.update_file(info, |transfer, index| {
            if !matches!(transfer.status, Status::Pausing | Status::Cancelling) {
                transfer.status = Status::Active;
            }
            let file = &mut transfer.files[index];
            file.status = FileStatus::Active;
            file.transferred = offset;
            file.resume_key.clone_from(&info.resume_key);
        });
        if started.is_none() {
            return;
        }
        let mut state = self.state();
        // The connection has proven which device this is.
        if let (Some(peer_id), Ok(address)) = (&info.peer_id, info.peer.parse::<SocketAddr>()) {
            let port = match info.direction {
                EngineDirection::Send => address.port(),
                EngineDirection::Receive => self.config.remote.transfer,
            };
            self.remember_address(&mut state, peer_id, SocketAddr::new(address.ip(), port));
        }
        self.save_transfers(&state);
    }

    pub(super) fn file_progress(&self, info: &TransferInfo, transferred: u64, speed: f64) {
        self.update_file(info, |transfer, index| {
            transfer.files[index].transferred = transferred;
            transfer.speed = speed;
        });
    }

    pub(super) fn file_completed(
        &self,
        info: &TransferInfo,
        sha256: Option<&str>,
        location: Option<&str>,
    ) {
        let receiving = info.direction == EngineDirection::Receive;
        if receiving {
            self.attach_receipt(info, location);
        }
        let completed = self.update_file(info, |transfer, index| {
            let file = &mut transfer.files[index];
            if file.status == FileStatus::Done {
                return;
            }
            file.transferred = file.bytes;
            file.sha256 = sha256.map(str::to_owned);
            file.resume_key = None;
            file.status = if receiving { FileStatus::Received } else { FileStatus::Done };
            // The next file is read once before it is sent, so nothing moves for a while.
            transfer.speed = 0.0;
        });
        if let Some(export) = completed {
            self.save_transfers(&self.state());
            if receiving {
                let _ = self.exports.send(export);
            }
        }
    }

    /// A sender that has missed the end of a transfer asks for it again. The engine then
    /// reports a file for which the user was not asked.
    fn attach_receipt(&self, info: &TransferInfo, location: Option<&str>) {
        let mut state = self.state();
        if state.sessions.contains_key(&info.session_id) {
            return;
        }
        let directory = Path::new(location.unwrap_or_default());
        let id = state
            .transfers
            .iter()
            .find(|transfer| transfer.received_file(directory, &info.filename))
            .map(|transfer| transfer.id.clone());
        if let Some(id) = id {
            state.sessions.insert(info.session_id, id);
        }
    }

    pub(super) fn file_ended(&self, info: &TransferInfo, message: &str, resumable: bool) {
        let changed = self.update_file(info, |transfer, index| {
            let file = &mut transfer.files[index];
            file.status = if resumable && file.status == FileStatus::Active {
                FileStatus::Partial
            } else {
                FileStatus::Failed
            };
            transfer.message = Some(message.to_owned());
        });
        if changed.is_none() {
            // Something has ended all files before the first one started.
            let mut state = self.state();
            if let Some(id) = state.sessions.get(&info.session_id).cloned()
                && let Some(transfer) = state.transfer(&id)
            {
                transfer.message = Some(message.to_owned());
                self.touch(&mut state);
            }
        }
    }

    /// Give a received file to the place that the user has chosen.
    pub(super) fn save_file(self: &Arc<Self>, id: &str, index: usize) {
        let (file, target) = {
            let mut state = self.state();
            let target = state.settings.save_target.clone();
            match state.transfer(id).and_then(|transfer| transfer.files.get(index)) {
                Some(file) if file.status == FileStatus::Received => (file.clone(), target),
                _ => return,
            }
        };
        let Some(directory) = &file.directory else {
            return;
        };
        let path = directory.join(&file.name);
        if let Some(unfinished) = &file.export {
            self.platform.discard_export(unfinished);
        }
        let saved = (|| -> io::Result<Saved> {
            let source = File::open(&path)?;
            let export = self.platform.begin_export(&target, &file.name)?;
            {
                let mut state = self.state();
                if let Some(transfer) = state.transfer(id) {
                    transfer.files[index].export = Some(export.uri.clone());
                }
                self.save_transfers(&state);
            }
            copy_verified(source, export.file, file.sha256.as_deref())
                .and_then(|()| self.platform.finish_export(&target, &export.uri, &file.name))
                .inspect_err(|_| self.platform.discard_export(&export.uri))
        })();

        let mut state = self.state();
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        let entry = &mut transfer.files[index];
        entry.export = None;
        match saved {
            Ok(saved) => {
                entry.status = FileStatus::Done;
                entry.uri = Some(saved.uri);
                entry.name = saved.name;
                entry.directory = None;
                let shared = transfer
                    .files
                    .iter()
                    .any(|other| other.directory.as_ref() == Some(directory));
                self.save_transfers(&state);
                let _ = fs::remove_file(&path);
                if !shared {
                    let _ = fs::remove_dir_all(directory);
                }
            }
            Err(error) => {
                eprintln!("A received file could not be saved: {error}");
                entry.status = FileStatus::Unsaved;
                transfer.message = Some(format!("“{}” could not be saved: {error}", file.name));
            }
        }
        self.settle_receiving(state, id);
    }
}

impl Request {
    fn transfer(&self) -> Transfer {
        let files = self.files.iter().map(|file| TransferFile {
            directory: Some(self.directory.clone()),
            ..TransferFile::new(&file.name, file.bytes)
        });
        Transfer {
            id: Inner::new_id().unwrap_or_else(|_| format!("request-{}", self.id)),
            direction: Direction::Receive,
            peer_id: self.peer_id.clone(),
            peer_name: self.peer_name.clone(),
            status: Status::Active,
            message: None,
            files: files.collect(),
            created_at: now(),
            finished_at: None,
            speed: 0.0,
            outcome: None,
        }
    }
}

/// The data must still be what the engine has verified.
fn copy_verified(mut source: File, mut target: File, sha256: Option<&str>) -> io::Result<()> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let length = source.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        hasher.update(&buffer[..length]);
        target.write_all(&buffer[..length])?;
    }
    if sha256.is_some_and(|expected| expected != hex(&hasher.finalize())) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The file was damaged on this device",
        ));
    }
    target.sync_all()
}
