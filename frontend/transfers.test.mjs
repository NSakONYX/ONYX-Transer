import assert from "node:assert/strict";
import test from "node:test";

import { connectionNotice } from "./src/services/connection.ts";
import { formatBytes, formatEta, formatFiles, formatFilesDone, formatProgress, formatSpeed, progressValue } from "./src/services/format.ts";
import { authenticatedPeers, findDestination, groupDiscovered, mergeFiles, parseLimit, queueNote, removeFile, sendBlocker, shownInFeed, skipsMore, takenNote, transferStatus } from "./src/services/transfers.ts";

const file = (id, path, bytes = 0) => ({ id, path, name: "Zażółć.txt", bytes, error: null, folder: null });
const folder = (id, skipped = 0) => ({ ...file(id, id, 10), folder: { files: 3, skipped, skipped_paths: [] } });

test("adds one or multiple files, deduplicates aliases and removes by ID", () => {
  const first = file("first", "C:\\A folder\\Zażółć.txt");
  const second = file("second", "/another folder/Zażółć.txt", 5 * 1024 ** 3);
  assert.deepEqual(mergeFiles([], [first]), [first]);
  const files = mergeFiles([first], [first, second]);
  assert.deepEqual(files, [first, second]);
  assert.deepEqual(removeFile(files, "first"), [second]);
  const alias = file("second", "/alias");
  assert.deepEqual(mergeFiles(files, [alias]), [first, alias]);
  const deleted = { ...first, id: first.path, error: "Missing", bytes: null };
  assert.deepEqual(mergeFiles(files, [deleted]), [second, deleted]);
});

test("only paired identities with a local address are selectable", () => {
  const peers = [{ fingerprint: "paired", name: "Trusted" }];
  const device = { peer_id: "paired", name: "UDP label", address: "192.168.1.1:7878", receiver_available: true };
  assert.equal(findDestination("paired", [device], peers), device);
  assert.equal(findDestination("paired", [{ ...device, address: "8.8.8.8:7878" }], peers), undefined);
  assert.equal(findDestination("paired", [device], []), undefined);
  assert.equal(findDestination("paired", [{ ...device, peer_id: "other" }], peers), undefined);
  assert.equal(findDestination("paired", [{ ...device, address: "127.0.0.1:0" }], peers), undefined);
  assert.equal(findDestination("paired", [{ ...device, receiver_available: false }], peers), undefined);
  assert.equal(findDestination("paired", [], peers), undefined);
  assert.equal(sendBlocker("connected", [file("first", "/first")], device), null);
  assert.match(sendBlocker("reconnecting", [file("first", "/first")], device), /backend/);
  assert.match(sendBlocker("connected", [file("first", "/first")], undefined), /paired device/);
  assert.match(sendBlocker("connected", Array(257).fill(file("first", "/first")), device), /256/);
  assert.match(sendBlocker("connected", [{ ...file("first", "/first"), error: "Missing" }], device), /file errors/);
});

test("files with the same name need separate sessions", () => {
  const device = { peer_id: "paired", name: "UDP label", address: "192.168.1.1:7878", receiver_available: true };
  const named = (id, name) => ({ ...file(id, id), name });
  const same = [named("/a/notes.txt", "notes.txt"), named("/b/notes.txt", "notes.txt")];
  assert.match(sendBlocker("connected", same, device), /named “notes.txt”/);
  assert.equal(sendBlocker("connected", [same[0], named("/b/Notes.txt", "Notes.txt")], device), null);
  // A folder arrives in its own session and gets a free name.
  assert.equal(sendBlocker("connected", [same[0], { ...folder("b"), name: "notes.txt" }], device), null);
});

test("existing files are named until another folder is chosen", () => {
  assert.equal(takenNote({ resuming: false, taken_names: [] }), null);
  assert.match(takenNote({ resuming: false, taken_names: ["a"] }), /^“a” already exists in this folder/);
  assert.match(takenNote({ resuming: false, taken_names: ["a", "b", "c"] }), /^“a” and 2 more already exist in/);
  assert.equal(takenNote({ resuming: true, taken_names: ["a"] }), null);
});

test("folders are sent beside files, each in its own session", () => {
  const device = { peer_id: "paired", name: "UDP label", address: "192.168.1.1:7878", receiver_available: true };
  const mixed = mergeFiles([file("first", "/first")], [folder("a"), folder("b")]);
  assert.equal(mixed.length, 3);
  // Sessions above the limit wait in the queue.
  assert.equal(sendBlocker("connected", mixed, device), null);
  const folders = Array.from({ length: 17 }, (_, index) => folder(`${index}`));
  assert.equal(sendBlocker("connected", folders.slice(1), device), null);
  assert.match(sendBlocker("connected", folders, device), /up to 16 folders/);
  // The number of files in a folder does not count towards a session of files.
  const loose = Array.from({ length: 256 }, (_, index) => ({ ...file(`${index}`, `/${index}`), name: `${index}` }));
  assert.equal(sendBlocker("connected", [...loose, folder("a")], device), null);

  assert.equal(skipsMore([folder("a", 1)], [folder("a", 1)]), false);
  assert.equal(skipsMore([folder("a", 1)], [folder("a", 2)]), true);
  assert.equal(skipsMore(mixed, mixed), false);
  assert.equal(formatFiles(1), "1 file");
  assert.equal(formatFiles(12000), "12,000 files");
  assert.equal(formatFilesDone(1500, 12000), "1,500 / 12,000 files");
});

