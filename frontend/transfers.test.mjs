import assert from "node:assert/strict";
import test from "node:test";

import { connectionNotice } from "./src/services/connection.ts";
import { byteAxis, countAxis, labelledPeriods, periodLabel } from "./src/services/charts.ts";
import {
  deviceNames, groupNote, olderNote, pairedDevices, parseSize, recipientNote, searchDevices, splitSize, toggleRecipients,
} from "./src/services/devices.ts";
import { formatBytes, formatDuration, formatEta, formatFiles, formatFilesDone, formatProgress, formatSpeed, progressValue } from "./src/services/format.ts";
import { elapsedSeconds, emptyFilter, historyType, isFiltered } from "./src/services/history.ts";
import { builtInPresets, includesRules, noRules, parseRules, ruleSummary, toggleRules } from "./src/services/exclusions.ts";
import { addSpeed, explainProblem, likelyLimit, linkHealth, linkLimits, linkSigns, noSpeeds, stabilityLabel } from "./src/services/link.ts";
import { qrPath } from "./src/services/qr.ts";
import { isOpenRequest, selectionNote } from "./src/services/requests.ts";
import { MAX_SAMPLES, SpeedLog } from "./src/services/speed.ts";
import { activitiesOf, busiest, formatStage, liveStages, stagesOf } from "./src/services/steps.ts";
import {
  arrangeFeed, authenticatedPeers, groupDiscovered, isMoving, isUnfinished, localCandidates, mergeFiles, operationNote, parseLimit,
  queueNote, recipientProgress, removeFile, savedShare, sendBlocker, shownInFeed, skipsMore, stepProgress, takenNote, transferStatus,
} from "./src/services/transfers.ts";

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

const peers = [{ fingerprint: "a", name: "LAPTOP" }, { fingerprint: "b", name: "DESKTOP" }, { fingerprint: "c", name: "NAS" }];
const profile = (fingerprint, changes = {}) => ({ fingerprint, alias: null, favorite: false, address: null, folder_updates: null, ...changes });
const announced = (peer_id, address, changes = {}) => ({ peer_id, name: "UDP label", address, receiver_available: true, ...changes });
const state = (changes = {}) => ({
  devices: [], device_profiles: [], jobs: [], transfers: [], sessions: [], queue: [], operations: [], pending_requests: [],
  settings: { automatic_discovery: true }, ...changes,
});

test("a transfer needs valid files and at least one device", () => {
  assert.equal(sendBlocker("connected", [file("first", "/first")], 1), null);
  assert.match(sendBlocker("reconnecting", [file("first", "/first")], 1), /backend/);
  assert.match(sendBlocker("connected", [], 1), /Add files/);
  assert.match(sendBlocker("connected", [file("first", "/first")], 0), /at least one device/);
  assert.match(sendBlocker("connected", [file("first", "/first")], 33), /up to 32 devices/);
  assert.match(sendBlocker("connected", Array(257).fill(file("first", "/first")), 1), /256/);
  assert.match(sendBlocker("connected", [{ ...file("first", "/first"), error: "Missing" }], 1), /file errors/);
});

test("only trusted devices are listed, and only a local address makes them available", () => {
  const found = (devices, changes) => pairedDevices(peers.slice(0, 1), state({ devices, ...changes }))[0];
  assert.equal(found([announced("a", "192.168.1.1:7878")]).availability, "available");
  assert.equal(found([announced("a", "8.8.8.8:7878")]).availability, "not_receiving");
  assert.equal(found([announced("a", "192.168.1.1:7878", { receiver_available: false })]).availability, "not_receiving");
  assert.equal(found([announced("other", "192.168.1.1:7878")]).availability, "away");
  // Without discovery, a missing announcement says nothing.
  assert.equal(found([], { settings: { automatic_discovery: false } }).availability, "unknown");
  assert.equal(found([], { device_profiles: [profile("a", { address: "192.168.1.7:7878" })] }).address, "192.168.1.7:7878");
  assert.deepEqual(pairedDevices([], state({ devices: [announced("a", "192.168.1.1:7878")] })), []);
});

test("favorites come first, and an alias never hides the real name", () => {
  const devices = pairedDevices(peers, state({
    devices: [announced("b", "192.168.1.2:7878")],
    device_profiles: [profile("c", { favorite: true, alias: "Backup" }), profile("gone", { alias: "Removed" })],
  }));
  assert.deepEqual(devices.map((device) => device.name), ["Backup", "DESKTOP", "LAPTOP"]);
  assert.equal(devices[0].realName, "NAS");
  assert.deepEqual(searchDevices(devices, "nas").map((device) => device.fingerprint), ["c"]);
  assert.deepEqual(searchDevices(devices, " BACK ").map((device) => device.fingerprint), ["c"]);
  assert.deepEqual([...deviceNames(peers, [profile("c", { alias: "Backup" }), profile("gone", { alias: "Removed" })])],
    [["a", "LAPTOP"], ["b", "DESKTOP"], ["c", "Backup"]]);
});

