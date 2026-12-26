export type BackendStatus = "starting" | "connected" | "reconnecting" | "disconnected" | "error";

export interface Job {
  id: string;
  kind: "server" | "send" | "discover";
  status: "starting" | "running" | "stopping" | "stopped" | "completed" | "failed" | "cancelled" | "paused";
  ready: boolean;
  filename: string | null;
  address: string | null;
  peer_id: string | null;
  operation_id: string | null;
  error: string | null;
}

export interface Device {
  name: string;
  address: string;
  peer_id: string;
  last_seen?: string | null;
  receiver_available: boolean;
  pairing_available?: boolean | null;
}

export interface Peer {
  name: string;
  fingerprint: string;
  pairing_unconfirmed?: boolean;
}

export interface IdentityPreview extends Peer {
  id: number;
}

export type Priority = "high" | "normal" | "low";

/** What the user has chosen for a paired device, and what is known about it. */
export interface DeviceProfile {
  fingerprint: string;
  alias: string | null;
  favorite: boolean;
  receive_directory: string | null;
  /** “none” follows the settings, and “off” means no subfolders. */
  organize: "off" | Organize;
  auto_accept: boolean;
  auto_accept_limit: number | null;
  priority: Priority;
  address: string | null;
  last_seen: string | null;
  paired_at: string | null;
  /** Whether the device supports Smart Folder Update, if that is known. */
  folder_updates: boolean | null;
  /** Whether the device can run speed tests with this one. */
  link_tests: "ask" | "always" | "never";
}

/** Subfolders for received files. */
export type Organize = "none" | "day" | "month" | "device" | "type" | "device_day" | "device_day_type";

export type ProfileChanges = Partial<Pick<DeviceProfile, "alias" | "favorite" | "receive_directory"
  | "organize" | "auto_accept" | "auto_accept_limit" | "priority" | "link_tests">>;

export interface DeviceGroup {
  id: string;
  name: string;
  members: string[];
}

export interface GroupRequest {
  /** Missing for a new group. */
  id: string | null;
  name: string;
  members: string[];
}

/** The latest attempt to reach a device by its address. */
export interface DirectConnection {
  id: string;
  address: string;
  status: "connecting" | "paired" | "unknown" | "mismatch" | "unavailable" | "older" | "self" | "cancelled";
  message: string | null;
  fingerprint: string | null;
  name: string | null;
  /** The complete address for a pairing request. */
  endpoint: string | null;
  expected: string | null;
}

export interface AutoAccepted {
  id: string;
  peer_id: string;
  filename: string;
  total_bytes: number;
  receive_directory: string;
  accepted_at: string;
}

export interface Settings {
  device_name: string;
  receive_directory: string;
  max_outgoing_sessions: number;
  automatic_discovery: boolean;
  incoming_pairing: boolean;
  incoming_transfers: boolean;
  notifications: boolean;
  minimize_to_tray: boolean;
  /** Limits in MiB/s for all transfers together. Null stands for unlimited. */
  send_limit: number | null;
  receive_limit: number | null;
  organize: Organize;
}

export type NotificationPermission = "allowed" | "blocked" | "unavailable";

export type PairingAction = "accept" | "decline" | "submit" | "confirm" | "cancel";
export type PairingPhase = "connecting" | "waiting" | "request" | "code" | "verifying"
  | "waiting_confirmation" | "confirm" | "finalizing";
export type PairingOutcome = "success" | "rejected" | "cancelled" | "expired" | "incorrect_code"
  | "busy" | "connection_failed" | "verification_failed" | "storage_failed" | "unconfirmed";

type PairingPeer = { id: string; name: string; fingerprint: string };

/** What the QR code of this computer contains. */
export interface PairingInvitation { code: string; name: string; addresses: string[] }

export type PairingSession = PairingPeer & {
  role: "initiator" | "receiver";
  phase: PairingPhase;
  expires_at: string;
  remaining: number;
  incorrect: boolean;
};

