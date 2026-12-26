import type {
  BackendStatus, Device, IncomingRequest, Job, Operation, OperationPart, QueuedTransfer, SelectedFile, Snapshot,
  Transfer, TransferSession, UpdateSummary,
} from "../types/backend";

export const MAX_SESSION_FILES = 256;
export const MAX_FOLDERS = 16;
export const MAX_BANDWIDTH = 10000;

export function mergeFiles(previous: SelectedFile[], added: SelectedFile[]) {
  const files = new Map(previous.map((file) => [file.id, file]));
  const paths = new Map(previous.map((file) => [file.path, file.id]));
  for (const file of added) {
    const formerId = paths.get(file.path);
    if (formerId && formerId !== file.id) files.delete(formerId);
    const alias = files.get(file.id);
    if (alias) paths.delete(alias.path);
    files.set(file.id, file);
    paths.set(file.path, file.id);
  }
  return [...files.values()];
}

export function removeFile(files: SelectedFile[], id: string) {
  return files.filter((file) => file.id !== id);
}

export function localAddress(address: string) {
  const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3}):(\d{1,5})$/.exec(address);
  if (!match) return false;
  const [a = 0, b = 0, c = 0, d = 0, port = 0] = match.slice(1).map(Number);
  return Math.max(a, b, c, d) <= 255 && port > 0 && port <= 65535
    && (a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31)
      || (a === 192 && b === 168) || (a === 169 && b === 254));
}

export function localCandidates(fingerprint: string, devices: Device[]) {
  return devices.filter((device) => device.peer_id === fingerprint
    && device.receiver_available && localAddress(device.address));
}

export function groupDiscovered(devices: Device[]) {
  const groups = new Map<string, Device[]>();
  for (const device of devices) {
    const group = groups.get(device.peer_id) ?? [];
    if (!group.some((entry) => entry.address === device.address)) group.push(device);
    groups.set(device.peer_id, group);
  }
  return groups;
}

export function authenticatedPeers(snapshot: Pick<Snapshot, "jobs" | "transfers" | "pending_requests"> | null) {
  const identities = new Set(snapshot?.pending_requests.map((request) => request.peer_id));
  const jobs = new Map(snapshot?.jobs.filter((job) => job.kind === "send").map((job) => [job.id, job.peer_id]));
  for (const transfer of snapshot?.transfers ?? []) {
    if (transfer.status !== "active") continue;
    const jobId = transfer.id.split(":", 1)[0] ?? "";
    const fingerprint = transfer.peer_id ?? jobs.get(jobId);
    if (fingerprint) identities.add(fingerprint);
  }
  return identities;
}

/** Files are sent in one session and every folder in its own. */
export function sendBlocker(status: BackendStatus, files: SelectedFile[], recipients: number) {
  const folders = files.filter((file) => file.folder).length;
  const loose = files.length - folders;
  if (status !== "connected") return "Connect to the backend to send files.";
  if (!files.length) return "Add files or folders to send.";
  if (loose > MAX_SESSION_FILES) return "A session can contain up to 256 files. Remove files, send smaller batches or send their folder.";
  if (folders > MAX_FOLDERS) return `Send up to ${MAX_FOLDERS} folders at once.`;
  if (files.some((file) => file.error || file.bytes === null)) return "Resolve the file errors before sending.";
  const names = new Set<string>();
  for (const { name, folder } of files) {
    if (folder) continue;
    if (names.has(name)) return `Two files are named “${name}”. Send them separately.`;
    names.add(name);
  }
  if (!recipients) return "Choose at least one device.";
  if (recipients > 32) return "Send to up to 32 devices at once.";
  return null;
}

/** Existing files that prevent a transfer until the user chooses another folder. */
export function takenNote({ resuming, taken_names: [first, ...more] }: IncomingRequest) {
  // A resumed transfer keeps its folder. The engine checks its name again.
  if (resuming || first === undefined) return null;
  const names = more.length ? `“${first}” and ${more.length} more already exist` : `“${first}” already exists`;
  return `${names} in this folder. Existing files are never replaced. Choose another folder.`;
}

/** Changes to a folder that the user has not seen in the queue yet. */
export function skipsMore(shown: SelectedFile[], checked: SelectedFile[]) {
  const known = new Map(shown.map((file) => [file.id, file.folder?.skipped ?? 0]));
  return checked.some((file) => (file.folder?.skipped ?? 0) > (known.get(file.id) ?? 0));
}

