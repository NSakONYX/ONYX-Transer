export type BackendStatus = "starting" | "connected" | "reconnecting" | "disconnected" | "error";

export interface Job {
  id: string;
  kind: "server" | "send" | "discover";
  status: "starting" | "running" | "stopping" | "stopped" | "completed" | "failed";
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
}

export interface Peer {
  name: string;
  fingerprint: string;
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
}

export interface Transfer {
  id: string;
  filename: string;
  direction: "send" | "receive";
  peer: string;
  peer_id: string | null;
  total_bytes: number;
  transferred_bytes: number;
  percentage: number;
  speed_bps: number;
  eta_seconds: number | null;
  status: "active" | "completed" | "failed" | "interrupted";
  started_at: string;
  finished_at: string | null;
  error: string | null;
  awaiting_receiver: boolean;
}

export interface IncomingRequest {
  id: string;
  peer_id: string;
  filename: string;
  total_bytes: number;
  status: "pending" | "responded";
  receive_directory: string | null;
}

export interface RequestResult {
  id: string;
  filename: string;
  decision: "rejected" | "expired" | "interrupted";
}

export interface SelectedFile {
  id: string;
  path: string;
  name: string;
  bytes: number | null;
  error: string | null;
}

export interface SendRequest {
  address: string;
  peer_id: string;
  files: string[];
}

export interface SendReceipt {
  job_id: string;
  status: "accepted";
}

export interface Snapshot {
  jobs: Job[];
  devices: Device[];
  trust_revision: number;
  history_revision: number;
  transfers: Transfer[];
  settings: Settings;
  server_restart_required: boolean;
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
  server_restart_required: boolean;
}

export interface History {
  items: HistoryItem[];
  total: number;
  limit: number;
  offset: number;
}

export const backendStatusLabels: Record<BackendStatus, string> = {
  starting: "Starting",
  connected: "Connected",
  reconnecting: "Reconnecting",
  disconnected: "Disconnected",
  error: "Error",
};
