import { formatBytes, formatEta, formatFiles, formatProgress, formatSpeed } from "../../../frontend/src/services/format.ts";
import type { LiveStage } from "../../../frontend/src/services/steps.ts";
import type { Device, SaveTarget, SelectedFile, Transfer, TransferFile, TransferStatus } from "./core.ts";

export function sum(values: number[]) {
  return values.reduce((total, value) => total + value, 0);
}

export function saveTargetName(target: SaveTarget) {
  return target.kind === "downloads" ? "Downloads / ONYX Transfer" : target.label;
}

/** What a Smart Folder Update found, or nothing before the comparison or without an earlier version. */
export function savingsOf({ files }: Transfer) {
  const file = files.length === 1 ? files[0] : undefined;
  const folder = file?.folder;
  if (!file || folder?.unchanged === undefined) return null;
  const saved = folder.reused_bytes ?? 0;
  return {
    files: folder.files,
    unchanged: folder.unchanged,
    changed: folder.changed_files,
    added: folder.new_files,
    needed: Math.max(0, folder.files - folder.unchanged),
    total: file.bytes,
    transfer: Math.max(0, file.bytes - saved),
    saved,
    percentage: file.bytes ? (saved / file.bytes) * 100 : 0,
  };
}

/** A short name for all files together. */
export function describeFiles(files: { name: string }[]) {
  const [first, ...more] = files;
  if (!first) return "No files";
  return more.length ? `${first.name} and ${more.length} more` : first.name;
}

/** What is really transferred. The receiver may not have wanted all files. */
export function wantedFiles({ files }: Transfer) {
  const wanted = files.filter((file) => file.status !== "skipped");
  return wanted.length ? wanted : files;
}

export const sizeOf = (transfer: Transfer) => sum(wantedFiles(transfer).map((file) => file.bytes));

export function progressOf(transfer: Transfer) {
  const files = wantedFiles(transfer);
  const total = sum(files.map((file) => file.bytes));
  const done = sum(files.map((file) => file.transferred));
  return { total, done, percentage: total ? (done / total) * 100 : 0 };
}

/** The file that is being transferred, for example "2 of 5". */
export function currentFile(transfer: Transfer) {
  const files = wantedFiles(transfer);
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
  if (status === "done") return `${count}${formatBytes(bytes)} · Complete`;
  if (status === "skipped") return `${formatBytes(bytes)} · Not accepted, not transferred`;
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
  if (transfer.status !== "active" || transfer.phase || transfer.speed <= 0) return null;
  const left = timeLeft(transfer);
  return left ? `${formatSpeed(transfer.speed)} · ${left} left` : formatSpeed(transfer.speed);
}

const statuses: Record<TransferStatus, string> = {
  queued: "Starting soon",
  preparing: "Preparing files",
  connecting: "Connecting",
  waiting: "Waiting for approval",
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
  hashing: "Calculating SHA-256",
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

/** Where a running transfer is now. Only the stages that this transfer has are listed. */
export function stagesNow(transfer: Transfer): LiveStage[] {
  const { status, phase, direction, files } = transfer;
  const sending = direction === "send";
  const labels = [...(sending ? ["Preparing", "Waiting for approval"] : []), ...(files.some((file) => file.folder?.update) ? ["Comparing"] : []),
    "Transferring", "Verifying", ...(sending ? [] : ["Saving"])];
  const current = status === "waiting" ? "Waiting for approval"
    : status === "saving" || phase?.name === "saving" ? "Saving"
      : status === "preparing" || status === "connecting" || phase?.name === "hashing" ? "Preparing"
        : phase?.name === "analysing" || phase?.name === "copying" ? "Comparing"
          : phase?.name === "verifying" || progressOf(transfer).percentage >= 100 ? "Verifying" : "Transferring";
  const position = labels.indexOf(current);
  return labels.map((label, index) => ({ label, state: index < position ? "done" : index === position ? "current" : "next" }));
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

/** The receiver did not get everything, and nothing works on it any more. */
export function isUnsent({ status }: Transfer) {
  return ["paused", "interrupted", "failed", "cancelled", "declined"].includes(status);
}

/** For example "2 completed · 1 declined". */
export function countResults(transfers: Transfer[]) {
  const labels: [string, TransferStatus[]][] = [
    ["completed", ["completed"]], ["waiting", ["queued", "waiting"]], ["active", ["preparing", "connecting", "active", "pausing", "cancelling"]],
    ["paused", ["paused"]], ["failed", ["failed", "interrupted"]], ["declined", ["declined"]], ["cancelled", ["cancelled"]],
  ];
  return labels.map(([label, statuses]) => [transfers.filter(({ status }) => statuses.includes(status)).length, label] as const)
    .filter(([count]) => count).map(([count, label]) => `${count} ${label}`).join(" · ");
}

export function availability(device: Device, searching: boolean) {
  if (device.online && device.receiver_available) return { label: "Available", tone: "good" };
  if (device.online) return { label: "Not accepting files", tone: "warn" };
  if (searching) return { label: "Searching…", tone: undefined };
  // Without announcements, only a connection shows whether the device is there.
  if (device.address) return { label: "Not seen in this network", tone: undefined };
  return { label: "Offline", tone: undefined };
}
