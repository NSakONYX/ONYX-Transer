/** The interface of the Rust side. It does all the work, and the page only shows its state. */
import { Channel, invoke } from "@tauri-apps/api/core";

export type Theme = "onyx" | "dark" | "light";
export type SaveTarget = { kind: "downloads" } | { kind: "folder"; uri: string; label: string };

export interface Settings {
  device_name: string;
  theme: Theme;
  save_target: SaveTarget;
  incoming_transfers: boolean;
  incoming_pairing: boolean;
  automatic_discovery: boolean;
  notifications: boolean;
}

export interface Device {
  name: string;
  fingerprint: string;
  paired: boolean;
  online: boolean;
  receiver_available: boolean;
  /** Unknown if the device does not announce it. */
  pairing_available: boolean | null;
  pairing_unconfirmed: boolean;
  address?: string;
}

export interface Connection {
  address: string;
  status: "connecting" | "paired" | "unknown" | "pairing_unavailable" | "own" | "busy" | "unavailable";
  name?: string;
  fingerprint?: string;
}

interface Pairing {
  id: string;
  role: "initiator" | "receiver";
  name: string;
  fingerprint: string;
  expires_at: string;
  /** Attempts to enter the code. */
  remaining: number;
  incorrect: boolean;
}

export interface PairingSession extends Pairing {
  phase: "connecting" | "waiting" | "request" | "code" | "verifying" | "confirm" | "waiting_confirmation" | "finalizing";
}

export type PairingOutcome = "success" | "unconfirmed" | "incorrect_code" | "rejected" | "expired" | "cancelled"
  | "busy" | "verification_failed" | "storage_failed" | "connection_failed";

export interface PairingResult extends Pairing {
  phase: PairingOutcome;
}

export type PairingAction = "accept" | "decline" | "submit" | "confirm" | "cancel";

export interface SelectedFile {
  id: number;
  name: string;
  bytes: number | null;
}

export interface IncomingRequest {
  id: number;
  peer_id: string;
  peer_name: string;
  files: { name: string; bytes: number }[];
  total_bytes: number;
  resuming: boolean;
  expires_at: string;
  answered: boolean;
}

export type TransferStatus = "preparing" | "connecting" | "waiting" | "active" | "pausing" | "cancelling" | "saving"
  | "paused" | "interrupted" | "failed" | "unsaved" | "completed" | "cancelled" | "declined";

export interface TransferFile {
  name: string;
  bytes: number;
  transferred: number;
  status: "pending" | "active" | "partial" | "received" | "unsaved" | "done" | "failed";
  sha256?: string;
  uri?: string;
}

export interface Transfer {
  id: string;
  direction: "send" | "receive";
  peer_id: string;
  peer_name: string;
  status: TransferStatus;
  message?: string;
  files: TransferFile[];
  created_at: string;
  finished_at?: string;
  speed: number;
}

export interface State {
  history_revision: number;
  device: { name: string; fingerprint: string; addresses: string[] };
  settings: Settings;
  receiver: { running: boolean; error?: string };
  devices: Device[];
  connection?: Connection;
  pairing: { sessions: PairingSession[]; results: PairingResult[] };
  selection: SelectedFile[];
  requests: IncomingRequest[];
  transfers: Transfer[];
}

export type Update =
  | { type: "state"; state: State }
  | { type: "shared"; added: number; refused: number }
  | { type: "broken"; message: string };

/** Receive the state now and after every change. */
export function listen(handle: (update: Update) => void) {
  const updates = new Channel<Update>();
  updates.onmessage = handle;
  return invoke<void>("listen", { updates });
}

export const core = {
  history: () => invoke<Transfer[]>("get_history"),
  clearHistory: (id?: string) => invoke<void>("clear_history", { id }),
  pickFiles: (media: boolean) => invoke<{ refused: number }>("pick_files", { media }),
  deselect: (id?: number) => invoke<void>("deselect", { id }),
  send: (fingerprint: string) => invoke<void>("send", { fingerprint }),
  pause: (id: string) => invoke<void>("pause", { id }),
  resume: (id: string) => invoke<void>("resume", { id }),
  cancel: (id: string) => invoke<void>("cancel", { id }),
  saveAgain: (id: string) => invoke<void>("save_again", { id }),
  answer: (id: number, accept: boolean) => invoke<void>("answer", { id, accept }),
  pair: (fingerprint: string) => invoke<void>("pair", { fingerprint }),
  answerPairing: (id: string, action: PairingAction, code?: string) =>
    invoke<void>("answer_pairing", { id, action, code }),
  pairingCode: (id: string) => invoke<string>("get_pairing_code", { id }),
  dismissPairing: (id: string) => invoke<void>("dismiss_pairing", { id }),
  removeDevice: (fingerprint: string) => invoke<void>("remove_device", { fingerprint }),
  connect: (address: string) => invoke<void>("connect", { address }),
  closeConnection: () => invoke<void>("close_connection"),
  updateSettings: (settings: Settings) => invoke<void>("update_settings", { settings }),
  pickFolder: () => invoke<void>("pick_folder"),
  openFile: (uri: string) => invoke<void>("open_file", { uri }),
  shareFiles: (uris: string[]) => invoke<void>("share_files", { uris }),
  showSaved: () => invoke<void>("show_saved"),
  requestNotifications: () => invoke<boolean>("request_notifications"),
};
