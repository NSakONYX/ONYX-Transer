use serde::Serialize;

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::host;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Clone, Debug, Serialize)]
pub struct TransferInfo {
    pub id: u64,
    #[serde(skip_serializing_if = "no_session")]
    pub session_id: u64,
    pub filename: String,
    pub total_bytes: u64,
    pub direction: Direction,
    pub peer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_key: Option<String>,
    /// The number of files in a folder. Missing for a single file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_count: Option<u32>,
}

fn no_session(id: &u64) -> bool {
    *id == 0
}

impl TransferInfo {
    pub fn new(
        session_id: u64,
        filename: &str,
        total_bytes: u64,
        direction: Direction,
        peer: &str,
    ) -> Self {
        Self {
            id: next_id(),
            session_id,
            filename: filename.to_string(),
            total_bytes,
            direction,
            peer: peer.to_string(),
            peer_id: None,
            resume_key: None,
            file_count: None,
        }
    }
}

/// What an incoming request adds for a folder.
#[derive(Clone, Copy, Serialize)]
pub struct FolderOffer<'a> {
    pub file_count: u32,
    /// Differs from the offered name if that one is already taken.
    pub saved_name: &'a str,
    /// An earlier version on this device can be used.
    pub update: bool,
}

/// How a folder differs from the version that the receiver already has.
#[derive(Clone, Copy, Serialize)]
pub struct FolderComparison {
    /// Whether the receiver has chosen an earlier version at all.
    pub based: bool,
    pub identical_files: u32,
    pub identical_bytes: u64,
    pub needed_files: u32,
    pub needed_bytes: u64,
    /// The sender does not learn these numbers.
    pub new_files: Option<u32>,
    pub changed_files: Option<u32>,
}

/// One of several files in an incoming request.
#[derive(Clone, Copy, Serialize)]
pub struct OfferedFile<'a> {
    pub name: &'a str,
    pub bytes: u64,
}

