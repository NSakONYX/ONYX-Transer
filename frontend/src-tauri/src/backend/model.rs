use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Starting,
    Connected,
    Reconnecting,
    Disconnected,
    Error,
}

#[derive(Clone, Default, Serialize)]
pub struct View {
    pub revision: u64,
    pub connection: u64,
    pub status: Status,
    pub message: Option<&'static str>,
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Snapshot {
    pub jobs: Vec<Job>,
    pub devices: Vec<Device>,
    #[serde(default)]
    pub pairing: PairingState,
    #[serde(default)]
    pub receiver: ReceiverState,
    #[serde(default)]
    pub trust_revision: u64,
    #[serde(default)]
    pub history_revision: u64,
    pub transfers: Vec<Transfer>,
    #[serde(default)]
    pub sessions: Vec<TransferSession>,
    #[serde(default)]
    pub queue: Vec<QueuedTransfer>,
    #[serde(default)]
    pub resume_entries: Vec<ResumeEntry>,
    pub resume_error: Option<String>,
    pub settings: Settings,
    pub pending_requests: Vec<IncomingRequest>,
    #[serde(default)]
    pub request_results: Vec<RequestResult>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    pub status: JobStatus,
    pub ready: bool,
    pub filename: Option<String>,
    pub address: Option<String>,
    pub peer_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Server,
    Send,
    Discover,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Starting,
    Running,
    Stopping,
    Stopped,
    Completed,
    Failed,
    Cancelled,
    Paused,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Settings {
    pub device_name: String,
    pub receive_directory: String,
    pub max_outgoing_sessions: u8,
    pub automatic_discovery: bool,
    #[serde(default = "enabled")]
    pub incoming_pairing: bool,
    #[serde(default = "enabled")]
    pub incoming_transfers: bool,
    #[serde(default = "enabled")]
    pub notifications: bool,
    /// Limits in MiB/s for all transfers together. None stands for unlimited.
    pub send_limit: Option<u16>,
    pub receive_limit: Option<u16>,
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Device {
    pub name: String,
    pub address: String,
    pub peer_id: String,
    pub last_seen: Option<String>,
    pub receiver_available: bool,
    pub pairing_available: Option<bool>,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub struct ReceiverState {
    pub status: ReceiverStatus,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiverStatus {
    #[default]
    Starting,
    Listening,
    Stopping,
    Disabled,
    Retrying,
    Failed,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub struct PairingState {
    pub sessions: Vec<PairingSession>,
    pub results: Vec<PairingSession>,
    pub listener_error: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct PairingSession {
    pub id: String,
    pub role: String,
    pub phase: String,
    pub name: String,
    pub fingerprint: String,
    pub expires_at: String,
    pub remaining: u8,
    pub incorrect: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Peer {
    pub name: String,
    pub fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairing_unconfirmed: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PublicIdentity {
    pub name: String,
    pub fingerprint: String,
    pub certificate_pem: String,
    pub ca_pem: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Transfer {
    pub id: String,
    pub session_id: Option<String>,
    pub resume_key: Option<String>,
    pub filename: String,
    pub direction: Direction,
    pub peer: String,
    pub peer_id: Option<String>,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub percentage: f64,
    pub speed_bps: f64,
    pub eta_seconds: Option<f64>,
    pub status: TransferStatus,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub awaiting_receiver: bool,
    /// Only folders have these counts.
    pub file_count: Option<u32>,
    pub files_done: Option<u32>,
    /// The directory of a completely received file or folder.
    pub location: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Send,
    Receive,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Active,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    Paused,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct TransferSession {
    pub id: String,
    pub job_id: String,
    pub direction: Direction,
    pub file_count: u16,
    pub peer: String,
    pub cancel_requested: bool,
    #[serde(default)]
    pub pause_requested: bool,
    #[serde(default)]
    pub can_pause: bool,
    #[serde(default)]
    pub awaiting_receiver: bool,
}

/// An outgoing transfer that has not started, or files that a paused session left.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct QueuedTransfer {
    pub id: String,
    pub state: QueueState,
    pub kind: QueueKind,
    /// Counts only the transfers that start by themselves.
    pub position: Option<u32>,
    pub waiting: Option<QueueReason>,
    pub filename: String,
    pub file_count: Option<u32>,
    pub address: String,
    pub peer_id: String,
    pub peer_name: Option<String>,
    pub resume_key: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueState {
    Queued,
    Paused,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    Files,
    Folder,
    Resume,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueReason {
    Session,
    Device,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct ResumeEntry {
    pub id: String,
    pub filename: String,
    pub peer_id: String,
    pub direction: Direction,
    pub total_bytes: u64,
    pub offset: u64,
    pub busy: bool,
    pub source_available: bool,
    #[serde(default)]
    pub awaiting_receipt: bool,
    pub file_count: Option<u32>,
    pub files_done: Option<u32>,
}

#[derive(Deserialize, Serialize)]
pub struct CancelReceipt {
    pub status: CancelStatus,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelStatus {
    Submitted,
    Cancelled,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct IncomingRequest {
    pub id: String,
    pub session_id: Option<String>,
    pub peer_id: String,
    pub filename: String,
    pub total_bytes: u64,
    pub status: ApprovalStatus,
    pub receive_directory: Option<String>,
    #[serde(default)]
    pub resuming: bool,
    pub file_count: Option<u32>,
    pub saved_name: Option<String>,
    /// Lists several files that need only one decision.
    pub files: Option<Vec<OfferedFile>>,
    /// Existing files, which the transfer will not replace.
    #[serde(default)]
    pub taken_names: Vec<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct OfferedFile {
    pub name: String,
    pub bytes: u64,
}

#[derive(Deserialize)]
pub struct ReceivedLocation {
    pub filename: String,
    pub location: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct RequestResult {
    pub id: String,
    pub filename: String,
    pub decision: RequestOutcome,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestOutcome {
    Rejected,
    Expired,
    Interrupted,
    Cancelled,
}

#[derive(Deserialize, Serialize)]
pub struct SendRequest {
    pub address: String,
    pub peer_id: String,
    pub files: Vec<String>,
    pub folders: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub struct SendReceipt {
    pub job_id: String,
    pub status: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Responded,
}

#[derive(Deserialize, Serialize)]
pub struct History {
    pub items: Vec<HistoryItem>,
    pub total: u64,
    pub limit: u32,
    pub offset: u64,
}

#[derive(Deserialize, Serialize)]
pub struct HistoryItem {
    #[serde(flatten)]
    pub transfer: Transfer,
    pub peer_name: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct HistoryQuery {
    pub limit: u32,
    pub offset: u64,
    pub search: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TransferStatus>,
    pub order: HistoryOrder,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOrder {
    Asc,
    Desc,
}

#[derive(Deserialize, Serialize)]
pub struct SettingsResult {
    pub settings: Settings,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum StateEvent {
    StateUpdated { data: Snapshot },
}