/** Saved transfers that the list of transfers already shows as paused or queued. */
export function shownInFeed(snapshot: Pick<Snapshot, "transfers" | "queue"> | null) {
  const paused = snapshot?.transfers.filter((transfer) => transfer.status === "paused") ?? [];
  const queued = snapshot?.queue.filter((item) => item.kind === "resume") ?? [];
  return new Set([...paused, ...queued].map((item) => item.resume_key));
}

const waitingReasons: Record<NonNullable<QueuedTransfer["waiting"]>, string> = {
  device: "The device is not available",
  busy: "The device is busy",
  connection: "Trying to connect again soon",
  session: "Waiting for a free session",
  earlier: "Waiting for earlier transfers",
};

export function queueNote({ state, position, waiting }: Pick<QueuedTransfer, "state" | "position" | "waiting">) {
  if (state === "paused") return "Not sent yet";
  return `Position ${position} · ${waiting ? waitingReasons[waiting] : "Starting soon"}`;
}

/** Reads a limit in MiB/s. An empty field stands for unlimited. */
export function parseLimit(value: string) {
  if (!value.trim()) return null;
  const limit = Number(value);
  if (!Number.isInteger(limit) || limit < 1 || limit > MAX_BANDWIDTH) {
    throw new Error(`A bandwidth limit must be a whole number from 1 to ${MAX_BANDWIDTH} MiB/s. Leave it empty for no limit.`);
  }
  return limit;
}

const phases: Record<NonNullable<Transfer["phase"]>["name"], string> = {
  hashing: "Preparing",
  analysing: "Comparing files",
  copying: "Copying identical files locally",
  verifying: "Verifying",
};

export function transferStatus(transfer: Pick<Transfer, "status" | "awaiting_receiver" | "phase" | "file_count"
  | "percentage" | "direction" | "error">) {
  switch (transfer.status) {
    case "active":
      if (transfer.awaiting_receiver) return "Waiting for approval";
      if (transfer.phase) return phases[transfer.phase.name];
      // The receiver reads a whole folder again before it appears.
      return transfer.file_count !== null && transfer.percentage >= 100 ? "Verifying" : "Transferring";
    case "completed": return "Completed";
    case "interrupted": return "Interrupted";
    case "cancelled": return "Cancelled";
    // Only the sender can pause and resume.
    case "paused": return transfer.direction === "receive" ? "Paused by sender" : "Paused";
    case "failed": return transfer.error === "Transfer rejected by receiver" ? "Rejected by receiver" : "Failed";
  }
}

/** The network carries data only outside the local steps of a folder transfer. */
export function isMoving(transfer: Parameters<typeof transferStatus>[0]) {
  return transferStatus(transfer) === "Transferring";
}

/** The progress of the current step. A step of unknown length has no value. */
export function stepProgress({ phase, percentage, awaiting_receiver }: Pick<Transfer, "phase" | "percentage" | "awaiting_receiver">) {
  if (awaiting_receiver) return null;
  if (!phase) return percentage;
  return phase.total_bytes > 0 ? Math.min(100, phase.done_bytes * 100 / phase.total_bytes) : null;
}

/** How much of the folder did not have to cross the network, in percent. */
export function savedShare(summary: UpdateSummary) {
  const total = summary.identical_bytes + summary.needed_bytes;
  return total ? summary.identical_bytes * 100 / total : 0;
}

export const jobOf = (transferId: string) => transferId.split(":", 1)[0] ?? transferId;

const unfinished: OperationPart["status"][] = ["queued", "paused", "active"];

export interface RecipientProgress {
  peer_id: string;
  parts: { part: OperationPart; transfers: Transfer[]; queued: QueuedTransfer | undefined }[];
  /** One status for all parts, with the unfinished ones first. */
  status: OperationPart["status"];
  progress: number;
}

const statusOrder: OperationPart["status"][] = [
  "active", "paused", "queued", "failed", "interrupted", "cancelled", "completed",
];

/** The transfers of an operation by recipient. */
export function recipientProgress(operation: Operation, { transfers, queue }: Pick<Snapshot, "transfers" | "queue">): RecipientProgress[] {
  return operation.recipients.map((peer_id) => {
    const parts = operation.parts.filter((part) => part.peer_id === peer_id).map((part) => ({
      part,
      transfers: transfers.filter((transfer) => jobOf(transfer.id) === part.id),
      queued: queue.find((item) => item.id === part.id),
    }));
    const progress = parts.reduce((sum, { part, transfers: own }) => {
      if (part.status === "completed") return sum + 100;
      const total = own.reduce((bytes, transfer) => bytes + transfer.total_bytes, 0);
      const done = own.reduce((bytes, transfer) => bytes + transfer.transferred_bytes, 0);
      return sum + (total ? done * 100 / total : 0);
    }, 0);
    return {
      peer_id,
      parts,
      status: statusOrder.find((status) => parts.some(({ part }) => part.status === status)) ?? "cancelled",
      progress: parts.length ? progress / parts.length : 0,
    };
  });
}