/// A path in the form that other programs accept. Windows adds a prefix to the
/// paths that it resolves. Returns nothing if the path is not valid Unicode.
pub fn plain_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if cfg!(windows)
        && let Some(rest) = text.strip_prefix(r"\\?\")
    {
        if let Some(share) = rest.strip_prefix(r"UNC\") {
            return Some(format!(r"\\{share}"));
        }
        if rest.as_bytes().get(1) == Some(&b':') {
            return Some(rest.to_owned());
        }
    }
    Some(text.to_owned())
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event<'a> {
    ServerStarted {
        tcp_port: u16,
        discovery_port: u16,
        max_connections: usize,
    },

    ServerStopResult {
        request_id: &'a str,
        accepted: bool,
    },

    DeviceFound {
        name: &'a str,
        address: &'a str,
        peer_id: &'a str,
        receiver_available: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        pairing_available: Option<bool>,
    },

    /// What the QR code for pairing contains.
    Invitation {
        code: Option<String>,
        addresses: &'a [std::net::Ipv4Addr],
    },

    DiscoveryCompleted {
        device_count: usize,
    },

    SessionStarted {
        session_id: u64,
        direction: Direction,
        file_count: usize,
        peer: &'a str,
    },

    SessionFinished {
        session_id: u64,
        cancelled: bool,
        paused: bool,
    },

    /// Several files wait for one answer before any of them starts.
    SessionAwaitingReceiver {
        session_id: u64,
        awaiting: bool,
    },

    /// The receiver has accepted some of the offered files. The others are not sent.
    FilesSelected {
        session_id: u64,
        offered_files: usize,
        offered_bytes: u64,
        accepted_files: usize,
        accepted_bytes: u64,
        /// The files that are left out.
        skipped: &'a [OfferedFile<'a>],
    },

    TransferAwaitingReceiver {
        transfer: &'a TransferInfo,
    },

    TransferStarted {
        transfer: &'a TransferInfo,
        offset: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        files_done: Option<u32>,
        /// The part of the offset that comes from an earlier version of a folder.
        #[serde(skip_serializing_if = "Option::is_none")]
        reused_bytes: Option<u64>,
    },

    /// A long step in which no file data crosses the network. The total is zero if
    /// this device does not know it.
    TransferPhase {
        transfer: &'a TransferInfo,
        phase: &'a str,
        done_bytes: u64,
        total_bytes: u64,
    },

    FolderCompared {
        transfer: &'a TransferInfo,
        summary: FolderComparison,
    },

    TransferProgress {
        transfer: &'a TransferInfo,
        transferred_bytes: u64,
        percentage: f64,
        speed_bps: f64,
        eta_seconds: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        files_done: Option<u32>,
    },

    TransferCompleted {
        transfer: &'a TransferInfo,
        // A folder has a digest for every file instead.
        sha256: Option<&'a str>,
        /// The directory in which a received file or folder was saved.
        #[serde(skip_serializing_if = "Option::is_none")]
        location: Option<&'a str>,
    },

    TransferFailed {
        transfer: &'a TransferInfo,
        message: &'a str,
    },

    TransferInterrupted {
        transfer: &'a TransferInfo,
        message: &'a str,
    },

    TransferCancelled {
        transfer: &'a TransferInfo,
    },

    /// The sender has stopped the transfer in order to resume it later.
    TransferPaused {
        transfer: &'a TransferInfo,
    },

    /// How long the steps of a transfer took. The event that ends it follows.
    TransferSteps {
        transfer: &'a TransferInfo,
        steps: &'a crate::diagnostics::StepTimes,
    },

    TransferDiagnostics {
        transfer: &'a TransferInfo,
        prepare: &'a crate::diagnostics::PhaseReport,
        copy: &'a crate::diagnostics::PhaseReport,
        finish: &'a crate::diagnostics::PhaseReport,
        #[serde(skip_serializing_if = "Option::is_none")]
        tcp: Option<&'a crate::tcp_info::TcpInfo>,
    },

    Error {
        context: &'a str,
        message: &'a str,
    },

    IncomingRequest {
        request_id: u64,
        session_id: u64,
        peer_id: &'a str,
        filename: &'a str,
        total_bytes: u64,
        receive_directory: &'a str,
        resuming: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        folder: Option<FolderOffer<'a>>,
        /// Only if there are several files.
        #[serde(skip_serializing_if = "Option::is_none")]
        files: Option<&'a [OfferedFile<'a>]>,
        /// Whether the user can accept some of the files.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        selectable: bool,
        /// Files that cannot be saved, because the directory has these names.
        taken_names: &'a [&'a str],
        /// The subfolder of each file, if the user wants one for every type of file.
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        subfolders: &'a [&'a str],
    },

    /// A paired device asks for a speed test. The app decides like about a transfer.
    LinkRequest {
        request_id: u64,
        session_id: u64,
        peer_id: &'a str,
        seconds: u64,
        max_bytes: u64,
    },

    /// Everything known about a connection check that this device has started. Each event
    /// replaces the one before.
    LinkReport {
        report: &'a crate::link::Report,
    },

    /// A paired device runs a speed test with this one.
    LinkServing {
        session_id: u64,
        peer_id: &'a str,
        active: bool,
    },

    /// A message about files that one of the two users asks for. The app answers it like a
    /// request, without waiting for the user.
    FileRequest {
        request_id: u64,
        peer_id: &'a str,
        message: &'a crate::file_requests::Message,
    },

    /// What became of a message that this device has sent.
    FileRequestAnswer {
        id: &'a str,
        status: crate::file_requests::Answer,
    },

    LocalTest {
        report: &'a crate::local_test::Report,
    },

    IntegrityProgress {
        done_bytes: u64,
        total_bytes: u64,
    },

    IntegrityResult {
        report: &'a crate::integrity::Report,
    },

    RequestClosed {
        request_id: u64,
        decision: &'a str,
    },

    ResumeEntry {
        metadata: &'a crate::resume_store::Metadata,
        source_available: bool,
    },
}

pub fn emit(event: Event<'_>) {
    if host::report(&event) {
        return;
    }
    match serde_json::to_string(&event) {
        Ok(json) => {
            let stdout = io::stdout();
            let mut output = stdout.lock();

            let _ = writeln!(output, "{}", json);
            let _ = output.flush();
        }

        Err(error) => {
            eprintln!("Event serialization error: {}", error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn resolved_windows_paths_lose_their_prefix() {
        for (path, expected) in [
            (r"\\?\C:\Users\Zażółć", r"C:\Users\Zażółć"),
            (r"\\?\UNC\server\share\in", r"\\server\share\in"),
            (r"\\?\Volume{1}\in", r"\\?\Volume{1}\in"),
            (r"D:\in", r"D:\in"),
        ] {
            assert_eq!(plain_path(Path::new(path)).unwrap(), expected);
        }
    }
}
