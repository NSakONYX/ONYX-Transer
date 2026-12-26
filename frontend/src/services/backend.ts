import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  BackendView, CancelReceipt, DeviceGroup, DeviceProfile, FileRequest, FolderVersion, GroupRequest, History, HistoryDevice,
  HistoryFilter, HistoryPage, HistorySource, IdentityPreview, NotificationPermission, PairingAction, PairingInvitation, Peer,
  Preset, PresetRequest, Priority, ProfileChanges, RequestedFiles, Rules, SelectedFile, SendReceipt, SendRequest, Settings,
  SettingsResult, Statistics, StatisticsQuery,
} from "../types/backend";

export const backendApi = {
  /** The rules only apply to folders. */
  inspectFiles: (paths: string[], exclusions: Rules | null = null) =>
    invoke<SelectedFile[]>("inspect_files", { paths, exclusions }),
  send: (request: SendRequest) => invoke<SendReceipt>("send_files", { request }),
  cancelSession: (id: string) => invoke<CancelReceipt>("cancel_session", { id }),
  pauseSession: (id: string) => invoke<void>("pause_session", { id }),
  resumeQueued: (id: string) => invoke<void>("resume_queued", { id }),
  removeQueued: (id: string) => invoke<void>("remove_queued", { id }),
  clearQueue: () => invoke<number>("clear_queue"),
  prioritizeQueued: (id: string, priority: Priority) => invoke<void>("prioritize_queued", { id, priority }),
  moveQueued: (id: string, direction: "up" | "down" | "first") => invoke<void>("move_queued", { id, direction }),
  cancelOperation: (id: string) => invoke<void>("cancel_operation", { id }),
  retryOperation: (id: string, peerId: string) => invoke<void>("retry_operation", { id, peerId }),
  removeOperation: (id: string) => invoke<void>("remove_operation", { id }),
  resumeTransfer: (id: string) => invoke<SendReceipt>("resume_transfer", { id }),
  discardTransfer: (id: string) => invoke<void>("discard_transfer", { id }),
  getView: () => invoke<BackendView>("get_backend"),
  listen: (onView: (view: BackendView) => void) =>
    listen<BackendView>("backend-state", ({ payload }) => onView(payload)),
  onNotificationOpened: (onOpened: (id: string) => void) =>
    listen<string>("notification-opened", ({ payload }) => onOpened(payload)),
  /** Paths from “Send with ONYX” in a file manager. Every path is returned once. */
  takeSharedPaths: () => invoke<string[]>("take_shared_paths"),
  onPathsShared: (onShared: () => void) => listen("paths-shared", onShared),
  hasTray: () => invoke<boolean>("has_tray"),
  notificationPermission: () => invoke<NotificationPermission>("get_notification_permission"),
  restart: () => invoke<void>("restart_backend"),
  peers: () => invoke<Peer[]>("get_peers"),
  startLanPairing: (fingerprint: string, address: string) => invoke<void>("start_lan_pairing", { fingerprint, address }),
  pairingAction: (id: string, action: PairingAction, code?: string) => invoke<void>("pairing_action", { id, action, code }),
  pairingCode: (id: string) => invoke<string>("get_pairing_code", { id }),
  pairingInvitation: () => invoke<PairingInvitation>("get_pairing_invitation"),
  identity: () => invoke<Peer>("get_identity"),
  exportIdentity: () => invoke<boolean>("export_identity"),
  importIdentity: () => invoke<IdentityPreview | null>("import_identity"),
  pair: (id: number, expectedFingerprint: string) => invoke<Peer>("pair_device", { id, expectedFingerprint }),
  removePeer: (fingerprint: string) => invoke<void>("remove_peer", { fingerprint }),
  changeProfile: (fingerprint: string, changes: ProfileChanges) =>
    invoke<DeviceProfile>("change_profile", { fingerprint, changes }),
  saveGroup: (group: GroupRequest) => invoke<DeviceGroup>("save_group", { group }),
  deleteGroup: (id: string) => invoke<void>("delete_group", { id }),
  /** The state reports the result under the returned ID. */
  connectByIp: (address: string, expected?: string) => invoke<string>("connect_by_ip", { address, expected }),
  cancelConnection: () => invoke<void>("cancel_connection"),
  dismissConnection: () => invoke<void>("dismiss_connection"),
  history: (filter: HistoryFilter, page: HistoryPage) => invoke<History>("get_history", { filter, page }),
  historyDevices: () => invoke<HistoryDevice[]>("get_history_devices"),
  historySource: (id: string) => invoke<HistorySource>("get_history_source", { id }),
  deleteHistoryEntry: (id: string) => invoke<void>("delete_history_entry", { id }),
  /** Returns the number of entries, or nothing if the user has closed the dialog. */
  exportHistory: (filter: HistoryFilter, format: "csv" | "json") =>
    invoke<number | null>("export_history", { filter, format }),
  statistics: (query: StatisticsQuery) => invoke<Statistics>("get_statistics", { query }),
  updateSettings: (settings: Settings) => invoke<SettingsResult>("update_settings", { settings }),
  restartReceiver: () => invoke<void>("restart_receiver"),
  discover: () => invoke<void>("discover_devices"),
  /** The base is the local folder that a Smart Folder Update compares with. The files are the
   * numbers of the wanted ones, if the user does not want all of them. */
  decide: (id: string, accept: boolean, base: string | null = null, files: number[] | null = null) =>
    invoke<void>("decide_request", { id, accept, base, files }),
  folderVersions: (id: string) => invoke<FolderVersion[]>("get_folder_versions", { id }),
  changeLocation: (id: string, directory: string) => invoke<void>("change_request_location", { id, directory }),
  /** The state reports the progress and the result. */
  checkLink: (fingerprint: string, test: boolean) => invoke<void>("check_link", { fingerprint, test }),
  cancelLink: (fingerprint: string) => invoke<void>("cancel_link", { fingerprint }),
  /** Returns whether a file was written. */
  exportLinkReport: (fingerprint: string, format: "txt" | "json", anonymous: boolean) =>
    invoke<boolean>("export_link_report", { fingerprint, format, anonymous }),
  decideLinkRequest: (id: string, accept: boolean) => invoke<void>("decide_link_request", { id, accept }),
  stopLinkServing: () => invoke<void>("stop_link_serving"),
  startLocalTest: () => invoke<void>("start_local_test"),
  cancelLocalTest: () => invoke<void>("cancel_local_test"),
  createFileRequest: (peerId: string, text: string) => invoke<void>("create_file_request", { peerId, text }),
  cancelFileRequest: (id: string) => invoke<void>("cancel_file_request", { id }),
  declineFileRequest: (id: string) => invoke<void>("decline_file_request", { id }),
  sendForRequest: (id: string, files: RequestedFiles) => invoke<void>("send_for_request", { id, files }),
  dismissFileRequest: ({ direction, id }: Pick<FileRequest, "direction" | "id">) =>
    invoke<void>("dismiss_file_request", { direction, id }),
  verifyTransfer: (id: string) => invoke<void>("verify_transfer", { id }),
  cancelVerification: () => invoke<void>("cancel_verification"),
  dismissVerification: () => invoke<void>("dismiss_verification"),
  savePreset: (preset: PresetRequest) => invoke<Preset>("save_preset", { preset }),
  deletePreset: (id: string) => invoke<void>("delete_preset", { id }),
  openLocation: (id: string) => invoke<"item" | "directory">("open_location", { id }),
};

export function describeError(error: unknown): string {
  if (typeof error === "object" && error !== null && "detail" in error && typeof error.detail === "string") {
    return error.detail;
  }
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof error.message === "string"
  ) {
    return error.message;
  }
  return "Could not communicate with the desktop backend.";
}