export interface PairingState {
  sessions: PairingSession[];
  results: (PairingPeer & { phase: PairingOutcome })[];
  listener_error: string | null;
}

export type ReceiverStatus = "starting" | "listening" | "stopping" | "disabled" | "retrying" | "failed";

export interface ReceiverState {
  status: ReceiverStatus;
  error: string | null;
}

export interface Transfer {
  id: string;
  session_id: string | null;
  resume_key: string | null;
  filename: string;
  direction: "send" | "receive";
  peer: string;
  peer_id: string | null;
  total_bytes: number;
  transferred_bytes: number;
  percentage: number;
  speed_bps: number;
  eta_seconds: number | null;
  status: "active" | "completed" | "failed" | "interrupted" | "cancelled" | "paused";
  started_at: string;
  finished_at: string | null;
  error: string | null;
  awaiting_receiver: boolean;
  /** Only folders have these counts. */
  file_count: number | null;
  files_done: number | null;
  /** The directory of a completely received file or folder. */
  location: string | null;
  /** The file or folder that was sent. */
  source: string | null;
  operation_id: string | null;
  /** How a folder is sent unless it is an ordinary transfer. */
  mode: "update" | null;
  phase: TransferPhase | null;
  update_summary: UpdateSummary | null;
  /** Contents that crossed the network, and those copied from an earlier version. */
  network_bytes: number | null;
  reused_bytes: number | null;
  active_seconds: number | null;
  peak_bps: number | null;
  auto_accepted: boolean;
  /** How long each stage took. Missing before the end and for transfers from older versions. */
  steps: Steps | null;
  /** How long the transfer waited in the queue. */
  queued_seconds: number | null;
  /** Set if the receiver has accepted only some of the files. */
  selection: Selected | null;
  exclusions: Rules | null;
}

/** Stages that follow each other, in milliseconds. A stage that did not occur is missing. */
export interface Steps {
  scan_ms?: number | null;
  prepare_ms?: number | null;
  hash_ms?: number | null;
  wait_ms?: number | null;
  compare_ms?: number | null;
  transfer_ms?: number | null;
  verify_ms?: number | null;
  total_ms: number;
  during?: Activity;
}

/** What happened at the same time while the contents were transferred. These times overlap. */
export interface Activity {
  network_ms?: number | null;
  limit_ms?: number | null;
  read_ms?: number | null;
  write_ms?: number | null;
  hash_ms?: number | null;
}

export interface Selected {
  offered_files: number;
  offered_bytes: number;
  accepted_files: number;
  accepted_bytes: number;
}

/** A set of files of which the receiver wanted only a part. */
export interface PartialAcceptance extends Selected {
  id: string;
  direction: Transfer["direction"];
  peer_id: string | null;
  skipped: string[];
  selected_at: string;
}

/** What a folder transfer leaves out. */
export interface Rules {
  directories: string[];
  files: string[];
  extensions: string[];
  /** Paths below the folder with `*`, `?` and `**`. */
  patterns: string[];
}

/** A step of a transfer that does not send data. */
export interface TransferPhase {
  name: "hashing" | "analysing" | "copying" | "verifying";
  done_bytes: number;
  total_bytes: number;
}

/** How an offered folder compares with the earlier version that the receiver has. */
export interface UpdateSummary {
  based: boolean;
  identical_files: number;
  identical_bytes: number;
  needed_files: number;
  needed_bytes: number;
  /** Only the receiver knows these. */
  new_files: number | null;
  changed_files: number | null;
}

export interface TransferSession {
  id: string;
  job_id: string;
  direction: Transfer["direction"];
  file_count: number;
  peer: string;
  cancel_requested: boolean;
  pause_requested: boolean;
  can_pause: boolean;
  /** The receiver decides about all files of the session at once. */
  awaiting_receiver: boolean;
}

