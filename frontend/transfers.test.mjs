import assert from "node:assert/strict";
import test from "node:test";

import { connectionNotice } from "./src/services/connection.ts";
import { formatBytes, formatEta, formatProgress, formatSpeed, progressValue } from "./src/services/format.ts";
import { authenticatedPeers, findDestination, groupDiscovered, mergeFiles, removeFile, sendBlocker, transferStatus } from "./src/services/transfers.ts";

const file = (id, path, bytes = 0) => ({ id, path, name: "Zażółć.txt", bytes, error: null });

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

test("100 percent remains active until the terminal backend event", () => {
  const transfer = { status: "active", awaiting_receiver: true, percentage: 0 };
  assert.equal(transferStatus(transfer), "Waiting for receiver");
  assert.equal(transferStatus({ ...transfer, awaiting_receiver: false, percentage: 100 }), "Transferring");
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
