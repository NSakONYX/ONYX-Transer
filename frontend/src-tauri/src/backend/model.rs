use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
    pub operations: Vec<Operation>,
    pub connection: Option<DirectConnection>,
    #[serde(default)]
    pub auto_accepted: Vec<AutoAccepted>,
    #[serde(default)]
    pub device_profiles: Vec<DeviceProfile>,
    #[serde(default)]
    pub device_groups: Vec<DeviceGroup>,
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
    pub operation_id: Option<String>,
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
    #[serde(default)]
    pub minimize_to_tray: bool,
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

/// What the user has chosen for a paired device, and what is known about it.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct DeviceProfile {
    pub fingerprint: String,
    pub alias: Option<String>,
    pub favorite: bool,
    pub receive_directory: Option<String>,
    pub organize: Organize,
    pub auto_accept: bool,
    pub auto_accept_limit: Option<u64>,
    pub priority: Priority,
    pub address: Option<String>,
    pub last_seen: Option<String>,
    pub paired_at: Option<String>,
    /// Whether the device supports Smart Folder Update, if that is known.
    pub folder_updates: Option<bool>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Organize {
    None,
    Day,
    Month,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    High,
    Normal,
    Low,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct DeviceGroup {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Deserialize)]
pub struct GroupRequest {
    pub id: Option<String>,
    pub name: String,
    pub members: Vec<String>,
}

/// The latest attempt to reach a device by its address.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct DirectConnection {
    pub id: String,
    pub address: String,
    pub status: DirectStatus,
    pub message: Option<String>,
    pub fingerprint: Option<String>,
    pub name: Option<String>,
    pub endpoint: Option<String>,
    pub expected: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectStatus {
    Connecting,
    Paired,
    Unknown,
    Mismatch,
    Unavailable,
    Older,
    #[serde(rename = "self")]
    ThisDevice,
    Cancelled,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct AutoAccepted {
    pub id: String,
    pub peer_id: String,
    pub filename: String,
    pub total_bytes: u64,
    pub receive_directory: String,
    pub accepted_at: String,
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
    /// The file or folder that was sent.
    pub source: Option<String>,
    pub operation_id: Option<String>,
    pub mode: Option<FolderMode>,
    pub phase: Option<TransferPhase>,
    pub update_summary: Option<UpdateSummary>,
    /// Contents that crossed the network, and those copied from an earlier version.
    pub network_bytes: Option<u64>,
    pub reused_bytes: Option<u64>,
    pub active_seconds: Option<f64>,
    pub peak_bps: Option<f64>,
    #[serde(default)]
    pub auto_accepted: bool,
}

/// How a folder is sent unless it is an ordinary transfer.
#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderMode {
    Update,
}

/// A step of a folder transfer that does not send data.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct TransferPhase {
    pub name: PhaseName,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseName {
    Analysing,
    Copying,
    Verifying,
}

/// How an offered folder compares with the earlier version that the receiver has.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct UpdateSummary {
    pub based: bool,
    pub identical_files: u32,
    pub identical_bytes: u64,
    pub needed_files: u32,
    pub needed_bytes: u64,
    /// Only the receiver knows these.
    pub new_files: Option<u32>,
    pub changed_files: Option<u32>,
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
    /// Missing until the device has been found.
    pub address: Option<String>,
    pub peer_id: String,
    pub peer_name: Option<String>,
    pub resume_key: Option<String>,
    #[serde(default = "normal")]
    pub priority: Priority,
    pub mode: Option<FolderMode>,
    pub operation_id: Option<String>,
    #[serde(default)]
    pub can_move_up: bool,
    #[serde(default)]
    pub can_move_down: bool,
}

