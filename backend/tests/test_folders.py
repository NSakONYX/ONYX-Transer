import hashlib
import json
import os
import shutil
import socket
import ssl
import struct
import time
import unittest
from contextlib import contextmanager

from backend.config import ENGINE_PATH
from backend.security import DeviceSecurity
from backend.tests import test_resume
from backend.tests.test_cancellation import read_exact, tls_context
from backend.tests.test_desktop import request, wait_for
from backend.tests.test_resume import RECEIPT_PROTOCOL, RECEIVER_PORT, sever_after

FOLDER_PROTOCOL = "onyx-folders/1"
REJECTED, READY, COMPLETE, INCOMPATIBLE, UNAVAILABLE, INVALID = (bytes([i]) for i in range(6))
NAME_COLLISION, DISK_FULL, WORKING = b"\x07", b"\x08", b"\x09"
EMPTY_HASH = hashlib.sha256(b"").digest()
MIB = 1024 * 1024


def digest(data):
    return hashlib.sha256(data).digest()


def tree(root):
    """Every path below a folder, with the digest and the time of each file."""
    result = {}
    for directory, folders, files in os.walk(root):
        base = os.path.relpath(directory, root).replace(os.sep, "/")
        for name in folders:
            result[f"{base}/{name}"] = None
        for name in files:
            path = os.path.join(directory, name)
            with open(path, "rb") as file:
                content = hashlib.file_digest(file, "sha256").hexdigest()
            result[f"{base}/{name}"] = content, os.stat(path).st_mtime_ns // 1_000_000
    return result


