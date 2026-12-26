import { formatBytes, formatEta, formatFiles, formatProgress, formatSpeed } from "../../../frontend/src/services/format.ts";
import type { Device, SelectedFile, Transfer, TransferFile, TransferStatus } from "./core.ts";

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
  if (file?.folder) return `${file.folder.files_done} of ${formatFiles(file.folder.files)}`;
  return file && files.length > 1 ? `${file.name} (${index + 1} of ${files.length})` : null;
}

/** For example "2 folders, 3 files". */
export function countItems(items: { folder?: unknown }[]) {
  const folders = items.filter((item) => item.folder).length;
  const files = items.length - folders;
  return [
    folders && `${folders} ${folders === 1 ? "folder" : "folders"}`,
    (files || !folders) && formatFiles(files),
  ].filter(Boolean).join(", ");
}

/** What is known about something that the user has selected. */
export function describeSelected({ bytes, folder }: SelectedFile) {
  const size = bytes === null ? "Unknown size" : formatBytes(bytes);
  if (!folder) return size;
  if (folder.error) return folder.error;
  if (folder.reading) return `Reading… ${formatFiles(folder.files)}`;
  return `${formatFiles(folder.files)} · ${size}`;
}

/** What has happened to a file or a folder of a transfer. */
export function describeTransferred({ bytes, transferred, status, folder }: TransferFile) {
  const count = folder ? `${formatFiles(folder.files)} · ` : "";
  if (status === "done") return `${count}${formatBytes(bytes)} · Verified`;
  if (transferred > 0 && transferred < bytes) return `${count}${formatBytes(transferred)} of ${formatBytes(bytes)}`;
  return `${count}${formatBytes(bytes)}`;
}

/** The remaining time. The first small files of a folder say nothing about the speed. */
export function timeLeft(transfer: Transfer) {
  const { total, done, percentage } = progressOf(transfer);
  if (transfer.speed <= 0 || (done < 1024 * 1024 && percentage < 1)) return null;
  return formatEta((total - done) / transfer.speed, transfer.speed);
}

export function speedNote(transfer: Transfer) {
  if (transfer.status !== "active" || transfer.speed <= 0) return null;
  const left = timeLeft(transfer);
  return left ? `${formatSpeed(transfer.speed)} · ${left} left` : formatSpeed(transfer.speed);
}

const statuses: Record<TransferStatus, string> = {
  queued: "Starting soon",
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

const phases: Record<NonNullable<Transfer["phase"]>["name"], string> = {
  analysing: "Comparing with the earlier copy",
  copying: "Taking over unchanged files",
  verifying: "Verifying",
  saving: "Saving on this phone",
};

const waits: Record<NonNullable<Transfer["wait"]>, string> = {
  turn: "Waiting for another transfer",
  device: "Waiting for the device",
  busy: "The device is busy. Trying again soon",
  connection: "Connection lost. Trying again",
  heat: "Waiting until the phone has cooled down",
};

export function statusOf({ status, direction, files, wait, phase }: Transfer) {
  if (status === "queued" && wait) return waits[wait];
  if (phase && (status === "active" || status === "saving" || status === "preparing")) {
    return phase.total ? `${phases[phase.name]} (${formatProgress(Math.floor((phase.done / phase.total) * 100))})` : phases[phase.name];
  }
  if (status === "active") {
    // The checksum of a large file takes some time.
    if (!files.some((file) => file.status === "active")) return "Checking the next file";
    return direction === "send" ? "Sending" : "Receiving";
  }
  return statuses[status];
}

/** The colour of a status. */
export function toneOf(status: TransferStatus, wait?: Transfer["wait"]) {
  if (status === "completed") return "good";
  if (wait === "connection") return "warn";
  if (status === "failed" || status === "unsaved") return "bad";
  if (status === "interrupted" || status === "paused") return "warn";
  return undefined;
}

/** Transfers that wait for the user do not count. */
export function isMoving({ status }: Transfer) {
  return !["paused", "interrupted", "failed", "unsaved"].includes(status);
}

export function availability(device: Device, searching: boolean) {
  if (device.online && device.receiver_available) return { label: "Available", tone: "good" };
  if (device.online) return { label: "Not accepting files", tone: "warn" };
  if (searching) return { label: "Searching…", tone: undefined };
  // Without announcements, only a connection shows whether the device is there.
  if (device.address) return { label: "Not seen in this network", tone: undefined };
  return { label: "Offline", tone: undefined };
}
