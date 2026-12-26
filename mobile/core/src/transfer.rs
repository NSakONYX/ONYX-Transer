//! Transfers as the user sees them. One transfer can hold several files.
use std::path::{Path, PathBuf};

use onyx_engine::folder::check_root;
use onyx_engine::folder::exclusions::Rules;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::network::now;
use crate::platform::{Notice, NoticeKind, SaveTarget};

/// The most files that the protocol allows in one session.
pub const MAX_FILES: usize = 256;
const MAX_NAME: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waits for its turn or for the other device.
    Queued,

    Preparing,
    Connecting,
    /// The user of the other device has not answered yet.
    Waiting,
    Active,
    Pausing,
    Cancelling,
    /// Received files are moved to the place that the user has chosen.
    Saving,

    // These need a decision and stay in the list of transfers.
    Paused,
    Interrupted,
    Failed,
    /// Received files could not be saved and are still inside the application.
    Unsaved,

    // These are only in the history.
    Completed,
    Cancelled,
    Declined,
}

impl Status {
    pub fn is_running(self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Connecting
                | Self::Waiting
                | Self::Active
                | Self::Pausing
                | Self::Cancelling
                | Self::Saving
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Pending,
    Active,
    /// Both devices know how much has arrived, and the transfer can continue there.
    Partial,
    /// Verified, but still inside the application.
    Received,
    Unsaved,
    Done,
    Failed,
    /// The other device did not want this file.
    Skipped,
}

/// Why a queued transfer has not started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    /// Other transfers come first.
    Turn,
    /// The device has not been found.
    Device,
    /// The device has no free place for another transfer.
    Busy,
    /// The connection was lost.
    Connection,
    /// The phone has to cool down.
    Heat,
}

/// The contents of a folder, which is transferred like one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub files: u32,
    pub files_done: u32,
    /// Entries that cannot be sent. The user has seen them.
    pub skipped: u32,
    /// Send only what an earlier copy on the other device lacks.
    pub update: bool,
    /// How many files the earlier copy already had.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unchanged: Option<u32>,
    /// What of them did not have to be sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reused_bytes: Option<u64>,
    /// How many files the earlier copy did not have, and how many were different there. Only
    /// the receiver knows this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_files: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    /// The name of a received folder on the other device. The saved one can have a number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offered: Option<String>,
    /// The earlier copy, if the access to it ends together with the transfer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// What the user leaves out. Continuing and updating use the same rules.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<Rules>,
    /// How much that is, as far as it was counted before sending.
    pub excluded_files: u64,
    pub excluded_bytes: u64,
}

/// A part of the offered files was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selected {
    pub offered_files: u32,
    pub offered_bytes: u64,
    pub accepted_files: u32,
    pub accepted_bytes: u64,
}

/// The last comparison of received files with their digests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Integrity {
    pub checked_at: String,
    /// A report of the engine.
    pub report: Value,
}

/// A long step in which no data crosses the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseName {
    /// Reading files for their checksums before they are offered.
    Hashing,
    /// Comparing with an earlier copy.
    Analysing,
    /// Taking files from an earlier copy.
    Copying,
    Verifying,
    /// Writing verified files to the place that the user has chosen.
    Saving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Phase {
    pub name: PhaseName,
    pub done: u64,
    /// Zero if it is not known.
    pub total: u64,
}

/// What has crossed the network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Measured {
    pub bytes: u64,
    pub seconds: f64,
    /// Bytes per second.
    pub peak: f64,
}

impl Measured {
    pub fn add(&mut self, other: Self) {
        self.bytes += other.bytes;
        self.seconds += other.seconds;
        self.peak = self.peak.max(other.peak);
    }

