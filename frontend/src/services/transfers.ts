import type { BackendStatus, Device, IncomingRequest, Peer, QueuedTransfer, SelectedFile, Snapshot, Transfer } from "../types/backend";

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

export function findDestination(fingerprint: string, devices: Device[], peers: Peer[], address?: string) {
  if (!peers.some((peer) => peer.fingerprint === fingerprint)) return undefined;
  const candidates = localCandidates(fingerprint, devices);
  return candidates.find((candidate) => candidate.address === address) ?? candidates[0];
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
export function sendBlocker(status: BackendStatus, files: SelectedFile[], device: Device | undefined) {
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
  if (!device) return "Choose a paired device with a discovered local address.";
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

export function queueNote({ state, position, waiting }: QueuedTransfer) {
  if (state === "paused") return "Not sent yet";
  const reason = waiting === "device" ? "Waiting for the device"
    : waiting === "session" ? "Waiting for a free session" : "Starting soon";
  return `Position ${position} · ${reason}`;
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

export function transferStatus(transfer: Transfer) {
  switch (transfer.status) {
    case "active":
      if (transfer.awaiting_receiver) return "Waiting for receiver";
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
