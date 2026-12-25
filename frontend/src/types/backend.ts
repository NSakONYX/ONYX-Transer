export type BackendStatus = "starting" | "connected" | "reconnecting" | "disconnected" | "error";

export interface Job {
  id: string;
  kind: "server" | "send" | "discover";
  status: "starting" | "running" | "stopping" | "stopped" | "completed" | "failed" | "cancelled" | "paused";
  ready: boolean;
  filename: string | null;
  address: string | null;
  peer_id: string | null;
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

export interface Destination {
  fingerprint: string;
  address?: string;
}

export interface Settings {
  device_name: string;
  receive_directory: string;
  max_outgoing_sessions: number;
  automatic_discovery: boolean;
  incoming_pairing: boolean;
  incoming_transfers: boolean;
  notifications: boolean;
  /** Limits in MiB/s for all transfers together. Null stands for unlimited. */
  send_limit: number | null;
  receive_limit: number | null;
}

export type NotificationPermission = "allowed" | "blocked" | "unavailable";

export type PairingAction = "accept" | "decline" | "submit" | "confirm" | "cancel";
export type PairingPhase = "connecting" | "waiting" | "request" | "code" | "verifying"
  | "waiting_confirmation" | "confirm" | "finalizing";
export type PairingOutcome = "success" | "rejected" | "cancelled" | "expired" | "incorrect_code"
  | "busy" | "connection_failed" | "verification_failed" | "storage_failed" | "unconfirmed";

type PairingPeer = { id: string; name: string; fingerprint: string };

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
  waiting: "session" | "device" | null;
  filename: string;
  file_count: number | null;
  address: string;
  peer_id: string;
  peer_name: string | null;
  /** The saved transfer that this one resumes or was paused with. */
  resume_key: string | null;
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
  status: "pending" | "responded";
  receive_directory: string | null;
  resuming: boolean;
  file_count: number | null;
  /** Differs from the filename of a folder if that name is already taken. */
  saved_name: string | null;
  /** Several files that need only one decision. */
  files: OfferedFile[] | null;
  /** Existing files, which the transfer will not replace. */
  taken_names: string[];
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
}

export interface SendRequest {
  address: string;
  peer_id: string;
  files: string[];
  folders: string[];
}

export interface SendReceipt {
  job_id: string;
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
  resume_entries: ResumeEntry[];
  resume_error: string | null;
  settings: Settings;
  pending_requests: IncomingRequest[];
  request_results: RequestResult[];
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
}

export interface HistoryQuery {
  limit: number;
  offset: number;
  search: string;
  direction: Transfer["direction"] | null;
  status: Transfer["status"] | null;
  order: "asc" | "desc";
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
