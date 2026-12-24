import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { BackendView, History, IdentityPreview, Peer, SelectedFile, SendReceipt, SendRequest } from "../types/backend";

export const backendApi = {
  inspectFiles: (paths: string[]) => invoke<SelectedFile[]>("inspect_files", { paths }),
  send: (request: SendRequest) => invoke<SendReceipt>("send_files", { request }),
  getView: () => invoke<BackendView>("get_backend"),
  listen: (onView: (view: BackendView) => void) =>
    listen<BackendView>("backend-state", ({ payload }) => onView(payload)),
  restart: () => invoke<void>("restart_backend"),
  peers: () => invoke<Peer[]>("get_peers"),
  identity: () => invoke<Peer>("get_identity"),
  exportIdentity: () => invoke<boolean>("export_identity"),
  importIdentity: () => invoke<IdentityPreview | null>("import_identity"),
  pair: (id: number, expectedFingerprint: string) => invoke<Peer>("pair_device", { id, expectedFingerprint }),
  removePeer: (fingerprint: string) => invoke<void>("remove_peer", { fingerprint }),
  history: (offset: number) => invoke<History>("get_history", { offset }),
  discover: () => invoke<void>("discover_devices"),
  startReceiver: () => invoke<void>("start_receiver"),
  stopReceiver: () => invoke<void>("stop_receiver"),
  decide: (id: string, accept: boolean) => invoke<void>("decide_request", { id, accept }),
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
