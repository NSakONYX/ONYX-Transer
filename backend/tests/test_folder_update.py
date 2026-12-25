import os
import shutil
import socket
import struct
import unittest
from contextlib import contextmanager

from backend.config import ENGINE_PATH
from backend.tests import test_folders, test_transfer_control
from backend.tests.test_cancellation import read_exact, tls_context
from backend.tests.test_desktop import wait_for
from backend.tests.test_folders import (
    EMPTY_HASH,
    FOLDER_PROTOCOL,
    INVALID,
    MIB,
    READY,
    digest,
    manifest,
    tree,
)
from backend.tests.test_resume import RECEIPT_PROTOCOL, RECEIVER_PORT, sever_after

UPDATE_PROTOCOL = "onyx-folder-update/1"


def contents(root):
    """The digest of each file, without its time."""
    return {path: item and item[0] for path, item in tree(root).items()}


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class FolderUpdateTests(unittest.TestCase):
    setUp = test_folders.FolderTests.setUp
    managed = test_folders.FolderTests.managed
    start_receiver = test_folders.FolderTests.start_receiver
    approval = test_folders.FolderTests.approval
    accept = test_folders.FolderTests.accept
    entries = test_folders.FolderTests.entries
    finished = test_folders.FolderTests.finished
    staging = test_folders.FolderTests.staging
    status = test_folders.FolderTests.status
    position = test_folders.FolderTests.position
    offer = test_folders.FolderTests.offer
    configure = test_transfer_control.TransferControlTests.configure

    def make_versions(self):
        """An earlier version at the receiver, and a source that has changed since."""
        old = self.root / "earlier/Project"
        (old / "docs/empty").mkdir(parents=True)
        (old / "same.bin").write_bytes(os.urandom(3 * MIB + 5))
        (old / "docs/Zażółć.txt").write_bytes("jaźń".encode())
        (old / "docs/size.txt").write_bytes(b"short")
        (old / "removed.txt").write_bytes(b"only in the earlier version")
        # The same size and time do not make a file identical.
        (old / "docs/sneaky.bin").write_bytes(b"a" * 5000)
        os.utime(old / "docs/sneaky.bin", (1_600_000_000, 1_600_000_000))

        new = self.root / "outgoing/Project"
        shutil.copytree(old, new)
        (new / "removed.txt").unlink()
        (new / "docs/size.txt").write_bytes(b"longer than before")
        (new / "docs/sneaky.bin").write_bytes(b"b" * 5000)
        os.utime(new / "docs/sneaky.bin", (1_600_000_000, 1_600_000_000))
        (new / "added").mkdir()
        (new / "added/large.bin").write_bytes(os.urandom(9 * MIB + 3))
        # Another time does not make it a different file.
        os.utime(new / "same.bin", (1_500_000_000, 1_500_000_000))
        return old, new

    def update(self, api, folder, address=f"127.0.0.1:{RECEIVER_PORT}"):
        code, response = api("transfers/send", {
            "address": address,
            "peer_id": api("identity")[1]["fingerprint"],
            "files": [],
            "folders": [str(folder)],
            "update": True,
        })
        self.assertEqual(code, 202, response)
        return response["job_ids"][0]

    def decide(self, api, pending, base=None):
        body = {"accept": True} | ({"base": str(base)} if base else {})
        return api(f"requests/{pending['id']}/decision", body)

    def completed(self, api, count=1):
        def both():
            rows = [self.finished(api, direction) for direction in ("send", "receive")]
            return rows if all(len(row) >= count for row in rows) else None

        return [rows[0] for rows in wait_for(both)]

    def test_only_new_and_changed_files_are_transferred(self):
        old, new = self.make_versions()
        base, source = tree(old), tree(new)
        size = sum(path.stat().st_size for path in new.rglob("*") if path.is_file())
        identical = 3 * MIB + 5 + len("jaźń".encode())
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.update(api, new)
            pending = self.approval(api, "Project")
            self.assertTrue(pending["update"])
            self.assertEqual(api(f"requests/{pending['id']}/versions"), (200, []))
            for invalid in (old / "same.bin", self.root / "missing", "relative", self.profile):
                self.assertEqual(self.decide(api, pending, invalid)[0], 400, invalid)
            self.assertEqual(self.decide(api, pending, old)[0], 200)
            sent, received = self.completed(api)
            for row in (sent, received):
                self.assertEqual((row["mode"], row["total_bytes"]), ("update", size))
                self.assertEqual(row["reused_bytes"], identical)
                self.assertEqual(row["network_bytes"], size - identical)
                summary = row["update_summary"]
                self.assertTrue(summary["based"])
                self.assertEqual(
                    (summary["identical_files"], summary["needed_files"]), (2, 3)
                )
            summary = received["update_summary"]
            self.assertEqual((summary["new_files"], summary["changed_files"]), (1, 2))
            # The sender does not learn what else the receiver has.
            self.assertIsNone(sent["update_summary"].get("changed_files"))

            totals = api("statistics?range=today")[1]["totals"]
            self.assertEqual(totals["received"], size)
            self.assertEqual(totals["network_received"], size - identical)

            # The version that has just arrived is offered for the next update.
            (new / "docs/size.txt").write_bytes(b"third version")
            self.update(api, new)
            pending = self.approval(api, "Project")
            versions = api(f"requests/{pending['id']}/versions")[1]
            self.assertEqual(
                [item["path"] for item in versions], [str(self.destination / "Project")]
            )
            self.decide(api, pending, versions[0]["path"])
            _, received = self.completed(api, 2)
            self.assertEqual(received["filename"], "Project (2)")
            self.assertEqual(received["network_bytes"], len(b"third version"))
        self.assertEqual(tree(self.destination / "Project"), source)
        self.assertEqual(tree(self.destination / "Project (2)"), tree(new))
        self.assertEqual(tree(old), base)
        self.assertFalse(self.staging())
        # The new version is a real copy.
        (self.destination / "Project (2)/same.bin").write_bytes(b"changed later")
        self.assertEqual(tree(self.destination / "Project"), source)
        self.assertEqual(tree(old), base)

    def test_an_update_without_a_base_is_an_ordinary_transfer(self):
        _, new = self.make_versions()
        size = sum(path.stat().st_size for path in new.rglob("*") if path.is_file())
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.update(api, new)
            self.accept(api, self.approval(api, "Project"))
            for row in self.completed(api):
                self.assertFalse(row["update_summary"]["based"])
                self.assertEqual((row["reused_bytes"], row["network_bytes"]), (0, size))
        self.assertEqual(tree(self.destination / "Project"), tree(new))

    def test_an_interrupted_update_checks_its_copies_and_leaves_the_base_alone(self):
        old, new = self.make_versions()
        base = tree(old)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(6)
            with self.managed() as (api, _, __):
                self.start_receiver(api)
                with sever_after(listener, 5 * MIB):
                    self.update(api, new, f"127.0.0.1:{listener.getsockname()[1]}")
                    self.decide(api, self.approval(api, "Project"), old)
                    wait_for(lambda: len(self.entries(api)) == 2)
        # Nothing incomplete appears under the name of the folder.
        self.assertFalse((self.destination / "Project").exists())
        self.assertEqual(tree(old), base)
        # The base may change or vanish, and a copy may be damaged in the meantime.
        shutil.rmtree(old)
        staging, = self.staging()
        copy = staging / "data/same.bin"
        copy.write_bytes(b"x" + copy.read_bytes()[1:])
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.assertEqual(api("devices/discover", method="POST")[0], 202)
            wait_for(lambda: any(
                item["address"] == f"127.0.0.1:{RECEIVER_PORT}" for item in api("devices")[1]
            ))
            entry = next(item for item in self.entries(api) if item["direction"] == "send")
            self.assertEqual(api(f"partials/{entry['id']}/resume", method="POST")[0], 202)
            pending = self.approval(api, "Project")
            self.assertTrue(pending["resuming"] and pending["update"])
            self.accept(api, pending)
            self.completed(api)
            wait_for(lambda: not self.entries(api))
            self.assertEqual(api("history?status=interrupted")[1]["total"], 0)
        self.assertEqual(tree(self.destination / "Project"), tree(new))
        self.assertEqual([path.name for path in self.destination.iterdir()], ["Project"])

    def test_cancelling_an_update_removes_only_its_own_data(self):
        old, new = self.make_versions()
        base = tree(old)
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            # Slow enough to cancel it in the middle of the new data.
            self.configure(api, send_limit=1)
            self.update(api, new)
            self.decide(api, self.approval(api, "Project"), old)
            session = wait_for(lambda: next((
                item["session_id"] for item in api("state")[1]["transfers"]
                if item["direction"] == "receive" and item["transferred_bytes"] > 4 * MIB
            ), None))
            self.assertEqual(api(f"sessions/{session}/cancel", method="POST")[0], 202)
            wait_for(lambda: self.finished(api, "receive", "cancelled"))
            wait_for(lambda: not self.staging())
        self.assertEqual(tree(old), base)
        self.assertEqual(list(self.destination.iterdir()), [])

    @contextmanager
    def wire_session(self):
        context = tls_context(self.profile)
        context.set_alpn_protocols([RECEIPT_PROTOCOL, FOLDER_PROTOCOL, UPDATE_PROTOCOL])
        with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                self.assertEqual(peer.selected_alpn_protocol(), UPDATE_PROTOCOL)
                peer.sendall(b"ONB8\0\x01")
                self.assertEqual(read_exact(peer, 1), READY)
                yield peer

    def test_the_receiver_trusts_only_verified_contents(self):
        content = os.urandom(4000)
        base = self.root / "base"
        base.mkdir()
        (base / "a.bin").write_bytes(content)
        data = manifest([("a.bin", content), ("b.bin", b"new")])
        claims = digest(content), digest(b"new")

        def negotiate(peer, transfer_id, hashes):
            self.assertEqual(self.offer(peer, data, transfer_id), READY)
            self.decide(api, self.approval(api, "Wire"), base)
            self.assertEqual(self.status(peer), READY)
            self.assertEqual(read_exact(peer, 1), b"\x01")
            peer.sendall(b"".join(b"\0\x01" + value for value in hashes))
            self.assertEqual(self.status(peer), READY)
            reused = read_exact(peer, 1)
            files, offset = struct.unpack(">IQ", read_exact(peer, 12))
            self.assertEqual((offset, read_exact(peer, 32)), (0, EMPTY_HASH))
            return reused, files

        with self.managed() as (api, _, __):
            self.start_receiver(api)
            # Another digest means that the file is transferred.
            with self.wire_session() as peer:
                self.assertEqual(
                    negotiate(peer, bytes([1]) * 16, (digest(b"other"), claims[1])), (b"\0", 0)
                )
            wait_for(lambda: not self.staging())
            # Data that differs from the announced digest is never published.
            with self.wire_session() as peer:
                self.assertEqual(negotiate(peer, bytes([2]) * 16, claims), (b"\x01", 1))
                peer.sendall(READY + b"bad" + digest(b"bad") + digest(data))
                self.assertNotEqual(self.status(peer), b"\x02")
            self.assertFalse((self.destination / "Wire").exists())
            with self.wire_session() as peer:
                self.assertEqual(negotiate(peer, bytes([3]) * 16, claims), (b"\x01", 1))
                peer.sendall(READY + b"new" + claims[1] + digest(data))
                self.assertEqual(self.status(peer), b"\x02")
            # An ordinary folder session cannot continue an update.
            context = tls_context(self.profile)
            context.set_alpn_protocols([RECEIPT_PROTOCOL, FOLDER_PROTOCOL])
            with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
                with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB6\0\x01")
                    self.assertEqual(read_exact(peer, 1), READY)
                    self.assertIn(
                        self.offer(peer, data, bytes([2]) * 16, resume=True), (INVALID, b"\x04")
                    )
        self.assertEqual(
            contents(self.destination / "Wire"),
            {"./a.bin": claims[0].hex(), "./b.bin": claims[1].hex()},
        )
        self.assertEqual((base / "a.bin").read_bytes(), content)
        self.assertEqual(list(base.iterdir()), [base / "a.bin"])
