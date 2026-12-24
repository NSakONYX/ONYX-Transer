export type BackendStatus = "starting" | "connected" | "reconnecting" | "disconnected" | "error";

export interface Job {
  id: string;
  kind: "server" | "send" | "discover";
  status: "starting" | "running" | "stopping" | "stopped" | "completed" | "failed";
  ready: boolean;
}

export interface Device {
  name: string;
  address: string;
  peer_id: string;
}

export interface Peer {
  name: string;
  fingerprint: string;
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
  total_bytes: number;
  transferred_bytes: number;
  percentage: number;
  speed_bps: number;
  eta_seconds: number | null;
  status: "active" | "completed" | "failed" | "interrupted";
  started_at: string;
  finished_at: string | null;
}

export interface IncomingRequest {
  id: string;
  peer_id: string;
  filename: string;
  total_bytes: number;
  status: "pending" | "responded";
}

export interface Snapshot {
  jobs: Job[];
  devices: Device[];
  transfers: Transfer[];
  settings: Settings;
  server_restart_required: boolean;
  pending_requests: IncomingRequest[];
}

export interface BackendView {
  revision: number;
  connection: number;
  status: BackendStatus;
  message: string | null;
  snapshot: Snapshot | null;
}

export interface History {
  items: Transfer[];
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
