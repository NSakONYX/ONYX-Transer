import type { BackendView } from "../types/backend";

const notices: Partial<Record<BackendView["status"], string>> = {
  starting: "Starting the local backend\u2026",
  reconnecting: "The connection to the local backend was lost. Reconnecting\u2026",
  disconnected: "The local backend is not running.",
  error: "The local backend stopped working.",
};

/** The status shown above every page. A working connection needs none. */
export function connectionNotice(view: Pick<BackendView, "status" | "message">) {
  const text = view.status === "connected" ? null : view.message ?? notices[view.status];
  return text ? { text, failed: view.status === "error" } : null;
}