/** An outgoing transfer that has not started, or files that a paused session left. */
export interface QueuedTransfer {
  id: string;
  state: "queued" | "paused";
  kind: "files" | "folder" | "resume";
  /** Counts only the transfers that start by themselves. */
  position: number | null;
  waiting: "session" | "device" | "busy" | "connection" | "earlier" | null;
  filename: string;
  file_count: number | null;
  /** Missing until the device has been found. */
  address: string | null;
  peer_id: string;
  peer_name: string | null;
  /** The saved transfer that this one resumes or was paused with. */
  resume_key: string | null;
  priority: Priority;
  mode: "update" | null;
  operation_id: string | null;
  can_move_up: boolean;
  can_move_down: boolean;
}

/** One selection that was sent to several devices. */
export interface Operation {
  id: string;
  created_at: string;
  label: string;
  items: number;
  recipients: string[];
  update: boolean;
  parts: OperationPart[];
}

/** A transfer to one of the devices. Its ID is the ID of the queue entry and the job. */
export interface OperationPart {
  id: string;
  peer_id: string;
  kind: QueuedTransfer["kind"];
  mode: "update" | null;
  filename: string;
  status: "queued" | "paused" | "active" | "completed" | "failed" | "interrupted" | "cancelled";
  error: string | null;
  /** How many files the receiver did not want. */
  skipped: number;
}

export interface ResumeEntry {
  id: string;
  filename: string;
  peer_id: string;
  direction: Transfer["direction"];
  total_bytes: number;
  offset: number;
  busy: boolean;
  source_available: boolean;
  awaiting_receipt: boolean;
  file_count: number | null;
  files_done: number | null;
}

export interface CancelReceipt {
  status: "submitted" | "cancelled";
}

export interface IncomingRequest {
  id: string;
  session_id: string | null;
  peer_id: string;
  filename: string;
  total_bytes: number;
  /** While preparing, the rules of the device are being applied. */
  status: "preparing" | "pending" | "responded";
  receive_directory: string | null;
  resuming: boolean;
  file_count: number | null;
  /** Differs from the filename of a folder if that name is already taken. */
  saved_name: string | null;
  /** Several files that need only one decision. */
  files: OfferedFile[] | null;
  /** The user can accept some of the files. */
  selectable: boolean;
  /** The subfolder of every file if they are sorted by type. */
  subfolders: string[];
  /** Existing files, which the transfer will not replace. */
  taken_names: string[];
  /** The user can choose an earlier version of the folder. */
  update: boolean;
  /** Why a rule of the device did not apply. */
  notice: string | null;
}

/** A received folder that a Smart Folder Update can be based on. */
export interface FolderVersion {
  path: string;
  total_bytes: number;
  file_count: number | null;
  received_at: string | null;
}

export interface OfferedFile {
  name: string;
  bytes: number;
}

export interface RequestResult {
  id: string;
  filename: string;
  decision: "rejected" | "expired" | "interrupted" | "cancelled";
}

export interface SelectedFile {
  id: string;
  path: string;
  name: string;
  bytes: number | null;
  error: string | null;
  folder: SelectedFolder | null;
}

export interface SelectedFolder {
  files: number;
  skipped: number;
  /** The first skipped entries. */
  skipped_paths: string[];
  /** What the exclusion rules leave out. */
  excluded: Excluded | null;
}

export interface Excluded {
  files: number;
  bytes: number;
  /** Large folders are not counted to the end. */
  complete: boolean;
  rules: { rule: string; files: number; bytes: number }[];
}

export interface SendRequest {
  recipients: string[];
  files: string[];
  folders: string[];
  /** Without a priority, the profile of each device decides. */
  priority: Priority | null;
  update: boolean;
  exclusions: Rules | null;
}

/** What the user sends for a file request of another device. */
export type RequestedFiles = Pick<SendRequest, "files" | "folders" | "update" | "exclusions">;

/** Connection checks, speed tests and the test of this computer. */
export interface LinkState {
  current: LinkCheck | null;
  results: LinkResult[];
  requests: LinkRequest[];
  /** Speed tests that other devices run with this one. */
  serving: { id: string; peer_id: string }[];
  local: LocalTest | null;
}

