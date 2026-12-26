/** The interface of the Rust side. It does all the work, and the page only shows its state. */
import { Channel, invoke } from "@tauri-apps/api/core";
import type { Excluded, FileRequest, IntegrityReport, LinkState, Organize, Rules, Selected, Steps } from "../../../frontend/src/types/backend.ts";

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
  /** Subfolders for received files. */
  organize: Organize;
}

/** What the user has decided about a paired device. */
export interface Profile {
  alias: string | null;
  favorite: boolean;
  /** Missing if files are saved in the usual place. */
  save_target: SaveTarget | null;
  auto_accept: boolean;
  auto_accept_limit: number;
  /** "none" follows the settings, and "off" means no subfolders. */
  organize: "off" | Organize;
  /** Whether the device can run speed tests with this phone. */
  link_tests: "ask" | "always" | "never";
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
  /** When it has last proven its identity. */
  last_contact?: string;
  /** Only paired devices have one. */
  profile?: Profile;
}

/** Paired devices that are chosen together. */
export interface Group {
  id: string;
  name: string;
  members: string[];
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
  /** What the rules leave out. */
  excluded?: Excluded;
  error?: string;
}

export interface SelectedFile {
  id: number;
  name: string;
  bytes: number | null;
  folder?: SelectedFolder;
}

export interface OfferedFile {
  name: string;
  bytes: number;
  /** Where it is saved below the target, or nothing. */
  subfolder: string;
}

/** A folder on this phone that a Smart Folder Update can be compared with. */
export interface FolderVersion {
  name: string;
  /** Missing for a folder that the user has just picked. */
  target?: SaveTarget;
  subfolder: string;
  received_at?: string;
  files?: number;
  bytes?: number;
}

export interface IncomingRequest {
  id: number;
  peer_id: string;
  peer_name: string;
  /** Only the folder itself if it is one. */
  files: OfferedFile[];
  folder?: { files: number; update: boolean };
  /** Only for an update that starts now. The newest version comes first. */
  versions: FolderVersion[];
  total_bytes: number;
  /** The user can accept some of the files. */
  selectable: boolean;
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
  status: "pending" | "active" | "partial" | "received" | "unsaved" | "done" | "failed" | "skipped";
  sha256?: string;
  uri?: string;
  folder?: {
    files: number;
    files_done: number;
    skipped: number;
    update: boolean;
    unchanged?: number;
    /** What the earlier copy already had. */
    reused_bytes?: number;
    /** Only the receiver knows these. */
    new_files?: number;
    changed_files?: number;
    rules?: Rules;
    excluded_files?: number;
    excluded_bytes?: number;
  };
  /** Where it is saved below the save location. */
  subfolder?: string;
}

export interface Phase {
  name: "hashing" | "analysing" | "copying" | "verifying" | "saving";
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
  steps?: Steps;
  saving_ms: number;
  queued_ms: number;
  /** How often it continued after an interruption. */
  resumes: number;
  /** Only a part of the files was accepted. */
  selected?: Selected;
  /** The last comparison with the digests of the transfer. */
  integrity?: { checked_at: string; report: IntegrityReport };
}

/** One selection for several devices. */
export interface Operation {
  id: string;
  created_at: string;
  recipients: string[];
  /** Every device has transfers of its own. */
  transfers: string[];
}

export interface PresetSource {
  name: string;
  folder: boolean;
}

export type Preset = { id: string; name: string } & (
  | { kind: "exclusions"; content: Rules }
  | { kind: "transfer"; content: { recipients: string[]; sources: PresetSource[]; update: boolean; exclusions: Rules } }
);

/** What a preset could prepare. */
export interface Prepared {
  recipients: string[];
  update: boolean;
  /** The names of what the app cannot read any more. */
  missing: string[];
}

/** What Android tells about the network. Unknown values are missing. */
export interface NetworkInfo {
  kind: "wifi" | "ethernet" | null;
  megahertz: number | null;
  /** The nominal speeds of the Wi-Fi in Mbit/s. */
  send_mbps: number | null;
  receive_mbps: number | null;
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
  /** The invitation is what the QR code of this phone contains. It is missing while nobody could use it. */
  device: { name: string; fingerprint: string; addresses: string[]; invitation?: string };
  settings: Settings;
  receiver: { running: boolean; error?: string };
  devices: Device[];
  groups: Group[];
  connection?: Connection;
  pairing: { sessions: PairingSession[]; results: PairingResult[] };
  selection: SelectedFile[];
  /** What the selected folders leave out. */
  exclusions: Rules;
  /** Files of another app that wait for a decision. */
  shared?: { count: number; name: string };
  requests: IncomingRequest[];
  /** What paired devices ask for, and what this phone has asked for. */
  file_requests: FileRequest[];
  link: LinkState;
  presets: Preset[];
  /** Only while a comparison is running. */
  integrity?: { transfer_id: string; done_bytes: number; total_bytes: number };
  transfers: Transfer[];
  operations: Operation[];
}

