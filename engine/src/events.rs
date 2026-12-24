use serde::Serialize;

use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TRANSFER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Debug, Serialize)]
pub struct TransferInfo {
    pub id: u64,
    pub filename: String,
    pub total_bytes: u64,
    pub direction: Direction,
    pub peer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<String>,
}

impl TransferInfo {
    pub fn new(
        filename: &str,
        total_bytes: u64,
        direction: Direction,
        peer: &str,
    ) -> Self {
        Self {
            id: NEXT_TRANSFER_ID.fetch_add(
                1,
                Ordering::Relaxed,
            ),
            filename: filename.to_string(),
            total_bytes,
            direction,
            peer: peer.to_string(),
            peer_id: None,
        }
    }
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
    },

    DiscoveryCompleted {
        device_count: usize,
    },

    TransferAwaitingReceiver {
        transfer: &'a TransferInfo,
    },

    TransferStarted {
        transfer: &'a TransferInfo,
    },

    TransferProgress {
        transfer: &'a TransferInfo,
        transferred_bytes: u64,
        percentage: f64,
        speed_bps: f64,
        eta_seconds: Option<f64>,
    },

    TransferCompleted {
        transfer: &'a TransferInfo,
        sha256: &'a str,
    },

    TransferFailed {
        transfer: &'a TransferInfo,
        message: &'a str,
    },

    Error {
        context: &'a str,
        message: &'a str,
    },

    IncomingRequest {
        request_id: u64,
        peer_id: &'a str,
        filename: &'a str,
        total_bytes: u64,
    },

    RequestClosed {
        request_id: u64,
        decision: &'a str,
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
