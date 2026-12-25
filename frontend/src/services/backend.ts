import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { BackendView, CancelReceipt, History, HistoryQuery, IdentityPreview, NotificationPermission, PairingAction, Peer, SelectedFile, SendReceipt, SendRequest, Settings, SettingsResult } from "../types/backend";

export const backendApi = {
  inspectFiles: (paths: string[]) => invoke<SelectedFile[]>("inspect_files", { paths }),
  send: (request: SendRequest) => invoke<SendReceipt>("send_files", { request }),
  cancelSession: (id: string) => invoke<CancelReceipt>("cancel_session", { id }),
  pauseSession: (id: string) => invoke<void>("pause_session", { id }),
  resumeQueued: (id: string) => invoke<void>("resume_queued", { id }),
  removeQueued: (id: string) => invoke<void>("remove_queued", { id }),
  resumeTransfer: (id: string) => invoke<SendReceipt>("resume_transfer", { id }),
  discardTransfer: (id: string) => invoke<void>("discard_transfer", { id }),
  getView: () => invoke<BackendView>("get_backend"),
  listen: (onView: (view: BackendView) => void) =>
    listen<BackendView>("backend-state", ({ payload }) => onView(payload)),
  onNotificationOpened: (onOpened: (id: string) => void) =>
    listen<string>("notification-opened", ({ payload }) => onOpened(payload)),
  notificationPermission: () => invoke<NotificationPermission>("get_notification_permission"),
  restart: () => invoke<void>("restart_backend"),
  peers: () => invoke<Peer[]>("get_peers"),
  startLanPairing: (fingerprint: string, address: string) => invoke<void>("start_lan_pairing", { fingerprint, address }),
  pairingAction: (id: string, action: PairingAction, code?: string) => invoke<void>("pairing_action", { id, action, code }),
  pairingCode: (id: string) => invoke<string>("get_pairing_code", { id }),
  identity: () => invoke<Peer>("get_identity"),
  exportIdentity: () => invoke<boolean>("export_identity"),
  importIdentity: () => invoke<IdentityPreview | null>("import_identity"),
  pair: (id: number, expectedFingerprint: string) => invoke<Peer>("pair_device", { id, expectedFingerprint }),
  removePeer: (fingerprint: string) => invoke<void>("remove_peer", { fingerprint }),
  history: (query: HistoryQuery) => invoke<History>("get_history", { query }),
  updateSettings: (settings: Settings) => invoke<SettingsResult>("update_settings", { settings }),
  restartReceiver: () => invoke<void>("restart_receiver"),
  discover: () => invoke<void>("discover_devices"),
  decide: (id: string, accept: boolean) => invoke<void>("decide_request", { id, accept }),
  changeLocation: (id: string, directory: string) => invoke<void>("change_request_location", { id, directory }),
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