    pub fn average(&self) -> Option<f64> {
        (self.seconds > 0.0).then(|| self.bytes as f64 / self.seconds)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransferFile {
    pub name: String,
    pub bytes: u64,
    pub transferred: u64,
    pub status: FileStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Where a received file has been saved, for other applications.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_key: Option<String>,
    /// The document that is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A copy of a document that cannot be read more than once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<PathBuf>,
    /// The private directory in which a file arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
    /// The incomplete copy for other applications. The process can end while it is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    /// The folder below the save target in which it is saved.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subfolder: String,
}

impl TransferFile {
    pub fn new(name: &str, bytes: u64) -> Self {
        Self {
            name: name.to_owned(),
            bytes,
            transferred: 0,
            status: FileStatus::Pending,
            sha256: None,
            uri: None,
            resume_key: None,
            source: None,
            copy: None,
            directory: None,
            export: None,
            folder: None,
            subfolder: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub direction: Direction,
    pub peer_id: String,
    pub peer_name: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub files: Vec<TransferFile>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Bytes per second.
    #[serde(default, skip_deserializing)]
    pub speed: f64,
    /// How a transfer ends once its received files have been saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<Wait>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub phase: Option<Phase>,
    /// Missing if nothing was transferred, or in transfers of older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
    /// Attempts in a row that have failed.
    #[serde(default)]
    pub attempts: u32,
    /// Accepted without asking, because the user allows this for the device.
    #[serde(default)]
    pub auto_accepted: bool,
    /// Where received files are saved. Later changes of the settings do not matter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<SaveTarget>,
    /// Something about a completed transfer that the user should know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// How long its steps took, in the form of the engine. Several files add up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Value>,
    /// Milliseconds for writing received files to the place that the user has chosen.
    #[serde(default)]
    pub saving_ms: u64,
    #[serde(default)]
    pub queued_ms: u64,
    /// Since when it waits, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_since: Option<i64>,
    /// How often it continued after an interruption.
    #[serde(default)]
    pub resumes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<Selected>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<Integrity>,
}

impl Transfer {
    pub fn new(
        id: String,
        direction: Direction,
        peer_id: &str,
        peer_name: &str,
        files: Vec<TransferFile>,
    ) -> Self {
        Self {
            id,
            direction,
            peer_id: peer_id.to_owned(),
            peer_name: peer_name.to_owned(),
            status: Status::Queued,
            message: None,
            files,
            created_at: now(),
            finished_at: None,
            speed: 0.0,
            outcome: None,
            wait: None,
            phase: None,
            measured: None,
            attempts: 0,
            auto_accepted: false,
            target: None,
            notice: None,
            steps: None,
            saving_ms: 0,
            queued_ms: 0,
            queued_since: None,
            resumes: 0,
            selected: None,
            integrity: None,
        }
    }

    /// The files that both users want to transfer.
    pub fn wanted(&self) -> impl Iterator<Item = &TransferFile> {
        self.files.iter().filter(|file| file.status != FileStatus::Skipped)
    }

    pub fn enter_queue(&mut self) {
        self.status = Status::Queued;
        self.queued_since = Some(milliseconds());
    }

    pub fn leave_queue(&mut self) {
        if let Some(since) = self.queued_since.take() {
            self.queued_ms += milliseconds().saturating_sub(since).max(0) as u64;
        }
    }

    /// Add how long the steps for one file took.
    pub fn add_steps(&mut self, steps: Value) {
        match &mut self.steps {
            Some(sum) => add_numbers(sum, steps),
            None => self.steps = Some(steps),
        }
    }

    /// The space on this phone that a running transfer will still take: the rest of the data,
    /// and a copy for other applications beside the private one.
    pub fn space_left(&self) -> u64 {
        let open = || self.wanted().filter(|file| file.status != FileStatus::Done);
        let rest: u64 = open().map(|file| file.bytes.saturating_sub(file.transferred)).sum();
        // Files are saved one after the other.
        rest + open().map(|file| file.bytes).max().unwrap_or(0)
    }

    pub fn total_bytes(&self) -> u64 {
        self.wanted().map(|file| file.bytes).sum()
    }

    pub fn transferred_bytes(&self) -> u64 {
        self.wanted().map(|file| file.transferred).sum()
    }

    pub fn percent(&self) -> u8 {
        let total = self.total_bytes();
        if total == 0 {
            return 0;
        }
        (self.transferred_bytes() as f64 / total as f64 * 100.0).min(100.0) as u8
    }

    pub fn has(&self, status: FileStatus) -> bool {
        self.files.iter().any(|file| file.status == status)
    }

    pub fn is_complete(&self) -> bool {
        self.wanted().all(|file| file.status == FileStatus::Done)
    }

    /// A short name for all files together.
    pub fn title(&self) -> String {
        describe_files(self.wanted().map(|file| file.name.as_str()))
    }

    /// Find a file by what the engine reports about it.
    pub fn file_index(&self, key: Option<&str>, name: &str) -> Option<usize> {
        let by_key = key.and_then(|key| {
            self.files.iter().position(|file| file.resume_key.as_deref() == Some(key))
        });
        by_key.or_else(|| {
            self.files.iter().position(|file| {
                file.name == name && (file.resume_key.is_none() || file.resume_key.as_deref() == key)
            })
        })
    }

    /// What the user learns if the application is hidden when the work has stopped.
    pub fn notice_of_end(&self) -> Option<Notice> {
        let peer = &self.peer_name;
        let sending = self.direction == Direction::Send;
        let (kind, title) = match self.status {
            Status::Completed if sending => (NoticeKind::Completed, format!("Sent to {peer}")),
            Status::Completed => (NoticeKind::Completed, format!("Received from {peer}")),
            Status::Interrupted => {
                (NoticeKind::Problem, format!("The transfer with {peer} was interrupted"))
            }
            Status::Queued if self.has(FileStatus::Partial) => {
                (NoticeKind::Problem, format!("The connection to {peer} was lost"))
            }
            Status::Unsaved => (NoticeKind::Problem, format!("Files from {peer} are not saved yet")),
            Status::Failed | Status::Declined if sending => {
                (NoticeKind::Problem, format!("Not sent to {peer}"))
            }
            Status::Failed => (NoticeKind::Problem, format!("Not received from {peer}")),
            _ => return None,
        };
        Some(Notice {
            key: format!("transfer:{}", self.id),
            kind,
            title,
            text: self.title(),
            open: format!("transfer:{}", self.id),
            actions: Vec::new(),
        })
    }

    pub fn received_file(&self, directory: &Path, name: &str) -> bool {
        self.files
            .iter()
            .any(|file| file.name == name && file.directory.as_deref() == Some(directory))
    }

    /// The state of a transfer that nothing works on.
    pub fn settle(&mut self) {
        self.speed = 0.0;
        self.phase = None;
        self.status = if self.has(FileStatus::Received) {
            Status::Saving
        } else if self.has(FileStatus::Unsaved) {
            Status::Unsaved
        } else if self.is_complete() {
            self.message = None;
            Status::Completed
        } else if self.has(FileStatus::Partial) {
            match self.outcome {
                Some(Status::Paused) => Status::Paused,
                _ => Status::Interrupted,
            }
        } else {
            self.outcome.unwrap_or(Status::Failed)
        };
    }
}

fn milliseconds() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

/// Add all numbers in a tree of objects to those of another one.
fn add_numbers(sum: &mut Value, more: Value) {
    match (sum, more) {
        (Value::Object(sum), Value::Object(more)) => {
            for (key, value) in more {
                match sum.get_mut(&key) {
                    Some(old) => add_numbers(old, value),
                    None => {
                        sum.insert(key, value);
                    }
                }
            }
        }
        (sum, more) => {
            if let (Some(a), Some(b)) = (sum.as_f64(), more.as_f64()) {
                *sum = (a + b).into();
            }
        }
    }
}

pub fn describe_files<'a>(mut names: impl Iterator<Item = &'a str>) -> String {
    let first = names.next().unwrap_or_default();
    match names.count() {
        0 => first.to_owned(),
        more => format!("{first} and {more} more"),
    }
}

/// Turn the name of a document into one that every device accepts.
pub fn portable_name(name: &str) -> String {
    if check_root(name).is_ok() {
        return name.to_owned();
    }
    let replaced: String = name
        .chars()
        .map(|character| {
            if check_root(&format!("a{character}a")).is_ok() { character } else { '_' }
        })
        .collect();
    let trimmed = shorten(replaced.trim_end_matches(['.', ' ']), MAX_NAME);
    if trimmed.is_empty() {
        return "file".to_owned();
    }
    if check_root(&trimmed).is_ok() {
        return trimmed;
    }
    // The name itself is reserved.
    shorten(&format!("_{trimmed}"), MAX_NAME)
}

/// Shorten a name but keep its extension.
fn shorten(name: &str, limit: usize) -> String {
    if name.len() <= limit {
        return name.to_owned();
    }
    let (stem, extension) = split_extension(name);
    let mut end = limit.saturating_sub(extension.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{extension}", stem[..end].trim_end())
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 16 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// Number a name if another file already has it. Some devices ignore the case.
pub fn unique_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let (stem, extension) = split_extension(name);
    (1_u32..)
        .map(|number| {
            let suffix = format!(" ({number}){extension}");
            format!("{}{suffix}", shorten(stem, MAX_NAME - suffix.len()))
        })
        .find(|candidate| !taken(candidate))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers_of_the_first_version_can_still_be_read() {
        let old = r#"{"id":"1","direction":"receive","peer_id":"p","peer_name":"PC","status":"paused",
            "files":[{"name":"a","bytes":10,"transferred":4,"status":"partial"}],
            "created_at":"2026-01-02T03:04:05Z","speed":1.0}"#;
        let transfer: Transfer = serde_json::from_str(old).unwrap();
        assert_eq!((transfer.measured, transfer.attempts, transfer.wait), (None, 0, None));
        // Six bytes are missing, and saving needs a second copy.
        assert_eq!(transfer.space_left(), 16);
    }

    #[test]
    fn a_file_that_nobody_wanted_is_never_a_completed_one() {
        let files = vec![TransferFile::new("a", 1), TransferFile::new("b", 2)];
        let mut transfer = Transfer::new(String::new(), Direction::Send, "", "", files);
        transfer.files[0].status = FileStatus::Skipped;
        assert_eq!((transfer.total_bytes(), transfer.title().as_str()), (2, "b"));
        assert!(!transfer.is_complete());
        transfer.files[1].status = FileStatus::Done;
        assert!(transfer.is_complete());
        for steps in [r#"{"total_ms":1.5,"during":{"read_ms":1}}"#, r#"{"wait_ms":2,"total_ms":2}"#] {
            transfer.add_steps(serde_json::from_str(steps).unwrap());
        }
        let expected = r#"{"during":{"read_ms":1},"total_ms":3.5,"wait_ms":2}"#;
        assert_eq!(transfer.steps.unwrap(), serde_json::from_str::<Value>(expected).unwrap());
    }

    #[test]
    fn names_of_documents_become_portable() {
        for (name, expected) in [
            ("Zażółć 東京.txt", "Zażółć 東京.txt"),
            ("12:30 a/b?.pdf", "12_30 a_b_.pdf"),
            ("notes. ", "notes"),
            ("CON.txt", "_CON.txt"),
            ("...", "file"),
            ("", "file"),
            (".onyx-1", "_.onyx-1"),
        ] {
            assert_eq!(portable_name(name), expected, "{name}");
        }
        let long = portable_name(&format!("{}.jpeg", "ż".repeat(200)));
        assert!(long.len() <= MAX_NAME && long.ends_with("ż.jpeg"));
        assert!(check_root(&long).is_ok());
    }

    #[test]
    fn equal_names_are_numbered() {
        let taken = ["a.jpg", "a (1).jpg", ".env"];
        let taken = |name: &str| taken.contains(&name.to_lowercase().as_str());
        assert_eq!(unique_name("A.jpg", &taken), "A (2).jpg");
        assert_eq!(unique_name("b.jpg", &taken), "b.jpg");
        assert_eq!(unique_name(".env", &taken), ".env (1)");
    }

    #[test]
    fn a_transfer_ends_only_after_its_files_were_saved() {
        let files = vec![TransferFile::new("a", 1), TransferFile::new("b", 1)];
        let mut transfer = Transfer::new(String::new(), Direction::Receive, "", "", files);
        transfer.outcome = Some(Status::Failed);
        for (files, expected) in [
            ([FileStatus::Received, FileStatus::Partial], Status::Saving),
            ([FileStatus::Unsaved, FileStatus::Partial], Status::Unsaved),
            ([FileStatus::Done, FileStatus::Partial], Status::Interrupted),
            ([FileStatus::Done, FileStatus::Pending], Status::Failed),
            ([FileStatus::Done, FileStatus::Done], Status::Completed),
        ] {
            for (file, status) in transfer.files.iter_mut().zip(files) {
                file.status = status;
            }
            transfer.settle();
            assert_eq!(transfer.status, expected);
        }
    }
}
