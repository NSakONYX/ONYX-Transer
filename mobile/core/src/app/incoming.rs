//! Receiving files. They arrive in a private directory and are saved for other applications
//! only after the engine has verified them.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use onyx_engine::approval::{self, Decision};
use onyx_engine::diagnostics::StepTimes;
use onyx_engine::events::{Direction as EngineDirection, Event, FolderComparison, TransferInfo};
use onyx_engine::folder_staging::available_bytes;
use serde::Serialize;
use time::{Duration, OffsetDateTime};

use super::folders::copy_verified;
use super::versions::Version;
use super::{Core, Inner, Meter, State};
use crate::network::timestamp;
use crate::organize::Organize;
use crate::platform::{Action, Notice, NoticeKind, Place, SaveTarget, Saved};
use crate::profile::Circumstances;
use crate::transfer::{
    Direction, FileStatus, Folder, Phase, PhaseName, Selected, Status, Transfer, TransferFile,
    describe_files,
};

/// How long the engine waits for an answer.
const ANSWER_TIME: Duration = Duration::seconds(60);

#[derive(Clone, Debug, Serialize)]
pub struct OfferedFile {
    pub name: String,
    pub bytes: u64,
    /// Where it is saved below the target, or nothing.
    pub subfolder: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct OfferedFolder {
    pub files: u32,
    /// The device offers a newer version of a folder. Identical files can come from an earlier
    /// one on this phone.
    pub update: bool,
}

/// A paired device wants to send files or a folder.
#[derive(Clone, Debug, Serialize)]
pub struct Request {
    pub id: u64,
    pub peer_id: String,
    pub peer_name: String,
    /// Only the folder itself if it is one.
    pub files: Vec<OfferedFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<OfferedFolder>,
    /// Folders on this phone that an update can be based on. The best one comes first.
    pub versions: Vec<Version>,
    pub total_bytes: u64,
    /// The user can accept some of the files.
    pub selectable: bool,
    /// A part of the file is already on this phone.
    pub resuming: bool,
    pub expires_at: String,
    /// The user has answered, but the engine has not noticed it yet.
    pub answered: bool,
    pub target: SaveTarget,
    /// Why nothing can be saved there now. What arrives then waits inside the application.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_error: Option<String>,
    /// Names that exist already. The new files get other ones.
    pub taken: Vec<String>,
    /// How many bytes are missing for the files and their copy for other applications.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_space: Option<u64>,
    /// Why the request was not accepted without asking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// The numbers of the files that the user has chosen, if not all of them.
    #[serde(skip)]
    chosen: Option<Vec<u32>>,
    /// The folder that the user has picked as the earlier version, until the transfer ends.
    #[serde(skip)]
    picked: Option<String>,
    #[serde(skip)]
    accepted: bool,
    #[serde(skip)]
    automatic: bool,
    #[serde(skip)]
    session: u64,
    #[serde(skip)]
    directory: PathBuf,
}

impl Core {
    /// Accept or decline a request. The numbers of the wanted files can be given if these are
    /// not all of them, and the position of the version that an update is based on.
    pub fn answer(
        &self,
        request: u64,
        accept: bool,
        files: Option<Vec<u32>>,
        base: Option<usize>,
    ) -> Result<(), String> {
        let (files, base) = {
            let free = available_bytes(&self.0.inbox);
            let mut state = self.0.state();
            let reserved: u64 = state.reserved_bytes(true);
            let Some(request) = state.requests.iter_mut().find(|other| other.id == request) else {
                return Ok(());
            };
            let files = if accept { request.choose(files)? } else { None };
            let base = match base {
                Some(index) if accept => Some(request.version(index)?.clone()),
                _ => None,
            };
            // All accepted transfers together have to fit on the phone.
            let needed = reserved.saturating_add(request.bytes_of(files.as_deref()));
            if accept && !request.resuming && free.is_some_and(|free| free < needed) {
                return Err("There is not enough free space for this transfer.".to_owned());
            }
            request.answered = true;
            request.accepted = accept;
            request.chosen.clone_from(&files);
            request.picked =
                base.as_ref().filter(|base| base.is_picked()).map(|base| base.uri.clone());
            self.0.touch(&mut state);
            (files, base.map(|base| PathBuf::from(base.uri)))
        };
        approval::decide(request, Decision { accept, base, files, ..Decision::default() });
        Ok(())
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
            let peer = transfer.peer_id.clone();
            // The user may have chosen another place because of the failure.
            let target = Some(state.target_for(&peer));
            let Some(transfer) = state.transfer(id) else {
                return;
            };
            transfer.target = target;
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
            } else if arrived.is_some_and(|path| path.exists()) {
                // Files and folders get their names only after they were verified.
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
            folder,
            selectable,
            ..
        } = event
        else {
            return;
        };
        // The connection can be older than the decision to remove the device.
        if !self.trust.contains(peer_id) {
            approval::decide(*request_id, Decision::decline());
            return;
        }
        let directory = PathBuf::from(receive_directory);
        if !resuming && directory == self.inbox {
            // Every transfer gets a directory of its own, so names never collide. The
            // engine then asks again.
            let private = Self::new_id().map(|name| self.inbox.join(name));
            match private.and_then(|path| fs::create_dir(&path).map(|()| path)) {
                Ok(directory) => {
                    let place = approval::Place { directory, by_type: false };
                    approval::relocate(*request_id, place);
                }
                Err(error) => {
                    eprintln!("Could not prepare a directory for a transfer: {error}");
                    approval::decide(*request_id, Decision::decline());
                }
            }
            return;
        }
        let offered: Vec<_> = match files {
            Some(files) => files.iter().map(|file| (file.name, file.bytes)).collect(),
            None => vec![(*filename, *total_bytes)],
        };
        let (target, files) = {
            let state = self.state();
            // What is resumed goes to the place that was chosen at the beginning.
            let known = state.transfers.iter().find(|transfer| {
                *resuming && transfer.received_file(&directory, filename)
            });
            let files: Vec<_> = offered
                .into_iter()
                .map(|(name, bytes)| {
                    let known = known.and_then(|transfer| {
                        transfer.files.iter().find(|file| file.name == name)
                    });
                    let subfolder = match known {
                        Some(file) => file.subfolder.clone(),
                        None => state.subfolder(peer_id, name, folder.is_some()),
                    };
                    OfferedFile { name: name.to_owned(), bytes, subfolder }
                })
                .collect();
            let target = known.and_then(|transfer| transfer.target.clone());
            (target.unwrap_or_else(|| state.target_for(peer_id)), files)
        };
        let (mut taken, target_error) = match self.taken_names(&target, &files) {
            Ok(taken) => (taken, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        if *resuming {
            // The user knows this from the first request.
            taken.clear();
        }
        let update = folder.as_ref().is_some_and(|folder| folder.update);
        // What was copied from an earlier version of a resumed folder is already there.
        let versions = if update && !resuming {
            self.folder_versions(peer_id, filename)
        } else {
            Vec::new()
        };
        let free = available_bytes(&self.inbox);

        let mut state = self.state();
        let mut request = Request {
            id: *request_id,
            peer_id: (*peer_id).to_owned(),
            peer_name: state.peer_name(peer_id),
            files,
            folder: folder.as_ref().map(|folder| OfferedFolder {
                files: folder.file_count,
                update: folder.update,
            }),
            versions,
            total_bytes: *total_bytes,
            selectable: *selectable,
            resuming: *resuming,
            expires_at: timestamp(OffsetDateTime::now_utc() + ANSWER_TIME),
            answered: false,
            target,
            target_error,
            taken,
            missing_space: None,
            notice: None,
            chosen: None,
            picked: None,
            accepted: false,
            automatic: false,
            session: *session_id,
            directory,
        };
        state.requests.retain(|other| other.id != request.id);
        let reserved = state.reserved_bytes(false);
        let needed = state.space_needed(&request);
        request.missing_space = free
            .and_then(|free| reserved.saturating_add(needed).checked_sub(free))
            .filter(|missing| *missing > 0);
        // The decision and the reservation of the space must not be separated.
        match state.objection(&request, needed, reserved, free) {
            None => {
                request.answered = true;
                request.accepted = true;
                request.automatic = true;
            }
            Some(reason) => {
                request.notice =
                    reason.map(|reason| format!("Auto-Accept did not apply. {reason}"));
            }
        }
        let (automatic, notice) = (request.automatic, request.announcement());
        state.requests.push(request);
        self.touch(&mut state);
        drop(state);
        if automatic {
            approval::decide(*request_id, Decision::accept());
        } else {
            self.notify_hidden(&notice);
        }
    }

    /// Which of the files have a name that exists already where they are saved.
    fn taken_names(&self, target: &SaveTarget, files: &[OfferedFile]) -> io::Result<Vec<String>> {
        let mut names: HashMap<&str, Vec<&str>> = HashMap::new();
        for file in files {
            names.entry(&file.subfolder).or_default().push(&file.name);
        }
        let mut taken = Vec::new();
        for (folder, names) in names {
            let place = Place { target: target.clone(), folder: folder.to_owned() };
            taken.extend(self.platform.taken_names(&place, &names)?);
        }
        Ok(taken)
    }

    /// The user has left the application without an answer to these.
    pub(super) fn announce_requests(&self) {
        let notices: Vec<_> = {
            let state = self.state();
            let waiting = state.requests.iter().filter(|request| !request.answered);
            waiting.map(Request::announcement).collect()
        };
        for notice in &notices {
            self.notify_hidden(notice);
        }
    }

    pub(super) fn request_closed(&self, id: u64, decision: &str) {
        let mut state = self.state();
        let Some(position) = state.requests.iter().position(|request| request.id == id) else {
            return;
        };
        let mut request = state.requests.remove(position);
        self.platform.withdraw(&request.key());
        if decision != "accepted" {
            request.picked = None;
        }
        // Without a transfer, nothing needs the other folders that the user has picked.
        let picked = request.versions.iter().filter(|version| version.is_picked());
        let unused = picked.filter(|version| request.picked.as_ref() != Some(&version.uri));
        state.released.extend(unused.map(|version| version.uri.clone()));
        if decision == "accepted" {
            self.accepted(&mut state, request);
        } else if !request.resuming {
            let _ = fs::remove_dir_all(&request.directory);
            let mut transfer = request.transfer(None);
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
        drop(state);
        self.release_unused();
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
                transfer.files.extend(request.transfer(request.chosen.as_deref()).files);
            }
            transfer.status = Status::Active;
            transfer.message = None;
            transfer.outcome = None;
            transfer.id.clone()
        } else {
            let mut transfer = request.transfer(request.chosen.as_deref());
            transfer.status = Status::Active;
            transfer.selected = request.chosen.as_ref().map(|chosen| Selected {
                offered_files: request.files.len() as u32,
                offered_bytes: request.total_bytes,
                accepted_files: chosen.len() as u32,
                accepted_bytes: request.bytes_of(Some(chosen)),
            });
            transfer.auto_accepted = request.automatic;
            transfer.target = Some(request.target);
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
        state.meters.remove(id);
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        transfer.settle();
        let (status, notice) = (transfer.status, transfer.notice_of_end());
        self.save_transfers(&state);
        self.touch(&mut state);
        drop(state);
        if let Some(notice) = notice {
            self.notify_hidden(&notice);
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
        let (id, index) = state.file_of(info)?;
        change(state.transfer(&id)?, index);
        self.touch(&mut state);
        Some((id, index))
    }

    pub(super) fn file_started(
        &self,
        info: &TransferInfo,
        offset: u64,
        files_done: Option<u32>,
        resumed: bool,
    ) {
        let started = self.update_file(info, |transfer, index| {
            transfer.resumes += u32::from(resumed);
            if !matches!(transfer.status, Status::Pausing | Status::Cancelling) {
                transfer.status = Status::Active;
            }
            transfer.phase = None;
            let file = &mut transfer.files[index];
            file.status = FileStatus::Active;
            file.transferred = offset;
            file.resume_key.clone_from(&info.resume_key);
            if let Some(folder) = &mut file.folder {
                folder.files_done = files_done.unwrap_or_default();
            }
        });
        let Some((id, _)) = started else {
            return;
        };
        let mut state = self.state();
        let base = state.transfer(&id).and_then(|transfer| transfer.measured).unwrap_or_default();
        state.meters.insert(
            id,
            Meter {
                started: std::time::Instant::now(),
                offset,
                base,
            },
        );
        // The connection has proven which device this is.
        if let (Some(peer_id), Ok(address)) = (&info.peer_id, info.peer.parse::<SocketAddr>()) {
            let port = match info.direction {
                EngineDirection::Send => address.port(),
                EngineDirection::Receive => self.config.remote.transfer,
            };
            self.remember_address(&mut state, peer_id, SocketAddr::new(address.ip(), port));
            self.contact(&mut state, peer_id);
        }
        self.save_transfers(&state);
    }

    pub(super) fn file_progress(
        &self,
        info: &TransferInfo,
        transferred: u64,
        speed: f64,
        files_done: Option<u32>,
    ) {
        let mut state = self.state();
        let Some((id, index)) = state.file_of(info) else {
            return;
        };
        state.measure(&id, transferred, speed, transferred >= info.total_bytes);
        if let Some(job) = state.jobs.get_mut(&id) {
            job.moved = true;
        }
        if let Some(transfer) = state.transfer(&id) {
            transfer.speed = speed;
            let file = &mut transfer.files[index];
            file.transferred = transferred;
            if let (Some(folder), Some(done)) = (&mut file.folder, files_done) {
                folder.files_done = done;
            }
        }
        self.touch_progress(&mut state);
    }

    pub(super) fn steps_known(&self, info: &TransferInfo, steps: &StepTimes) {
        if let Ok(steps) = serde_json::to_value(steps) {
            self.update_file(info, |transfer, _| transfer.add_steps(steps));
        }
    }

    /// Something other than the transfer of data takes a while.
    pub(super) fn phase_changed(&self, info: &TransferInfo, name: &str, done: u64, total: u64) {
        let name = match name {
            "hashing" => PhaseName::Hashing,
            "analysing" => PhaseName::Analysing,
            "copying" => PhaseName::Copying,
            _ => PhaseName::Verifying,
        };
        let mut state = self.state();
        let Some((id, _)) = state.file_of(info) else {
            return;
        };
        if let Some(transfer) = state.transfer(&id) {
            let new = transfer.phase.is_none_or(|phase| phase.name != name);
            transfer.phase = Some(Phase { name, done, total });
            transfer.speed = 0.0;
            if new {
                self.touch(&mut state);
            } else {
                self.touch_progress(&mut state);
            }
        }
    }

    pub(super) fn folder_compared(&self, info: &TransferInfo, summary: &FolderComparison) {
        self.update_file(info, |transfer, index| {
            if let Some(folder) = &mut transfer.files[index].folder {
                folder.unchanged = summary.based.then_some(summary.identical_files);
                folder.reused_bytes = summary.based.then_some(summary.identical_bytes);
                folder.new_files = summary.new_files.filter(|_| summary.based);
                folder.changed_files = summary.changed_files.filter(|_| summary.based);
            }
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
            if let Some(folder) = &mut file.folder {
                folder.files_done = folder.files;
            }
            transfer.phase = None;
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
            transfer.phase = None;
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
            let usual = state.settings.save_target.clone();
            let Some(transfer) = state.transfer(id) else {
                return;
            };
            let target = transfer.target.clone().unwrap_or(usual);
            match transfer.files.get(index) {
                Some(file) if file.status == FileStatus::Received => (file.clone(), target),
                _ => return,
            }
        };
        let Some(directory) = &file.directory else {
            return;
        };
        let path = directory.join(&file.name);
        let place = Place { target, folder: file.subfolder.clone() };
        let started = std::time::Instant::now();
        if let Some(unfinished) = &file.export {
            if file.folder.is_some() {
                self.platform.discard_folder(unfinished);
            } else {
                self.platform.discard_export(unfinished);
            }
        }
        let saved = if file.folder.is_some() {
            self.export_folder(id, index, &file, &place)
        } else {
            self.export_file(id, index, &file, &path, &place).map(|saved| (saved, true))
        };

        let mut state = self.state();
        let Some(transfer) = state.transfer(id) else {
            return;
        };
        transfer.phase = None;
        transfer.saving_ms += started.elapsed().as_millis() as u64;
        let entry = &mut transfer.files[index];
        entry.export = None;
        match saved {
            Ok((saved, atomic)) => {
                if !atomic {
                    transfer.notice = Some(
                        "The chosen folder does not allow renaming, so the new folder was visible there while it was still incomplete. All of its files are complete now."
                            .to_owned(),
                    );
                }
                entry.status = FileStatus::Done;
                entry.uri = Some(saved.uri);
                let offered = std::mem::replace(&mut entry.name, saved.name);
                if let Some(folder) = &mut entry.folder {
                    folder.offered = Some(offered);
                }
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

    /// Remember an unfinished copy, because the process can end while it is written.
    pub(super) fn set_export(&self, id: &str, index: usize, uri: &str) {
        let mut state = self.state();
        if let Some(transfer) = state.transfer(id) {
            transfer.files[index].export = Some(uri.to_owned());
        }
        self.save_transfers(&state);
    }

    fn export_file(
        &self,
        id: &str,
        index: usize,
        file: &TransferFile,
        path: &Path,
        place: &Place,
    ) -> io::Result<Saved> {
        let source = File::open(path)?;
        let mut export = self.platform.begin_export(place, &file.name)?;
        self.set_export(id, index, &export.uri);
        copy_verified(source, &mut export.file, file.sha256.as_deref(), &mut |_| {})
            .and_then(|()| export.file.sync_all())
            .and_then(|()| {
                // Some providers take a file only after it was closed.
                drop(export.file);
                self.platform.finish_export(place, &export.uri, &file.name)
            })
            .inspect_err(|_| self.platform.discard_export(&export.uri))
    }
}

impl State {
    /// Where files of a device are saved.
    pub(super) fn target_for(&self, peer_id: &str) -> SaveTarget {
        let profile = self.profiles.get(peer_id);
        profile
            .and_then(|profile| profile.save_target.clone())
            .unwrap_or_else(|| self.settings.save_target.clone())
    }

    /// The folder below this place, if the user wants received files to be sorted.
    fn subfolder(&self, peer_id: &str, name: &str, is_folder: bool) -> String {
        let profile = self.profiles.get(peer_id).map(|profile| profile.organize);
        let organize = Organize::of(profile.unwrap_or_default(), self.settings.organize);
        organize.folder(&self.peer_name(peer_id), peer_id, name, is_folder)
    }

    /// What accepted transfers will still take of the free space. The data itself is
    /// certain. The copies for other applications can also go to another disk.
    fn reserved_bytes(&self, only_data: bool) -> u64 {
        let running = self.transfers.iter().filter(|transfer| {
            transfer.direction == Direction::Receive && transfer.status.is_running()
        });
        let running = running.map(|transfer| {
            if only_data {
                transfer.total_bytes().saturating_sub(transfer.transferred_bytes())
            } else {
                transfer.space_left()
            }
        });
        let accepted = self.requests.iter().filter(|request| request.accepted);
        let accepted = accepted.map(|request| {
            if only_data {
                request.bytes_of(request.chosen.as_deref())
            } else {
                self.space_needed(request)
            }
        });
        running.chain(accepted).fold(0, u64::saturating_add)
    }

    fn space_needed(&self, request: &Request) -> u64 {
        // The engine knows how much of a resumed transfer is there.
        let known = self.transfers.iter().find(|transfer| {
            request.resuming
                && request
                    .files
                    .first()
                    .is_some_and(|file| transfer.received_file(&request.directory, &file.name))
        });
        known.map_or_else(
            || request.transfer(request.chosen.as_deref()).space_left(),
            Transfer::space_left,
        )
    }

    /// Why a request needs the user. The inner value says why Auto-Accept did not apply.
    #[allow(clippy::option_option)] // Without a text, Auto-Accept is turned off.
    fn objection(
        &self,
        request: &Request,
        needed_bytes: u64,
        reserved_bytes: u64,
        free_bytes: Option<u64>,
    ) -> Option<Option<&'static str>> {
        let Some(profile) =
            self.profiles.get(&request.peer_id).filter(|profile| profile.auto_accept)
        else {
            return Some(None);
        };
        let device =
            self.devices.iter().find(|device| device.identity.fingerprint == request.peer_id);
        let running = self.transfers.iter().filter(|transfer| {
            transfer.auto_accepted
                && transfer.status.is_running()
                && transfer.peer_id == request.peer_id
        });
        let waiting = self
            .requests
            .iter()
            .filter(|other| other.automatic && other.peer_id == request.peer_id);
        let circumstances = Circumstances {
            profile,
            paired: device.is_some(),
            pairing_unconfirmed: device.is_some_and(|device| device.pairing_unconfirmed),
            receiving_enabled: self.settings.incoming_transfers,
            resuming: request.resuming,
            update: request.folder.as_ref().is_some_and(|folder| folder.update),
            target_available: request.target_error.is_none(),
            conflict: !request.taken.is_empty(),
            bytes: request.total_bytes,
            accepted_bytes: running
                .map(Transfer::total_bytes)
                .chain(waiting.map(|request| request.total_bytes))
                .fold(0, u64::saturating_add),
            needed_bytes,
            free_bytes,
            reserved_bytes,
        };
        circumstances.objection().map(Some)
    }

    /// The transfer that the engine reports about, and the index of the file.
    fn file_of(&self, info: &TransferInfo) -> Option<(String, usize)> {
        let id = self.sessions.get(&info.session_id)?;
        let transfer = self.transfers.iter().find(|transfer| transfer.id == *id)?;
        let index = transfer.file_index(info.resume_key.as_deref(), &info.filename)?;
        Some((id.clone(), index))
    }

    /// Note what has crossed the network since the current file started.
    fn measure(&mut self, id: &str, transferred: u64, speed: f64, last: bool) {
        /// The first moments say little about the speed.
        const PEAK_DELAY: f64 = 1.0;
        let Some(meter) = self.meters.get(id) else {
            return;
        };
        let mut measured = meter.base;
        measured.bytes += transferred.saturating_sub(meter.offset);
        measured.seconds += meter.started.elapsed().as_secs_f64();
        if measured.seconds >= PEAK_DELAY {
            // The last report of the engine is an average.
            let speed = if last { 0.0 } else { speed };
            measured.peak = measured.peak.max(speed).max(measured.average().unwrap_or(0.0));
        }
        if last {
            self.meters.remove(id);
        }
        if let Some(transfer) = self.transfer(id) {
            // An earlier peak stays even if the current file has only started.
            measured.peak = measured.peak.max(transfer.measured.unwrap_or_default().peak);
            transfer.measured = Some(measured);
        }
    }
}

impl Request {
    /// Check which files the user wants. Nothing means all of them.
    fn choose(&self, files: Option<Vec<u32>>) -> Result<Option<Vec<u32>>, &'static str> {
        let Some(mut files) = files else {
            return Ok(None);
        };
        files.sort_unstable();
        files.dedup();
        if files.is_empty() {
            return Err("Select at least one file.");
        }
        if files.last().is_some_and(|last| *last as usize >= self.files.len()) {
            return Err("The offered files have changed.");
        }
        if files.len() == self.files.len() {
            return Ok(None);
        }
        if !self.selectable {
            return Err("These files can only be accepted together.");
        }
        Ok(Some(files))
    }

    /// Whether this is a newer version of a folder and nothing of it has arrived yet.
    pub(super) fn is_new_update(&self) -> bool {
        !self.resuming && self.folder.as_ref().is_some_and(|folder| folder.update)
    }

    /// The folder that the user wants to compare with. Only those that were offered count.
    fn version(&self, index: usize) -> Result<&Version, &'static str> {
        let version = self.versions.get(index).filter(|_| self.is_new_update());
        version.ok_or("The earlier version is not available any more.")
    }

    fn wanted(&self, chosen: Option<&[u32]>) -> impl Iterator<Item = &OfferedFile> {
        self.files.iter().zip(0_u32..).filter_map(move |(file, number)| {
            chosen.is_none_or(|chosen| chosen.contains(&number)).then_some(file)
        })
    }

    fn bytes_of(&self, chosen: Option<&[u32]>) -> u64 {
        self.wanted(chosen).map(|file| file.bytes).fold(0, u64::saturating_add)
    }

    fn transfer(&self, chosen: Option<&[u32]>) -> Transfer {
        let files = self.wanted(chosen).map(|file| TransferFile {
            subfolder: file.subfolder.clone(),
            directory: Some(self.directory.clone()),
            folder: self.folder.as_ref().map(|folder| Folder {
                files: folder.files,
                update: folder.update,
                base: self.picked.clone(),
                ..Folder::default()
            }),
            ..TransferFile::new(&file.name, file.bytes)
        });
        Transfer::new(
            Inner::new_id().unwrap_or_else(|_| format!("request-{}", self.id)),
            Direction::Receive,
            &self.peer_id,
            &self.peer_name,
            files.collect(),
        )
    }

    fn key(&self) -> String {
        format!("request:{}", self.id)
    }

    fn announcement(&self) -> Notice {
        let what = match (&self.folder, self.files.len()) {
            (Some(_), _) => "a folder",
            (None, 1) => "a file",
            _ => "files",
        };
        Notice {
            key: self.key(),
            kind: NoticeKind::Request,
            title: format!("{} wants to send {what}", self.peer_name),
            text: describe_files(self.files.iter().map(|file| file.name.as_str())),
            open: self.key(),
            actions: vec![Action::new(format!("decline:{}", self.id), "Decline")],
        }
    }
}