export interface LinkCheck {
  peer_id: string;
  test: boolean;
  started_at: string;
  report: LinkReport | null;
}

/** The last check of a device, with its last speed test. */
export interface LinkResult {
  peer_id: string;
  checked_at: string;
  report: LinkReport;
  speed: SpeedTest | null;
  last_contact: string | null;
}

export interface SpeedTest {
  tested_at: string;
  latency: Latency | null;
  upload: Measurement | null;
  download: Measurement | null;
}

export interface LinkReport {
  stage: "connecting" | "connected" | "waiting" | "upload" | "download" | "finished";
  problem: LinkProblem | null;
  address: string | null;
  local_address: string | null;
  connect_ms: number | null;
  negotiated: string | null;
  remote: RemoteDevice | null;
  latency: Latency | null;
  tested: boolean;
  test_seconds: number | null;
  upload: Measurement | null;
  download: Measurement | null;
  current_bps: number | null;
}

export interface LinkProblem {
  code: string;
  message: string;
}

/** What the other device has told about itself. */
export interface RemoteDevice {
  app: string;
  platform: string;
  protocols: string[];
  active_transfers: number;
  transfer_slots: number;
  /** Bytes per second. */
  send_limit: number | null;
  receive_limit: number | null;
}

export interface Latency {
  median_ms: number;
  min_ms: number;
  max_ms: number;
  jitter_ms: number;
  samples: number;
}

/** One direction of a speed test. */
export interface Measurement {
  bytes: number;
  ms: number;
  average_bps: number;
  peak_bps: number;
  /** In percent. Missing if the test was too short. */
  stability: number | null;
  /** The speed in every quarter of a second. */
  samples: number[];
}

export interface LinkRequest {
  id: string;
  peer_id: string;
  seconds: number;
  max_bytes: number;
  expires_at: string;
}

export interface LocalTest {
  active: boolean;
  report: LocalReport | null;
  error: string | null;
  finished_at: string | null;
}

export interface LocalReport {
  stage: "writing" | "reading" | "hashing" | "finished";
  test_bytes: number;
  write_bps: number | null;
  read_bps: number | null;
  /** The system may have answered from its memory. */
  read_cached: boolean;
  hash_bps: number | null;
  free_bytes: number | null;
}

/** A paired device asks for files, or this one has asked. It never names any files. */
export interface FileRequest {
  id: string;
  direction: "incoming" | "outgoing";
  peer_id: string;
  text: string;
  created_at: string;
  expires_at: string;
  status: "sending" | "waiting" | "pending" | "accepted" | "declined" | "cancelled" | "withdrawn" | "expired" | "failed";
  error: string | null;
}

/** The comparison of a received transfer with its saved digests. */
export interface IntegrityCheck {
  transfer_id: string;
  filename: string;
  active: boolean;
  done_bytes: number;
  total_bytes: number;
  report: IntegrityReport | null;
  error: string | null;
}

export interface IntegrityReport {
  outcome: "verified" | "modified" | "missing" | "unable";
  reason: string | null;
  matching: number;
  modified: number;
  missing: number;
  unreadable: number;
  /** Missing if they could not be counted. */
  extra: number | null;
  checked_bytes: number;
  /** The first names of each kind. */
  modified_names: string[];
  missing_names: string[];
  extra_names: string[];
}

export type Preset =
  | { id: string; kind: "exclusions"; name: string; content: Rules }
  | { id: string; kind: "transfer"; name: string; content: TransferPreset };

export interface TransferPreset {
  recipients: string[];
  files: string[];
  folders: string[];
  update: boolean;
  priority: Priority | null;
  exclusions: Rules | null;
}

export type PresetRequest = { id: string | null; name: string } & (
  | { kind: "exclusions"; content: Rules }
  | { kind: "transfer"; content: TransferPreset }
);

export interface SendReceipt {
  job_id: string;
  operation_id: string | null;
  status: "accepted";
}