test("formats zero, large files and invalid progress measurements", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(5 * 1024 ** 3), "5 GiB");
  assert.equal(formatBytes(1024 ** 4), "1 TiB");
  assert.equal(formatBytes(Infinity), "—");
  assert.equal(formatBytes(undefined), "—");
  assert.equal(formatSpeed(0), "0 B/s");
  assert.equal(formatSpeed(1024), "1 KiB/s");
  assert.equal(formatEta(-1, 150), "—");
  assert.equal(formatEta(null, 150), "—");
  assert.equal(formatEta(25, 0), "—");
  assert.equal(formatEta(3650, 1000), "1 h 1 min");
  assert.equal(formatProgress(0), "0%");
  assert.equal(formatProgress(NaN), "—");
  assert.equal(progressValue(101), 100);
});

test("paused and queued transfers are told apart and shown once", () => {
  const transfer = { direction: "send", status: "paused", resume_key: "s-1", file_count: null, error: null };
  assert.equal(transferStatus(transfer), "Paused");
  assert.equal(transferStatus({ ...transfer, direction: "receive" }), "Paused by sender");
  assert.equal(transferStatus({ ...transfer, status: "interrupted" }), "Interrupted");
  assert.equal(transferStatus({ ...transfer, status: "cancelled" }), "Cancelled");

  const queued = { state: "queued", kind: "resume", position: 2, waiting: "session", resume_key: "s-2" };
  assert.equal(queueNote(queued), "Position 2 · Waiting for a free session");
  assert.equal(queueNote({ ...queued, waiting: "device" }), "Position 2 · Waiting for the device");
  assert.equal(queueNote({ ...queued, state: "paused", position: null, waiting: null }), "Not sent yet");
  const interrupted = { ...transfer, status: "interrupted", resume_key: "s-3" };
  const rest = { ...queued, state: "paused", kind: "files", resume_key: "s-4" };
  assert.deepEqual(
    [...shownInFeed({ transfers: [transfer, interrupted], queue: [queued, rest] })], ["s-1", "s-2"],
  );
  assert.equal(shownInFeed(null).size, 0);
});

test("bandwidth limits are optional whole numbers", () => {
  assert.equal(parseLimit(""), null);
  assert.equal(parseLimit(" "), null);
  assert.equal(parseLimit("25"), 25);
  for (const invalid of ["0", "-1", "1.5", "10001", "fast"]) {
    assert.throws(() => parseLimit(invalid), /whole number from 1 to 10000/);
  }
});

test("100 percent remains active until the terminal backend event", () => {
  const transfer = { status: "active", awaiting_receiver: true, percentage: 0, file_count: null };
  assert.equal(transferStatus(transfer), "Waiting for receiver");
  assert.equal(transferStatus({ ...transfer, awaiting_receiver: false, percentage: 100 }), "Transferring");
  assert.equal(transferStatus({ ...transfer, awaiting_receiver: false, percentage: 100, file_count: 3 }), "Verifying");
  assert.equal(transferStatus({ ...transfer, status: "completed" }), "Completed");
  assert.equal(transferStatus({ ...transfer, status: "failed", error: "Transfer rejected by receiver" }), "Rejected by receiver");
  assert.equal(transferStatus({ ...transfer, status: "interrupted" }), "Interrupted");
  assert.equal(transferStatus({ ...transfer, status: "cancelled" }), "Cancelled");
});


test("discovery groups observations by fingerprint and keeps all usable addresses", () => {
  const trusted = [{ fingerprint: "a", name: "Same name" }, { fingerprint: "b", name: "Same name" }];
  const reports = [
    { peer_id: "a", name: "UDP label", address: "192.168.1.7:7878", receiver_available: true },
    { peer_id: "a", name: "UDP label", address: "192.168.1.5:7878", receiver_available: true },
    { peer_id: "b", name: "UDP label", address: "192.168.1.9:7878", receiver_available: true },
  ];
  const grouped = groupDiscovered([...reports, reports[0]]);
  assert.equal(grouped.size, 2);
  assert.deepEqual(grouped.get("a"), reports.slice(0, 2));
  assert.equal(findDestination("a", reports, trusted), reports[0]);
  assert.equal(findDestination("a", reports, trusted, reports[1].address), reports[1]);
  assert.equal(findDestination("a", [reports[1], reports[2]], trusted, reports[0].address), reports[1]);
  assert.equal(findDestination("a", reports, [trusted[1]]), undefined);
  assert.equal(findDestination("a", [{ ...reports[0], address: "8.8.8.8:7878" }], trusted), undefined);
});


test("only live authenticated transfer activity confirms a peer", () => {
  const jobs = [{ id: "job", kind: "send", peer_id: "outgoing" }];
  assert.deepEqual([...authenticatedPeers({
    jobs,
    pending_requests: [{ peer_id: "incoming-request" }],
    transfers: [
      { id: "job:1", status: "active", peer_id: null },
      { id: "receiver:2", status: "active", peer_id: "incoming-file" },
      { id: "old:3", status: "completed", peer_id: "historical" },
    ],
  })], ["incoming-request", "outgoing", "incoming-file"]);
  assert.equal(authenticatedPeers({ jobs, pending_requests: [], transfers: [] }).size, 0);
});

test("the connection status is hidden while connected and offers a restart after a failure", () => {
  assert.equal(connectionNotice({ status: "connected", message: null }), null);
  for (const status of ["starting", "reconnecting", "disconnected"]) {
    const notice = connectionNotice({ status, message: null });
    assert.ok(notice.text);
    assert.equal(notice.failed, false);
  }
  const reason = "The local backend exited. You can restart it.";
  assert.deepEqual(connectionNotice({ status: "error", message: reason }), { text: reason, failed: true });
  assert.ok(connectionNotice({ status: "error", message: null }).text);
});