def manifest(entries, root="Wire"):
    """Encode entries as they are. A file is a pair of a path and its content."""

    def text(value):
        value = value if isinstance(value, bytes) else value.encode()
        return struct.pack(">H", len(value)) + value

    data = text(root) + struct.pack(">I", len(entries))
    for entry in entries:
        if isinstance(entry, tuple):
            path, content = entry
            data += b"\x01" + text(path) + struct.pack(">Qq", len(content), 1_600_000_000_000)
        else:
            data += b"\x00" + text(entry)
    return data


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class FolderTests(unittest.TestCase):
    setUp = test_resume.ResumeTests.setUp
    managed = test_resume.ResumeTests.managed
    start_receiver = test_resume.ResumeTests.start_receiver
    approval = test_resume.ResumeTests.approval
    accept = test_resume.ResumeTests.accept
    entries = test_resume.ResumeTests.entries
    state_until = test_resume.ResumeTests.state_until

    def send(self, api, folders, files=(), address=f"127.0.0.1:{RECEIVER_PORT}"):
        code, response = api("transfers/send", {
            "address": address,
            "peer_id": api("identity")[1]["fingerprint"],
            "files": [str(path) for path in files],
            "folders": [str(path) for path in folders],
        })
        self.assertEqual(code, 202, response)
        return response["job_ids"]

    def make_folder(self, name="Project (1)"):
        source = self.root / "outgoing" / name
        (source / "src/deep/empty").mkdir(parents=True)
        (source / "empty").mkdir()
        (source / ".gitignore").write_bytes(b"target\n")
        (source / "src/Zażółć gęślą.txt").write_bytes("jaźń".encode())
        (source / "src/no content.bin").write_bytes(b"")
        # Large enough for a checkpoint inside the file.
        (source / "src/deep/large.bin").write_bytes(os.urandom(12 * MIB + 17))
        for index in range(60):
            (source / f"src/{index:03}.dat").write_bytes(os.urandom(index * 500))
        os.utime(source / ".gitignore", (1_500_000_000, 1_500_000_000))
        return source

    def finished(self, api, direction, status="completed"):
        return api(f"history?direction={direction}&status={status}")[1]["items"]

    def staging(self):
        return list(self.destination.glob(".onyx-*")) if self.destination.exists() else []

    @contextmanager
    def wire_session(self, *, context=None):
        context = context or tls_context(self.profile)
        context.set_alpn_protocols([RECEIPT_PROTOCOL, FOLDER_PROTOCOL])
        with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                self.assertEqual(peer.selected_alpn_protocol(), FOLDER_PROTOCOL)
                peer.sendall(b"ONB6\0\x01")
                self.assertEqual(read_exact(peer, 1), READY)
                yield peer

    def offer(self, peer, data, transfer_id, resume=False, sha256=None):
        peer.sendall(transfer_id + (sha256 or digest(data)) + bytes([resume]))
        status = read_exact(peer, 1)
        if status == READY:
            peer.sendall(struct.pack(">I", len(data)) + data)
        return status

    def status(self, peer):
        while (status := read_exact(peer, 1)) == WORKING:
            pass
        return status

    def position(self, peer):
        self.assertEqual(self.status(peer), READY)
        files, offset = struct.unpack(">IQ", read_exact(peer, 12))
        return files, offset, read_exact(peer, 32)

    def test_a_folder_and_files_arrive_intact_with_one_approval_each(self):
        source = self.make_folder()
        loose = self.root / "loose.bin"
        loose.write_bytes(os.urandom(300_000))
        existing = self.destination / source.name
        existing.mkdir(parents=True)
        (existing / "mine.txt").write_bytes(b"keep")
        with self.managed() as (api, websocket, _):
            self.start_receiver(api)
            # One session for the files and one for every folder.
            jobs = self.send(api, [source], [loose])
            self.assertEqual(len(jobs), 2)
            pending = self.approval(api, source.name)
            self.assertEqual(pending["file_count"], 64)
            self.assertEqual(pending["saved_name"], f"{source.name} (2)")
            self.assertFalse(pending["resuming"])
            self.assertIsNone(self.approval(api, loose.name)["file_count"])
            self.assertFalse(self.staging())
            self.accept(api, pending)
            self.accept(api, self.approval(api, loose.name))
            state = self.state_until(websocket, lambda state: sum(
                row["status"] == "completed" for row in state["transfers"]
            ) == 4)
            self.assertFalse(state["resume_entries"])
            rows = {
                (row["direction"], row["file_count"]): row for row in state["transfers"]
            }
            size = sum(path.stat().st_size for path in source.rglob("*") if path.is_file())
            for direction in ("send", "receive"):
                row = rows[direction, 64]
                self.assertEqual((row["files_done"], row["total_bytes"]), (64, size))
                self.assertIsNone(row["sha256"])
                self.assertEqual(rows[direction, None]["sha256"], digest(loose.read_bytes()).hex())
            self.assertEqual(rows["receive", 64]["filename"], f"{source.name} (2)")
            history = {row["id"]: row for row in api("history")[1]["items"]}
            self.assertEqual(history[rows["send", 64]["id"]]["file_count"], 64)
        self.assertEqual(tree(self.destination / f"{source.name} (2)"), tree(source))
        self.assertEqual(tree(existing).keys(), {"./mine.txt"})
        self.assertEqual((self.destination / loose.name).read_bytes(), loose.read_bytes())
        self.assertFalse(self.staging())

    def test_a_folder_resumes_after_a_restart_and_detects_changes_on_both_sides(self):
        source = self.make_folder()
        original = tree(source)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(6)
            address = f"127.0.0.1:{listener.getsockname()[1]}"
            with self.managed() as (api, websocket, _):
                self.start_receiver(api)
                with sever_after(listener, 10 * MIB):
                    self.send(api, [source], address=address)
                    self.accept(api, self.approval(api, source.name))
                    state = self.state_until(
                        websocket, lambda state: len(state["resume_entries"]) == 2
                    )
        entries = {item["direction"]: item for item in state["resume_entries"]}
        saved = entries["receive"]
        self.assertEqual(saved["file_count"], 64)
        # The first small files and the large one precede the interruption.
        self.assertGreater(saved["files_done"], 60 // 4)
        self.assertGreater(saved["offset"], 0)
        self.assertEqual([path.name for path in self.destination.iterdir()], [
            path.name for path in self.staging()
        ])
        staging, = self.staging()
        # The receiver must notice that a saved file is damaged.
        damaged = staging / "data/src/010.dat"
        damaged.write_bytes(b"x" + damaged.read_bytes()[1:])

        resume = f"partials/{entries['send']['id']}/resume"
        with self.managed() as (api, websocket, _):
            self.start_receiver(api)
            self.assertEqual({item["id"] for item in self.entries(api)}, {
                item["id"] for item in entries.values()
            })
            self.assertEqual(api("devices/discover", method="POST")[0], 202)
            wait_for(lambda: any(
                item["address"] == f"127.0.0.1:{RECEIVER_PORT}" for item in api("devices")[1]
            ))
            added = source / "src/added.txt"
            added.write_bytes(b"new")
            code, response = api(resume, method="POST")
            self.assertEqual(code, 202, response)
            wait_for(lambda: any(
                job["id"] == response["job_id"] and job["status"] == "failed"
                and "source folder changed" in job["error"] for job in api("state")[1]["jobs"]
            ))
            self.assertFalse(api("requests")[1])
            added.unlink()

            self.assertEqual(api(resume, method="POST")[0], 202)
            pending = self.approval(api, source.name)
            self.assertTrue(pending["resuming"])
            self.accept(api, pending)
            final = self.state_until(websocket, lambda state: sum(
                row["status"] == "completed" for row in state["transfers"]
            ) == 2 and not state["resume_entries"])
            self.assertEqual({
                row["files_done"] for row in final["transfers"] if row["status"] == "completed"
            }, {64})
            self.assertFalse(self.finished(api, "send", "interrupted"))
        self.assertEqual(tree(self.destination / source.name), original)
        self.assertEqual([path.name for path in self.destination.iterdir()], [source.name])
        self.assertFalse(list((self.profile / "resume").glob("*.hashes")))

    def test_a_lost_confirmation_does_not_duplicate_the_folder(self):
        source = self.make_folder("Lost")
        original = tree(source)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(6)
            address = f"127.0.0.1:{listener.getsockname()[1]}"
            with self.managed() as (api, _, __):
                self.start_receiver(api)
                with sever_after(listener, 6 * MIB, drop_replies=True):
                    self.send(api, [source], address=address)
                    self.accept(api, self.approval(api, source.name))
                    wait_for(lambda: self.finished(api, "receive"))
                    self.assertFalse(self.finished(api, "send"))
                interrupted, = wait_for(lambda: self.finished(api, "send", "interrupted"))
                wait_for(lambda: self.entries(api))
        # The sender needs only the answer now, not its files.
        source.rename(source.with_name("Moved"))
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.assertEqual(api("devices/discover", method="POST")[0], 202)
            wait_for(lambda: any(
                item["address"] == f"127.0.0.1:{RECEIVER_PORT}" for item in api("devices")[1]
            ))
            entry, = self.entries(api)
            self.assertTrue(entry["awaiting_receipt"])
            self.assertEqual(api(f"partials/{interrupted['resume_key']}/resume", method="POST")[0], 202)
            row, = wait_for(lambda: self.finished(api, "send"))
            self.assertEqual((row["filename"], row["files_done"]), ("Lost", 64))
            wait_for(lambda: not self.entries(api))
            self.assertFalse(api("requests")[1])
            self.assertEqual(len(self.finished(api, "receive")), 1)
        self.assertEqual([path.name for path in self.destination.iterdir()], ["Lost"])
        self.assertEqual(tree(self.destination / "Lost"), original)

    def make_partial(self, api, data, transfer_id, body, name="Wire"):
        with self.wire_session() as peer:
            self.assertEqual(self.offer(peer, data, transfer_id), READY)
            self.accept(api, self.approval(api, name))
            self.assertEqual(self.position(peer), (0, 0, EMPTY_HASH))
            peer.sendall(READY + body)
        return wait_for(lambda: next(iter(self.entries(api)), None))

    def test_publication_is_recovered_only_for_the_same_folder_and_sender(self):
        other = DeviceSecurity(self.root / "other-security")
        other.initialize()
        content = os.urandom(5000)
        data = manifest(["a", ("a/b.bin", content)])
        body = content + digest(content)
        transfer_id = bytes([1]) * 16
        with self.managed() as (api, _, __):
            identity = other.identity()
            self.assertEqual(api("peers", {
                "name": "Other sender",
                "expected_fingerprint": identity["fingerprint"],
                "certificate_pem": identity["certificate_pem"],
                "ca_pem": identity["ca_pem"],
            })[0], 200)
            self.start_receiver(api)
            saved = self.make_partial(api, data, transfer_id, body[:3000])
            self.assertEqual((saved["offset"], saved["files_done"]), (3000, 0))

            alternate = ssl.create_default_context(cafile=str(self.profile / "security" / "ca.pem"))
            alternate.load_cert_chain(other.cert_path, other.key_path)
            with self.wire_session(context=alternate) as peer:
                self.assertEqual(self.offer(peer, data, transfer_id, resume=True), UNAVAILABLE)
            with self.wire_session() as peer:
                self.assertEqual(self.offer(peer, data, bytes([2]) * 16, resume=True), UNAVAILABLE)
            changed = manifest(["a", ("a/c.bin", content)])
            with self.wire_session() as peer:
                self.assertEqual(self.offer(peer, changed, transfer_id, resume=True), INVALID)
            self.assertFalse(api("requests")[1])

            # The name is taken only after the user has approved it.
            with self.wire_session() as peer:
                self.assertEqual(self.offer(peer, data, transfer_id, resume=True), READY)
                self.accept(api, self.approval(api, "Wire"))
                self.assertEqual(self.position(peer), (0, 3000, digest(content[:3000])))
                (self.destination / "Wire").mkdir()
                peer.sendall(READY + body[3000:] + digest(data))
                self.assertEqual(self.status(peer), COMPLETE)
            row, = wait_for(lambda: self.finished(api, "receive"))
            self.assertEqual(row["filename"], "Wire (2)")

            # Emulate a crash between the publication and its receipt.
            receipt, = (self.profile / "resume").glob("*.receipt")
            receipt.rename(receipt.with_suffix(".json"))
            for _ in range(2):
                with self.wire_session() as peer:
                    self.assertEqual(self.offer(peer, data, transfer_id, resume=True), COMPLETE)
            self.assertTrue(receipt.exists())
            self.assertFalse(api("requests")[1])

            # Another folder with the same name is not the published one.
            receipt.rename(receipt.with_suffix(".json"))
            published = self.destination / "Wire (2)"
            published.rename(self.root / "moved away")
            published.mkdir()
            with self.wire_session() as peer:
                self.assertEqual(self.offer(peer, data, transfer_id, resume=True), READY)
                self.accept(api, self.approval(api, "Wire"))
                self.assertEqual(self.status(peer), INVALID)
            self.assertEqual(list(published.iterdir()), [])
        self.assertEqual((self.root / "moved away/a/b.bin").read_bytes(), content)

    def test_unsafe_manifests_never_reach_the_user_or_the_disk(self):
        content = b"evil"
        unsafe = [
            [("../evil.txt", content)],
            [("/evil.txt", content)],
            [("C:/evil.txt", content)],
            [("a\\..\\evil.txt", content)],
            ["a", ("a/../../evil.txt", content)],
            [("missing/evil.txt", content)],
            [("file", content), ("file/evil.txt", content)],
            [("evil.txt", content), ("evil.txt", content)],
            [("nul", content)],
            [("evil.txt.", content)],
            [("evil.txt:stream", content)],
            [(b"\xff\xfe", content)],
        ]
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            for index, entries in enumerate(unsafe):
                with self.subTest(entries=entries), self.wire_session() as peer:
                    self.assertEqual(self.offer(peer, manifest(entries), bytes([index]) * 16), READY)
                    self.assertEqual(self.status(peer), REJECTED)
            for root in ("..", "a/b", ".onyx-resume", ""):
                with self.subTest(root=root), self.wire_session() as peer:
                    self.assertEqual(self.offer(peer, manifest([], root), bytes([99]) * 16), READY)
                    self.assertEqual(self.status(peer), REJECTED)
            with self.wire_session() as peer:
                self.offer(peer, manifest([]), bytes([98]) * 16, sha256=bytes(32))
                self.assertEqual(self.status(peer), REJECTED)
            self.assertFalse(api("requests")[1])
            self.assertFalse(self.entries(api))
            self.assertFalse(self.destination.exists() and list(self.destination.iterdir()))

            # Without the negotiated protocol the session itself is refused.
            context = tls_context(self.profile)
            context.set_alpn_protocols([RECEIPT_PROTOCOL])
            with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=5) as raw:
                with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB6\0\x01")
                    self.assertEqual(read_exact(peer, 1), INCOMPATIBLE)

    def test_changed_data_and_names_the_disk_cannot_hold_are_refused(self):
        good, bad = os.urandom(4000), os.urandom(4000)
        data = manifest([("a.bin", good), ("b.bin", bad)])
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            with self.wire_session() as peer:
                self.offer(peer, data, bytes([1]) * 16)
                self.accept(api, self.approval(api, "Wire"))
                self.position(peer)
                changed = b"x" + bad[1:]
                peer.sendall(READY + good + digest(good) + changed + digest(bad))
                self.assertEqual(self.status(peer), INVALID)
            wait_for(lambda: self.finished(api, "receive", "failed"))
            self.assertFalse((self.destination / "Wire").exists())
            # The intact file is kept, and only the other one is sent again.
            saved = wait_for(lambda: next(iter(self.entries(api)), None))
            self.assertEqual((saved["files_done"], saved["offset"]), (1, 4000))
            with self.wire_session() as peer:
                self.offer(peer, data, bytes([1]) * 16, resume=True)
                self.accept(api, self.approval(api, "Wire"))
                self.assertEqual(self.position(peer), (1, 0, EMPTY_HASH))
                peer.sendall(READY + bad + digest(bad) + digest(data))
                self.assertEqual(self.status(peer), COMPLETE)
            self.assertEqual((self.destination / "Wire/b.bin").read_bytes(), bad)

            probe = self.root / "CASE"
            probe.mkdir()
            if (self.root / "case").exists():
                with self.wire_session() as peer:
                    names = manifest([("A.txt", b"1"), ("a.txt", b"2")], "Case")
                    self.offer(peer, names, bytes([2]) * 16)
                    self.accept(api, self.approval(api, "Case"))
                    self.assertEqual(self.status(peer), NAME_COLLISION)
                wait_for(lambda: len(self.finished(api, "receive", "failed")) == 2)
            wait_for(lambda: not self.entries(api))
            self.assertEqual([path.name for path in self.destination.iterdir()], ["Wire"])

    def test_a_folder_that_exceeds_the_free_space_needs_no_answer(self):
        if shutil.disk_usage(self.root).free >= 1024 ** 4:
            self.skipTest("The largest allowed folder fits on this disk")
        with self.managed() as (api, _, __):
            self.start_receiver(api)

            data = manifest([("huge.bin", b"")])
            self.assertEqual(data[-16:-8], bytes(8))
            data = data[:-16] + struct.pack(">Q", 1024 ** 4) + data[-8:]
            with self.wire_session() as peer:
                self.offer(peer, data, bytes([1]) * 16)
                self.assertEqual(self.status(peer), DISK_FULL)
            row, = wait_for(lambda: self.finished(api, "receive", "failed"))
            self.assertRegex(row["error"], r"Not enough disk space. \d+ MiB more is needed.")
            self.assertFalse(api("requests")[1])
            self.assertFalse(self.entries(api))

    def test_cancelling_discarding_and_expiry_remove_partial_folders(self):
        content = os.urandom(200_000)
        data = manifest(["a", ("a/b.bin", content)])
        with self.managed() as (api, websocket, port):
            self.start_receiver(api)
            with self.wire_session() as peer:
                self.offer(peer, data, bytes([1]) * 16)
                pending = self.approval(api, "Wire")
                self.accept(api, pending)
                self.position(peer)
                peer.sendall(READY + content[:100_000])
                wait_for(lambda: self.staging())
                cancel = f"sessions/{pending['session_id']}/cancel"
                self.assertEqual(request(port, "invalid", cancel, method="POST")[0], 401)
                self.assertEqual(api(cancel, method="POST")[0], 202)
                self.state_until(websocket, lambda state: any(
                    row["status"] == "cancelled" for row in state["transfers"]
                ))
            self.assertFalse(self.staging())
            self.assertFalse(self.entries(api))

            saved = self.make_partial(api, data, bytes([2]) * 16, content[:50_000])
            discard = f"partials/{saved['id']}/discard"
            self.assertEqual(api(discard, method="POST"), (200, {"status": "discarded"}))
            self.assertFalse(self.entries(api))
            wait_for(lambda: not self.staging())
            with self.wire_session() as peer:
                self.assertEqual(self.offer(peer, data, bytes([2]) * 16, resume=True), UNAVAILABLE)

            saved = self.make_partial(api, data, bytes([3]) * 16, content[:50_000])
            metadata = self.profile / "resume" / f"{saved['id']}.json"
            self.assertTrue(json.loads(metadata.read_text())["folder"])
            old = time.time() - 8 * 24 * 60 * 60
            os.utime(metadata, (old, old))
        with self.managed() as (api, _, __):
            self.assertFalse(self.entries(api))
            wait_for(lambda: not self.staging() and not metadata.exists())

    def test_the_sender_can_cancel_and_an_older_receiver_is_recognized(self):
        source = self.make_folder("Sent")
        with self.managed() as (api, websocket, _), socket.socket() as listener:
            self.start_receiver(api)
            job, = self.send(api, [source])
            self.approval(api, source.name)
            session = next(
                item for item in api("state")[1]["sessions"] if item["direction"] == "send"
            )
            self.assertEqual(api(f"sessions/{session['id']}/cancel", method="POST")[0], 202)
            wait_for(lambda: self.finished(api, "send", "cancelled"))
            wait_for(lambda: not api("requests")[1])
            self.assertFalse(self.entries(api))
            self.assertFalse(self.staging())

            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(5)
            job, = self.send(api, [source], address=f"127.0.0.1:{listener.getsockname()[1]}")
            context = tls_context(self.profile, server=True)
            context.set_alpn_protocols([RECEIPT_PROTOCOL])
            with listener.accept()[0] as raw:
                try:
                    with context.wrap_socket(raw, server_side=True) as peer:
                        self.assertEqual(peer.recv(1), b"")
                except ConnectionError:
                    pass  # The sender can leave before the session tickets arrive.
            failed = wait_for(lambda: next((
                item for item in api("state")[1]["jobs"]
                if item["id"] == job and item["status"] == "failed"
            ), None))
            self.assertIn("cannot receive folders", failed["error"])

            invalid = self.root / "outgoing/Invalid"
            invalid.mkdir()
            code, response = api("transfers/send", {
                "address": "127.0.0.1:7878", "peer_id": "0" * 64,
                "files": [str(invalid)],
            })
            self.assertEqual(code, 400, response)
            code, response = api("transfers/send", {
                "address": "127.0.0.1:7878", "peer_id": api("identity")[1]["fingerprint"],
                "folders": [str(source / name) for name in ("src", "empty", "src/deep")] * 2
                + [str(source), str(invalid)],
            })
            self.assertEqual(code, 409, response)
            self.assertIn("5 outgoing sessions", response["detail"])


if __name__ == "__main__":
    unittest.main()
