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
  /** Receive files while the app is hidden. */
  keep_receiver: boolean;
  /** Bytes per second. */
  send_limit: number | null;
  receive_limit: number | null;
}

/** What the user has decided about a paired device. */
export interface Profile {
  alias: string | null;
  favorite: boolean;
  /** Missing if files are saved in the usual place. */
  save_target: SaveTarget | null;
  auto_accept: boolean;
  auto_accept_limit: number;
}

export interface Device {
  /** The alias, if there is one. */
  name: string;
  device_name: string;
  fingerprint: string;
  paired: boolean;
  online: boolean;
  receiver_available: boolean;
  /** Unknown if the device does not announce it. */
  pairing_available: boolean | null;
  pairing_unconfirmed: boolean;
  address?: string;
  /** Only paired devices have one. */
  profile?: Profile;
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

export interface SelectedFolder {
  /** The numbers still grow. */
  reading: boolean;
  files: number;
  skipped: number;
  /** The first of them. */
  skipped_entries: { path: string; reason: string }[];
  error?: string;
}

export interface SelectedFile {
  id: number;
  name: string;
  bytes: number | null;
  folder?: SelectedFolder;
}

export interface IncomingRequest {
  id: number;
  peer_id: string;
  peer_name: string;
  /** Only the folder itself if it is one. */
  files: { name: string; bytes: number }[];
  folder?: { files: number; update: boolean };
  total_bytes: number;
  resuming: boolean;
  expires_at: string;
  answered: boolean;
  target: SaveTarget;
  target_error?: string;
  /** Names that exist already. */
  taken: string[];
  missing_space?: number;
  /** Why the request was not accepted without asking. */
  notice?: string;
}

export type TransferStatus = "queued" | "preparing" | "connecting" | "waiting" | "active" | "pausing" | "cancelling" | "saving"
  | "paused" | "interrupted" | "failed" | "unsaved" | "completed" | "cancelled" | "declined";

export interface TransferFile {
  name: string;
  bytes: number;
  transferred: number;
  status: "pending" | "active" | "partial" | "received" | "unsaved" | "done" | "failed";
  sha256?: string;
  uri?: string;
  folder?: { files: number; files_done: number; skipped: number; update: boolean; unchanged?: number };
}

export interface Phase {
  name: "analysing" | "copying" | "verifying" | "saving";
  done: number;
  /** Zero if it is not known. */
  total: number;
}

/** What has crossed the network. */
export interface Measured {
  bytes: number;
  seconds: number;
  peak: number;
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
  /** Why a queued transfer has not started. */
  wait?: "turn" | "device" | "busy" | "connection" | "heat";
  phase?: Phase;
  /** Missing in transfers of older versions. */
  measured?: Measured;
  auto_accepted: boolean;
  /** Something about a completed transfer that the user should know. */
  notice?: string;
}

/** The part of a running transfer that changes all the time. */
interface Progress {
  id: string;
  speed: number;
  measured: Measured | null;
  phase: Phase | null;
  files: { index: number; transferred: number; files_done?: number }[];
}

export interface Totals {
  sent: number;
  received: number;
  successful: number;
  failed: number;
  files_sent: number;
  folders_sent: number;
  files_received: number;
  folders_received: number;
  average: number | null;
  peak: number | null;
  /** Transfers without a measured speed. */
  unmeasured: number;
}

export interface Statistics {
  /** Seconds since the Unix epoch. */
  first: number | null;
  totals: Totals;
  buckets: { sent: number; received: number }[];
  devices: (Totals & { fingerprint: string; name: string })[];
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
  /** Files of another app that wait for a decision. */
  shared?: { count: number; name: string };
  requests: IncomingRequest[];
  transfers: Transfer[];
}

export type Update =
  | { type: "state"; state: State }
  | { type: "progress"; transfers: Progress[] }
  | { type: "shared"; added: number; refused: number; denied: number }
  /** A notification leads to this: `request:…`, `transfer:…`, `pairing` or `selection`. */
  | { type: "open"; target: string }
  | { type: "broken"; message: string };

/** Receive the state now and after every change. */
export function listen(handle: (update: Update) => void) {
  const updates = new Channel<Update>();
  updates.onmessage = handle;
  return invoke<void>("listen", { updates });
}

/** Put new numbers into a state without touching what has not changed. */
export function withProgress(state: State, progress: Progress[]): State {
  const transfers = state.transfers.map((transfer) => {
    const news = progress.find(({ id }) => id === transfer.id);
    if (!news) return transfer;
    const files = [...transfer.files];
    for (const { index, transferred, files_done } of news.files) {
      const file = files[index];
      if (file) files[index] = { ...file, transferred, folder: file.folder && { ...file.folder, files_done: files_done ?? file.folder.files_done } };
    }
    return { ...transfer, files, speed: news.speed, measured: news.measured ?? undefined, phase: news.phase ?? undefined };
  });
  return { ...state, transfers };
}

export const core = {
  history: () => invoke<Transfer[]>("get_history"),
  clearHistory: (id?: string) => invoke<void>("clear_history", { id }),
  pickFiles: (media: boolean) => invoke<{ refused: number }>("pick_files", { media }),
  pickSourceFolder: () => invoke<void>("pick_source_folder"),
  answerShare: (action: "add" | "replace" | "forget") => invoke<{ refused: number }>("answer_share", { action }),
  deselect: (id?: number) => invoke<void>("deselect", { id }),
  send: (fingerprint: string, update: boolean) => invoke<void>("send", { fingerprint, update }),
  resend: (id: string) => invoke<{ added: number; missing: string[] }>("resend", { id }),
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
  updateProfile: (fingerprint: string, profile: Profile) => invoke<void>("update_profile", { fingerprint, profile }),
  statistics: (edges: number[]) => invoke<Statistics>("get_statistics", { edges }),
  clearStatistics: () => invoke<void>("clear_statistics"),
  /** For all devices or for one of them. */
  pickFolder: (fingerprint?: string) => invoke<void>("pick_folder", { fingerprint }),
  openFile: (uri: string) => invoke<void>("open_file", { uri }),
  showFolder: (uri: string) => invoke<void>("show_folder", { uri }),
  shareFiles: (uris: string[]) => invoke<void>("share_files", { uris }),
  showSaved: () => invoke<void>("show_saved"),
  requestNotifications: () => invoke<boolean>("request_notifications"),
  background: () => invoke<{ notifications: boolean; unrestricted: boolean }>("get_background"),
  openSystemSettings: (page: "battery" | "notifications") => invoke<void>("open_system_settings", { page }),
  haptic: (kind: "confirm" | "reject") => void invoke<void>("haptic", { kind }).catch(() => undefined),
};
