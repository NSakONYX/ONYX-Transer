use serde::Serialize;

use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Serialize)]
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
    },

    TransferAwaitingReceiver {
        transfer: &'a TransferInfo,
    },

    TransferStarted {
        transfer: &'a TransferInfo,
        offset: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        files_done: Option<u32>,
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
        receive_directory: &'a std::path::Path,
        resuming: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        folder: Option<FolderOffer<'a>>,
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