test("devices and groups select every recipient once", () => {
  assert.deepEqual(toggleRecipients(["a"], ["a", "b"]), ["a", "b"]);
  assert.deepEqual(toggleRecipients(["a", "b", "c"], ["a", "b"]), ["c"]);
  assert.deepEqual(toggleRecipients([], ["a"]), ["a"]);
  const devices = pairedDevices(peers, state({ devices: [announced("a", "192.168.1.1:7878")],
    device_profiles: [profile("b", { folder_updates: false })] }));
  assert.equal(groupNote({ id: "1", name: "Office", members: ["a", "b"] }, devices), "2 devices · 1 available");
  assert.equal(groupNote({ id: "1", name: "Office", members: [] }, devices), "No devices");
  const [available, ...rest] = devices;
  assert.equal(recipientNote([available]), null);
  assert.match(recipientNote([available, rest[0]]), /DESKTOP is not available now/);
  assert.match(recipientNote(devices), /^2 devices are not available/);
  assert.match(olderNote(devices), /^DESKTOP did not support/);
  assert.equal(olderNote([available]), null);
});

test("size limits have a unit and a range", () => {
  assert.equal(parseSize("1.5", "GiB"), 1.5 * 1024 ** 3);
  assert.deepEqual(splitSize(1024 ** 3), { value: "1", unit: "GiB" });
  assert.deepEqual(splitSize(200 * 1024 ** 2), { value: "200", unit: "MiB" });
  for (const [value, unit] of [["", "MiB"], ["0", "MiB"], ["-1", "GiB"], ["1025", "GiB"], ["many", "MiB"]]) {
    assert.throws(() => parseSize(value, unit), /between 1 MiB and 1024 GiB/);
  }
});

test("files with the same name need separate sessions", () => {
  const named = (id, name) => ({ ...file(id, id), name });
  const same = [named("/a/notes.txt", "notes.txt"), named("/b/notes.txt", "notes.txt")];
  assert.match(sendBlocker("connected", same, 1), /named “notes.txt”/);
  assert.equal(sendBlocker("connected", [same[0], named("/b/Notes.txt", "Notes.txt")], 1), null);
  // A folder arrives in its own session and gets a free name.
  assert.equal(sendBlocker("connected", [same[0], { ...folder("b"), name: "notes.txt" }], 1), null);
});

test("existing files are named until another folder is chosen", () => {
  assert.equal(takenNote({ resuming: false, taken_names: [] }), null);
  assert.match(takenNote({ resuming: false, taken_names: ["a"] }), /^“a” already exists in this folder/);
  assert.match(takenNote({ resuming: false, taken_names: ["a", "b", "c"] }), /^“a” and 2 more already exist in/);
  assert.equal(takenNote({ resuming: true, taken_names: ["a"] }), null);
});

test("folders are sent beside files, each in its own session", () => {
  const mixed = mergeFiles([file("first", "/first")], [folder("a"), folder("b")]);
  assert.equal(mixed.length, 3);
  // Sessions above the limit wait in the queue.
  assert.equal(sendBlocker("connected", mixed, 1), null);
  const folders = Array.from({ length: 17 }, (_, index) => folder(`${index}`));
  assert.equal(sendBlocker("connected", folders.slice(1), 1), null);
  assert.match(sendBlocker("connected", folders, 1), /up to 16 folders/);
  // The number of files in a folder does not count towards a session of files.
  const loose = Array.from({ length: 256 }, (_, index) => ({ ...file(`${index}`, `/${index}`), name: `${index}` }));
  assert.equal(sendBlocker("connected", [...loose, folder("a")], 1), null);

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
  assert.equal(queueNote({ ...queued, waiting: "device" }), "Position 2 · The device is not available");
  assert.equal(queueNote({ ...queued, waiting: "earlier" }), "Position 2 · Waiting for earlier transfers");
  assert.equal(queueNote({ ...queued, waiting: null }), "Position 2 · Starting soon");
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
  assert.equal(transferStatus(transfer), "Waiting for approval");
  assert.equal(transferStatus({ ...transfer, awaiting_receiver: false, percentage: 100 }), "Transferring");
  assert.equal(transferStatus({ ...transfer, awaiting_receiver: false, percentage: 100, file_count: 3 }), "Verifying");
  assert.equal(transferStatus({ ...transfer, status: "completed" }), "Completed");
  assert.equal(transferStatus({ ...transfer, status: "failed", error: "Transfer rejected by receiver" }), "Rejected by receiver");
  assert.equal(transferStatus({ ...transfer, status: "interrupted" }), "Interrupted");
  assert.equal(transferStatus({ ...transfer, status: "cancelled" }), "Cancelled");
});