export interface Snapshot {
  jobs: Job[];
  devices: Device[];
  pairing: PairingState;
  receiver: ReceiverState;
  trust_revision: number;
  history_revision: number;
  transfers: Transfer[];
  sessions: TransferSession[];
  queue: QueuedTransfer[];
  operations: Operation[];
  connection: DirectConnection | null;
  auto_accepted: AutoAccepted[];
  device_profiles: DeviceProfile[];
  device_groups: DeviceGroup[];
  resume_entries: ResumeEntry[];
  resume_error: string | null;
  settings: Settings;
  pending_requests: IncomingRequest[];
  request_results: RequestResult[];
  selections: PartialAcceptance[];
  link: LinkState;
  file_requests: FileRequest[];
  integrity: IntegrityCheck | null;
  presets: Preset[];
}

export interface BackendView {
  revision: number;
  connection: number;
  status: BackendStatus;
  message: string | null;
  snapshot: Snapshot | null;
}

export interface HistoryItem extends Transfer {
  peer_name: string | null;
  sha256: string | null;
  /** How often the transfer was started. */
  attempts: number | null;
  average_bps: number | null;
  /** The result of the last comparison with the saved digests. */
  integrity: (Pick<IntegrityReport, "outcome" | "reason"> & { checked_at: string }) | null;
}

/** Which entries the history lists or exports. Dates are local days. */
export interface HistoryFilter {
  search: string;
  direction: Transfer["direction"] | null;
  status: Transfer["status"] | null;
  /** The ID of a device from the list of devices in the history. */
  peer: string | null;
  mode: "file" | "folder" | "update" | null;
  first: string | null;
  last: string | null;
}

export interface HistoryPage {
  limit: number;
  offset: number;
  sort: "date" | "size" | "name" | "device" | "duration";
  order: "asc" | "desc";
}

export interface HistoryDevice {
  id: string;
  peer_id: string | null;
  name: string;
}

/** What is left of the file or folder that a history entry sent. */
export interface HistorySource {
  path: string | null;
  is_folder: boolean;
  available: boolean;
  /** Missing if a change cannot be ruled out. */
  changed: boolean | null;
  peer_id: string | null;
  total_bytes: number;
  mode: "update" | null;
  exclusions: Rules | null;
}

export type StatisticsRange = "today" | "week" | "month" | "all" | "custom";

export interface StatisticsQuery {
  range: StatisticsRange;
  first: string | null;
  last: string | null;
}

export interface StatisticsPeriod {
  period: string;
  sent: number;
  received: number;
  completed: number;
  failed: number;
  cancelled: number;
}

export interface StatisticsDevice {
  id: string;
  peer_id: string | null;
  name: string;
  last_activity: string | null;
  sent: number;
  received: number;
  transfers: number;
  average_bps: number | null;
}

export interface Statistics {
  totals: {
    sent: number;
    received: number;
    completed: number;
    failed: number;
    cancelled: number;
    average_bps: number | null;
    peak_bps: number | null;
    files_sent: number;
    folders_sent: number;
    network_sent: number;
    network_received: number;
    reused_bytes: number;
    /** Transfers from versions that did not record all of these values. */
    unmeasured: number;
  };
  series: StatisticsPeriod[];
  devices: StatisticsDevice[];
  bucket: "hour" | "day" | "month";
  first: string | null;
  last: string | null;
}

export interface SettingsResult {
  settings: Settings;
}

export interface History {
  items: HistoryItem[];
  total: number;
  limit: number;
  offset: number;
}

export const receiverStatusLabels: Record<ReceiverStatus, string> = {
  starting: "Starting",
  listening: "Ready",
  stopping: "Finishing active transfers",
  disabled: "Turned off",
  retrying: "Restarting after an error",
  failed: "Unavailable",
};

export const backendStatusLabels: Record<BackendStatus, string> = {
  starting: "Starting",
  connected: "Connected",
  reconnecting: "Reconnecting",
  disconnected: "Disconnected",
  error: "Error",
};