export const isUnfinished = (operation: Operation) =>
  operation.parts.some((part) => unfinished.includes(part.status));

export function operationNote(recipients: RecipientProgress[]) {
  const labels: [string, OperationPart["status"][]][] = [
    ["completed", ["completed"]], ["active", ["active"]], ["waiting", ["queued"]], ["paused", ["paused"]],
    ["not completed", ["failed", "interrupted", "cancelled"]],
  ];
  return labels.map(([label, statuses]) => [recipients.filter(({ status }) => statuses.includes(status)).length, label] as const)
    .filter(([count]) => count).map(([count, label]) => `${count} ${label}`).join(" · ");
}

export interface Feed {
  /** Outgoing sessions that have no connection yet. */
  connecting: Job[];
  /** Sessions between two files. */
  idle: TransferSession[];
  running: Operation[];
  active: Transfer[];
  waiting: QueuedTransfer[];
  paused: (Transfer | QueuedTransfer)[];
  /** How many unsent files belong to the card of a paused file, by its saved data. */
  unsent: Map<string | null, number>;
  finished: Operation[];
  recent: Transfer[];
  failures: Job[];
}

/** Arrange everything that is going on. Transfers to several devices appear in their operation. */
export function arrangeFeed({ transfers, jobs, sessions, queue, operations, pending_requests }: Pick<Snapshot,
  "transfers" | "jobs" | "sessions" | "queue" | "operations" | "pending_requests">): Feed {
  const grouped = new Set(operations.map((operation) => operation.id));
  const alone = (item: { operation_id: string | null }) => !item.operation_id || !grouped.has(item.operation_id);
  const single = transfers.filter(alone);
  const active = single.filter((transfer) => transfer.status === "active");

  const resuming = new Set(queue.filter((item) => item.kind === "resume").map((item) => item.resume_key));
  const pausedFiles = single.filter((transfer) => transfer.status === "paused" && !resuming.has(transfer.resume_key));
  const pausedKeys = new Set(pausedFiles.map((transfer) => transfer.resume_key));
  // The unsent files of a paused session belong to the card of its paused file.
  const unsent = new Map(queue.filter((item) => item.state === "paused" && pausedKeys.has(item.resume_key))
    .map((item) => [item.resume_key, item.file_count ?? 1]));

  const groupedJobs = new Set(jobs.filter((job) => !alone(job)).map((job) => job.id));
  const sends = jobs.filter((job) => job.kind === "send" && !groupedJobs.has(job.id));
  const withTransfers = new Set(transfers.map((transfer) => jobOf(transfer.id)));
  const withSessions = new Set(sessions.map((session) => session.job_id));
  const withFiles = new Set([
    ...transfers.filter((transfer) => transfer.status === "active").map((transfer) => transfer.session_id),
    ...pending_requests.map((request) => request.session_id),
  ]);
  const shownError = (job: Job) => transfers.some((transfer) => jobOf(transfer.id) === job.id && transfer.error === job.error);
  return {
    connecting: sends.filter((job) => (job.status === "starting" || job.status === "running")
      && !withTransfers.has(job.id) && !withSessions.has(job.id)),
    idle: sessions.filter((session) => !withFiles.has(session.id) && !groupedJobs.has(session.job_id)),
    running: operations.filter(isUnfinished),
    active,
    // The real order includes the transfers of an operation.
    waiting: queue.filter((item) => item.state === "queued"),
    paused: [...queue.filter((item) => item.state === "paused" && alone(item) && !unsent.has(item.resume_key)), ...pausedFiles],
    unsent,
    finished: operations.filter((operation) => !isUnfinished(operation)).reverse(),
    recent: single.filter((transfer) => transfer.status !== "active" && transfer.status !== "paused").slice(-12).reverse(),
    // The receiver reports its own status outside the transfer list.
    failures: jobs.filter((job) => job.kind !== "server" && !groupedJobs.has(job.id) && job.status === "failed"
      && job.error && !shownError(job)).slice(-6).reverse(),
  };
}