test("discovery groups observations by fingerprint and keeps all usable addresses", () => {
  const reports = [
    { peer_id: "a", name: "UDP label", address: "192.168.1.7:7878", receiver_available: true },
    { peer_id: "a", name: "UDP label", address: "192.168.1.5:7878", receiver_available: true },
    { peer_id: "b", name: "UDP label", address: "192.168.1.9:7878", receiver_available: true },
  ];
  const grouped = groupDiscovered([...reports, reports[0]]);
  assert.equal(grouped.size, 2);
  assert.deepEqual(grouped.get("a"), reports.slice(0, 2));
  assert.deepEqual(localCandidates("a", reports), reports.slice(0, 2));
  assert.deepEqual(localCandidates("a", [{ ...reports[0], address: "8.8.8.8:7878" }]), []);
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

const running = (changes) => ({
  id: "job:1", session_id: "session", resume_key: null, filename: "a.txt", direction: "send", peer: "LAPTOP", peer_id: "a",
  total_bytes: 100, transferred_bytes: 40, percentage: 40, speed_bps: 5, status: "active", error: null, awaiting_receiver: false,
  file_count: null, operation_id: null, phase: null, ...changes,
});

test("local steps of a folder update never look like a network transfer", () => {
  const copying = running({ file_count: 3, phase: { name: "copying", done_bytes: 30, total_bytes: 60 } });
  assert.equal(transferStatus(copying), "Copying identical files locally");
  assert.equal(isMoving(copying), false);
  assert.equal(stepProgress(copying), 50);
  assert.equal(stepProgress({ ...copying, phase: { name: "analysing", done_bytes: 0, total_bytes: 0 } }), null);
  assert.equal(stepProgress(running()), 40);
  assert.equal(isMoving(running()), true);
  assert.equal(isMoving(running({ awaiting_receiver: true })), false);
  assert.equal(savedShare({ identical_bytes: 75, needed_bytes: 25 }), 75);
  assert.equal(savedShare({ identical_bytes: 0, needed_bytes: 0 }), 0);

  const log = new SpeedLog();
  log.record([copying], 0);
  assert.deepEqual(log.get("job:1"), []);
  for (let second = 0; second < MAX_SAMPLES + 5; second += 1) log.record([running()], second * 1000);
  log.record([running()], (MAX_SAMPLES + 4) * 1000 + 100);
  assert.equal(log.get("job:1").length, MAX_SAMPLES);
  assert.equal(log.get("job:1").at(-1).time, (MAX_SAMPLES + 4) * 1000);
  log.record([], 0);
  assert.deepEqual(log.get("job:1"), []);
});

test("transfers to several devices appear once, in their operation", () => {
  const part = (id, peer_id, status) => ({ id, peer_id, kind: "files", mode: null, filename: "a.txt", status, error: null });
  const operation = {
    id: "operation", label: "a.txt", recipients: ["a", "b", "c"], update: false,
    parts: [part("one", "a", "active"), part("two", "b", "queued"), part("three", "c", "completed")],
  };
  const queued = { id: "two", state: "queued", kind: "files", resume_key: null, operation_id: "operation" };
  const alone = running({ id: "other:1", session_id: "other" });
  const snapshot = state({
    operations: [operation],
    transfers: [running({ id: "one:1", operation_id: "operation" }), alone],
    jobs: [
      { id: "one", kind: "send", status: "running", operation_id: "operation" },
      { id: "new", kind: "send", status: "starting", operation_id: null },
    ],
    sessions: [{ id: "session", job_id: "one" }, { id: "other", job_id: "other" }],
    queue: [queued],
  });
  const feed = arrangeFeed(snapshot);
  assert.deepEqual(feed.running, [operation]);
  assert.deepEqual(feed.active, [alone]);
  assert.deepEqual(feed.waiting, [queued]);
  assert.deepEqual(feed.connecting.map((job) => job.id), ["new"]);
  assert.deepEqual(feed.idle, []);
  assert.deepEqual(feed.finished, []);

  const recipients = recipientProgress(operation, snapshot);
  assert.deepEqual(recipients.map(({ status, progress }) => [status, progress]), [["active", 40], ["queued", 0], ["completed", 100]]);
  assert.equal(operationNote(recipients), "1 completed · 1 active · 1 waiting");
  assert.equal(isUnfinished(operation), true);
  // A dismissed operation leaves its transfers in the list.
  assert.equal(arrangeFeed({ ...snapshot, operations: [] }).active.length, 2);
});

test("a paused session shows its unsent files with the paused file", () => {
  const paused = running({ status: "paused", resume_key: "s-1", session_id: null });
  const rest = { id: "rest", state: "paused", kind: "files", resume_key: "s-1", file_count: 4, operation_id: null };
  const other = { ...rest, id: "other", resume_key: null };
  const feed = arrangeFeed(state({ transfers: [paused], queue: [rest, other] }));
  assert.deepEqual(feed.paused, [other, paused]);
  assert.equal(feed.unsent.get("s-1"), 4);
  assert.deepEqual(feed.waiting, []);
});

test("history entries without a measurement stay empty", () => {
  assert.equal(elapsedSeconds({ started_at: "2026-01-01T10:00:00+00:00", finished_at: "2026-01-01T11:01:05+00:00" }), 3665);
  assert.equal(elapsedSeconds({ started_at: "2026-01-01T10:00:00+00:00", finished_at: null }), null);
  assert.equal(formatDuration(3665), "1 h 1 min 5 s");
  assert.equal(formatDuration(null), "—");
  assert.equal(historyType({ mode: "update", file_count: 2 }), "Smart Folder Update");
  assert.equal(historyType({ mode: null, file_count: null }), "File");
  assert.equal(isFiltered(emptyFilter), false);
  assert.equal(isFiltered({ ...emptyFilter, first: "2026-01-01" }), true);
});

test("chart axes cover their values with round labels", () => {
  assert.deepEqual(countAxis(0).values, [0, 1]);
  assert.deepEqual(countAxis(7).values, [0, 2, 4, 6, 8]);
  assert.deepEqual(byteAxis(0).labels, ["0", "1 MiB"]);
  for (const maximum of [1, 900, 1500, 1024 ** 2, 3.7 * 1024 ** 3, 12 * 1024 ** 4]) {
    const { values, labels } = byteAxis(maximum);
    assert.ok(values.at(-1) >= maximum && values.length <= 7, `${maximum}: ${values}`);
    assert.equal(new Set(labels).size, labels.length);
  }
  assert.match(byteAxis(3.7 * 1024 ** 3).labels.at(-1), /GiB$/);
  assert.equal(periodLabel("2026-12-25T09", "hour"), "09:00");
  assert.equal(periodLabel("2026-12", "month"), "Dec 2026");
  assert.equal(periodLabel("2026-12-25", "day"), "Dec 25");
  assert.deepEqual(labelledPeriods(4, 1000), [0, 1, 2, 3]);
  assert.ok(labelledPeriods(30, 600).length <= 9);
});

test("a problem of the connection is told apart from a refused speed test", () => {
  const remote = { app: "1", platform: "linux", protocols: [], send_limit: null, receive_limit: null };
  const report = (code, changes = {}) => ({ remote: null, problem: code && { code, message: "" }, ...changes });
  assert.equal(linkHealth(false, null), "unknown");
  assert.equal(linkHealth(true, null), "checking");
  assert.equal(linkHealth(false, report("timeout")), "problem");
  assert.equal(linkHealth(false, report(null, { remote })), "secure");
  assert.equal(linkHealth(false, report("declined", { remote })), "secure");
  assert.equal(linkHealth(false, report("identity", { remote })), "problem");
  // An older device cannot answer, but nothing is wrong with it.
  assert.equal(linkHealth(false, report("older_version")), "unknown");
  assert.equal(explainProblem({ code: "something new", message: "" }).serious, true);
  assert.ok(explainProblem({ code: "timeout", message: "" }).causes.length > 1);
});

test("the likely limit of a transfer needs a measured network", () => {
  const speed = (average_bps) => ({ upload: { average_bps }, download: { average_bps } });
  const local = { read_bps: 400, write_bps: 50, hash_bps: 300, read_cached: false };
  const open = { upload: null, download: null };
  assert.equal(likelyLimit("upload", null, local, open), null);
  assert.equal(likelyLimit("upload", speed(100), null, open), "network");
  assert.equal(likelyLimit("upload", speed(350), local, open), "hash");
  assert.equal(likelyLimit("download", speed(100), local, open), "write");
  assert.equal(likelyLimit("download", speed(95), local, { upload: null, download: 100 }), "bandwidth");
  // A value from memory says nothing about the storage.
  assert.equal(likelyLimit("upload", speed(100), { ...local, read_bps: 60, read_cached: true }, open), "network");
  assert.deepEqual(
    linkLimits({ send_limit: 10, receive_limit: null }, { send_limit: 7, receive_limit: 20 }), { upload: 10, download: 7 },
  );
  assert.equal(stabilityLabel(93.4), "Steady (93%)");
  assert.equal(stabilityLabel(null), null);
});

test("the speeds of a running test are bounded and keep their direction", () => {
  let speeds = noSpeeds;
  for (let count = 0; count < 200; count++) speeds = addSpeed(speeds, { stage: "upload", current_bps: 5 });
  assert.deepEqual([speeds.upload.length, speeds.download.length], [80, 0]);
  assert.equal(addSpeed(speeds, { stage: "checking", current_bps: 5 }), speeds);
});

test("only measured stages are listed, and parallel work is kept apart", () => {
  const steps = { scan_ms: 20, wait_ms: 3000, transfer_ms: 4000, verify_ms: 0, total_ms: 7100, during: { network_ms: 3500, read_ms: 900 } };
  assert.deepEqual(stagesOf(steps).map(({ label }) => label), ["Scanning", "Waiting for approval", "Transferring", "Verifying"]);
  assert.deepEqual(activitiesOf(steps.during).map(({ ms }) => ms), [3500, 900]);
  assert.equal(busiest(steps), "the network");
  assert.equal(busiest({ ...steps, transfer_ms: 200 }), null);
  assert.deepEqual([0.2, 999, 1500, 75_000, 3_720_000].map(formatStage), ["<1 ms", "999 ms", "1.5 s", "1 min 15 s", "1 h 2 min"]);
  const live = (changes) => liveStages({
    status: "active", awaiting_receiver: false, phase: null, mode: null, percentage: 40, direction: "send", ...changes,
  }).find(({ state }) => state === "current").label;
  assert.equal(live({}), "Transferring");
  assert.equal(live({ awaiting_receiver: true }), "Waiting for approval");
  assert.equal(live({ phase: { name: "hashing" } }), "Preparing");
  assert.equal(live({ percentage: 100 }), "Verifying");
});

test("exclusion presets are added and removed without other rules", () => {
  const rust = builtInPresets[0].content;
  const own = { ...noRules, directories: ["Target", "private"], extensions: [".log"] };
  assert.ok(includesRules(own, rust));
  assert.deepEqual(toggleRules(own, rust), { ...own, directories: ["private"] });
  assert.deepEqual(toggleRules(noRules, rust), rust);
  assert.deepEqual(parseRules(" a, B\nb,, c "), ["a", "B", "c"]);
  assert.equal(ruleSummary(noRules), "Nothing is left out");
  assert.equal(ruleSummary(own), "Target/, private/, *.log");
});

test("skipped files are never called sent", () => {
  const chosen = { offered_files: 25, accepted_files: 8, accepted_bytes: 1024 };
  assert.equal(selectionNote(chosen, "send"), "The receiver accepted 8 of 25 files (1 KiB). 17 files were not sent.");
  assert.match(selectionNote({ ...chosen, accepted_files: 24 }, "receive"), /1 file was not transferred/);
  assert.ok(isOpenRequest({ status: "pending" }));
  assert.ok(!isOpenRequest({ status: "withdrawn" }));
});

test("only unusual measurements of a connection are pointed out", () => {
  const latency = (median_ms, jitter_ms) => ({ median_ms, jitter_ms, min_ms: 1, max_ms: 90, samples: 11 });
  const speed = (upload, download) => ({ upload: { stability: upload }, download: { stability: download } });
  assert.deepEqual(linkSigns(null, null, null), []);
  assert.deepEqual(linkSigns(latency(4, 3), speed(95, null), { free_bytes: 9e9 }), []);
  assert.match(linkSigns(latency(60, 30), null, null).join(), /takes long to answer/);
  assert.match(linkSigns(latency(5, 30), null, null).join(), /response time varies/);
  assert.match(linkSigns(null, speed(40, 30), null).join(), /the upload and the download varied/);
  assert.match(linkSigns(null, null, { free_bytes: 5e8 }).join(), /little free space/);
});

test("a QR code is drawn without gaps", () => {
  assert.equal(qrPath([[true, true, false], [false, false, false], [true, false, true]]), "M0 0h2v1h-2zM0 2h1v1h-1zM2 2h1v1h-1z");
});
