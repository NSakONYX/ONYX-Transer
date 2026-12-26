import { formatEta, formatSpeed } from "../../../frontend/src/services/format.ts";
import type { Device, Transfer, TransferStatus } from "./core.ts";

export function sum(values: number[]) {
  return values.reduce((total, value) => total + value, 0);
}

/** A short name for all files together. */
export function describeFiles(files: { name: string }[]) {
  const [first, ...more] = files;
  if (!first) return "No files";
  return more.length ? `${first.name} and ${more.length} more` : first.name;
}

export function progressOf({ files }: Transfer) {
  const total = sum(files.map((file) => file.bytes));
  const done = sum(files.map((file) => file.transferred));
  return { total, done, percentage: total ? (done / total) * 100 : 0 };
}

/** The file that is being transferred, for example "2 of 5". */
export function currentFile({ files }: Transfer) {
  const index = files.findIndex((file) => file.status === "active");
  const file = files[index];
  return file && files.length > 1 ? `${file.name} (${index + 1} of ${files.length})` : null;
}

export function speedNote(transfer: Transfer) {
  const { total, done } = progressOf(transfer);
  if (transfer.status !== "active" || transfer.speed <= 0) return null;
  return `${formatSpeed(transfer.speed)} · ${formatEta((total - done) / transfer.speed, transfer.speed)} left`;
}

const statuses: Record<TransferStatus, string> = {
  preparing: "Preparing files",
  connecting: "Connecting",
  waiting: "Waiting for the other device to accept",
  active: "Transferring",
  pausing: "Pausing",
  cancelling: "Cancelling",
  saving: "Saving",
  paused: "Paused",
  interrupted: "Interrupted",
  failed: "Failed",
  unsaved: "Received, but not saved",
  completed: "Completed",
  cancelled: "Cancelled",
  declined: "Declined",
};

export function statusOf({ status, direction, files }: Transfer) {
  if (status === "active") {
    // The checksum of a large file takes some time.
    if (!files.some((file) => file.status === "active")) return "Checking the next file";
    return direction === "send" ? "Sending" : "Receiving";
  }
  return statuses[status];
}

/** The colour of a status. */
export function toneOf(status: TransferStatus) {
  if (status === "completed") return "good";
  if (status === "failed" || status === "unsaved") return "bad";
  if (status === "interrupted" || status === "paused") return "warn";
  return undefined;
}

export function availability(device: Device, searching: boolean) {
  if (device.online && device.receiver_available) return { label: "Available", tone: "good" };
  if (device.online) return { label: "Not accepting files", tone: "warn" };
  if (searching) return { label: "Searching…", tone: undefined };
  // Without announcements, only a connection shows whether the device is there.
  if (device.address) return { label: "Not seen in this network", tone: undefined };
  return { label: "Offline", tone: undefined };
}