fn normal() -> Priority {
    Priority::Normal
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
    /// The limit of parallel sessions is reached.
    Session,
    /// The device is not available.
    Device,
    /// The device has too many transfers at the moment.
    Busy,
    /// The device could not be reached and is tried again soon.
    Connection,
    /// Other transfers come first.
    Earlier,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueDirection {
    Up,
    Down,
    First,
}

/// One selection that was sent to several devices.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Operation {
    pub id: String,
    pub created_at: String,
    pub label: String,
    pub items: u32,
    pub recipients: Vec<String>,
    pub update: bool,
    pub parts: Vec<OperationPart>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct OperationPart {
    pub id: String,
    pub peer_id: String,
    pub kind: QueueKind,
    pub mode: Option<FolderMode>,
    pub filename: String,
    pub status: PartStatus,
    pub error: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PartStatus {
    Queued,
    Paused,
    Active,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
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
    /// The user can choose an earlier version of the folder.
    #[serde(default)]
    pub update: bool,
    /// Why a rule of the device did not apply.
    pub notice: Option<String>,
}

/// A received folder that a Smart Folder Update can be based on.
#[derive(Deserialize, Serialize)]
pub struct FolderVersion {
    pub path: String,
    pub total_bytes: u64,
    pub file_count: Option<u32>,
    pub received_at: Option<String>,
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
    pub recipients: Vec<String>,
    pub files: Vec<String>,
    pub folders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    pub update: bool,
}

#[derive(Deserialize, Serialize)]
pub struct SendReceipt {
    pub job_id: String,
    pub operation_id: Option<String>,
    pub status: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// The rules of the device are being applied.
    Preparing,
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
    /// How often the transfer was started. Resumed attempts are not listed twice.
    pub attempts: Option<u32>,
    pub average_bps: Option<f64>,
}

/// Which entries the history lists or exports. Dates are local days.
#[derive(Deserialize, Serialize)]
pub struct HistoryFilter {
    pub search: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TransferStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<HistoryMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct HistoryPage {
    pub limit: u32,
    pub offset: u64,
    pub sort: HistorySort,
    pub order: HistoryOrder,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    File,
    Folder,
    Update,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySort {
    Date,
    Size,
    Name,
    Device,
    Duration,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOrder {
    Asc,
    Desc,
}

#[derive(Deserialize, Serialize)]
pub struct HistoryDevice {
    pub id: String,
    pub peer_id: Option<String>,
    pub name: String,
}

/// What is left of the file or folder that a history entry sent.
#[derive(Deserialize, Serialize)]
pub struct HistorySource {
    pub path: Option<String>,
    pub is_folder: bool,
    pub available: bool,
    /// Missing if a change cannot be ruled out.
    pub changed: Option<bool>,
    pub peer_id: Option<String>,
    pub total_bytes: u64,
    pub mode: Option<FolderMode>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Csv,
    Json,
}

#[derive(Deserialize, Serialize)]
pub struct StatisticsQuery {
    pub range: StatisticsRange,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatisticsRange {
    Today,
    Week,
    Month,
    All,
    Custom,
}

#[derive(Deserialize, Serialize)]
pub struct Statistics {
    pub totals: StatisticsTotals,
    pub series: Vec<StatisticsPeriod>,
    pub devices: Vec<StatisticsDevice>,
    pub bucket: String,
    pub first: Option<String>,
    pub last: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct StatisticsTotals {
    pub sent: u64,
    pub received: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub average_bps: Option<f64>,
    pub peak_bps: Option<f64>,
    pub files_sent: u64,
    pub folders_sent: u64,
    pub network_sent: u64,
    pub network_received: u64,
    pub reused_bytes: u64,
    /// Transfers from versions that did not record all of these values.
    pub unmeasured: u64,
}

#[derive(Deserialize, Serialize)]
pub struct StatisticsPeriod {
    pub period: String,
    pub sent: u64,
    pub received: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
}

#[derive(Deserialize, Serialize)]
pub struct StatisticsDevice {
    pub id: String,
    pub peer_id: Option<String>,
    pub name: String,
    pub last_activity: Option<String>,
    pub sent: u64,
    pub received: u64,
    pub transfers: u64,
    pub average_bps: Option<f64>,
}

/// Changed fields of a profile. The backend validates them, and a null resets a field.
pub type ProfileChanges = Map<String, Value>;

#[derive(Deserialize, Serialize)]
pub struct SettingsResult {
    pub settings: Settings,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum StateEvent {
    StateUpdated { data: Snapshot },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_state_with_every_kind_of_entry_is_understood() {
        let (peer, id) = ("a".repeat(64), "b".repeat(32));
        let state = json!({
            "jobs": [], "devices": [],
            "settings": {
                "device_name": "Test", "receive_directory": "/tmp", "max_outgoing_sessions": 4,
                "automatic_discovery": false, "minimize_to_tray": true
            },
            "transfers": [{
                "id": "job:1", "filename": "Project", "direction": "receive", "peer": "10.0.0.2",
                "total_bytes": 9, "transferred_bytes": 3, "percentage": 33.3, "speed_bps": 0.0,
                "status": "active", "started_at": "", "mode": "update",
                "phase": { "name": "copying", "done_bytes": 1, "total_bytes": 3 },
                "update_summary": {
                    "based": true, "identical_files": 1, "identical_bytes": 3,
                    "needed_files": 2, "needed_bytes": 6, "new_files": 1, "changed_files": null
                }
            }],
            "queue": [{
                "id": id, "state": "queued", "kind": "folder", "position": 1, "address": null,
                "waiting": "earlier", "filename": "Project", "peer_id": peer, "priority": "high",
                "mode": "update", "operation_id": id, "can_move_up": false, "can_move_down": true
            }],
            "operations": [{
                "id": id, "created_at": "", "label": "Project", "items": 1, "recipients": [peer],
                "update": true, "parts": [{
                    "id": id, "peer_id": peer, "kind": "folder", "mode": "update",
                    "filename": "Project", "status": "interrupted", "error": "Lost"
                }]
            }],
            "connection": {
                "id": id, "address": "10.0.0.2", "status": "self", "message": "This computer"
            },
            "auto_accepted": [{
                "id": "job:1", "peer_id": peer, "filename": "a", "total_bytes": 1,
                "receive_directory": "/tmp", "accepted_at": ""
            }],
            "device_profiles": [{
                "fingerprint": peer, "favorite": true, "organize": "month", "auto_accept": true,
                "auto_accept_limit": 1_u64 << 40, "priority": "low", "folder_updates": false
            }],
            "device_groups": [{ "id": id, "name": "Office", "members": [peer] }],
            "pending_requests": [{
                "id": "job:2", "peer_id": peer, "filename": "Project", "total_bytes": 9,
                "status": "preparing", "update": true, "notice": "Too large"
            }]
        });
        let snapshot: Snapshot = serde_json::from_value(state.clone()).unwrap();
        let shown = serde_json::to_value(&snapshot).unwrap();
        for field in ["connection", "operations", "device_groups", "auto_accepted"] {
            let (shown, state) = (&shown[field], &state[field]);
            let (shown, state) = if shown.is_array() { (&shown[0], &state[0]) } else { (shown, state) };
            for (key, value) in state.as_object().unwrap() {
                assert_eq!(&shown[key], value, "{field}.{key}");
            }
        }
        assert!(snapshot.settings.minimize_to_tray && snapshot.settings.incoming_transfers);
    }
}