export type Update =
  | { type: "state"; state: State }
  | { type: "progress"; transfers: Progress[] }
  | { type: "shared"; added: number; refused: number; denied: number }
  /** A notification leads to this: `request:…`, `transfer:…`, `link:…`, `file-request:…`, `pairing` or `selection`. */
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
  setExclusions: (rules: Rules) => invoke<void>("set_exclusions", { rules }),
  /** Every device gets a transfer of its own. */
  send: (recipients: string[], update: boolean) => invoke<void>("send", { recipients, update }),
  resend: (id: string) => invoke<{ added: number; missing: string[] }>("resend", { id }),
  pause: (id: string) => invoke<void>("pause", { id }),
  resume: (id: string) => invoke<void>("resume", { id }),
  cancel: (id: string) => invoke<void>("cancel", { id }),
  /** Send again what one of the devices, or all of them, did not get. */
  retryOperation: (id: string, recipient?: string) => invoke<void>("retry_operation", { id, recipient }),
  cancelOperation: (id: string) => invoke<void>("cancel_operation", { id }),
  dismissOperation: (id: string) => invoke<void>("dismiss_operation", { id }),
  /** Without an identifier, this creates a group. */
  saveGroup: (id: string | undefined, name: string, members: string[]) => invoke<void>("save_group", { id, name, members }),
  deleteGroup: (id: string) => invoke<void>("delete_group", { id }),
  saveAgain: (id: string) => invoke<void>("save_again", { id }),
  /** Accept everything, or only the files with these positions. An update can have a version as its base. */
  answer: (id: number, accept: boolean, files?: number[], base?: number) => invoke<void>("answer", { id, accept, files, base }),
  /** Returns the position of the picked folder among the versions, or null. */
  pickVersion: (id: number) => invoke<number | null>("pick_version", { id }),
  saveExclusions: (name: string, rules: Rules) => invoke<void>("save_exclusions", { name, rules }),
  saveTransfer: (name: string, recipients: string[], update: boolean) => invoke<void>("save_transfer", { name, recipients, update }),
  renamePreset: (id: string, name: string) => invoke<void>("rename_preset", { id, name }),
  deletePreset: (id: string) => invoke<void>("delete_preset", { id }),
  usePreset: (id: string) => invoke<Prepared>("use_preset", { id }),
  requestFiles: (fingerprint: string, text: string) => invoke<void>("request_files", { fingerprint, text }),
  cancelFileRequest: (id: string) => invoke<void>("cancel_file_request", { id }),
  declineFileRequest: (id: string) => invoke<void>("decline_file_request", { id }),
  answerFileRequest: (id: string, update: boolean) => invoke<void>("answer_file_request", { id, update }),
  dismissFileRequest: ({ direction, id }: FileRequest) => invoke<void>("dismiss_file_request", { direction, id }),
  checkLink: (fingerprint: string, test: boolean) => invoke<void>("check_link", { fingerprint, test }),
  cancelLinkCheck: () => invoke<void>("cancel_link_check"),
  answerLinkRequest: (id: string, accept: boolean) => invoke<void>("answer_link_request", { id, accept }),
  stopServing: () => invoke<void>("stop_serving"),
  testStorage: () => invoke<void>("test_storage"),
  cancelStorageTest: () => invoke<void>("cancel_storage_test"),
  saveLinkReport: (fingerprint: string, json: boolean, anonymous: boolean) =>
    invoke<{ uri: string; name: string }>("save_link_report", { fingerprint, json, anonymous }),
  verify: (id: string) => invoke<void>("verify", { id }),
  cancelVerify: () => invoke<void>("cancel_verify"),
  network: () => invoke<NetworkInfo>("get_network"),
  pair: (fingerprint: string) => invoke<void>("pair", { fingerprint }),
  /** The text comes from the QR code of the other device. */
  pairWithInvitation: (text: string) => invoke<void>("pair_with_invitation", { text }),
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
  openSystemSettings: (page: "battery" | "notifications" | "app") => invoke<void>("open_system_settings", { page }),
  haptic: (kind: "confirm" | "reject") => void invoke<void>("haptic", { kind }).catch(() => undefined),
};
