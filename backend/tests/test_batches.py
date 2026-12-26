import os
import socket
import struct
import unittest
from contextlib import contextmanager
from pathlib import Path

from backend.config import ENGINE_PATH
from backend.tests import test_folders, test_resume
from backend.tests.test_cancellation import read_exact, send_header, tls_context
from backend.tests.test_desktop import wait_for
from backend.tests.test_folders import INCOMPATIBLE, READY, REJECTED, digest, manifest
from backend.tests.test_resume import RECEIPT_PROTOCOL, RECEIVER_PORT

FILES_PROTOCOL = "onyx-files/1"
WIDE_NAMES = (".env", "Zażółć gęślą (1).txt", "report [final] & co.pdf", "東京 🗼.bin")


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class BatchTests(unittest.TestCase):
    setUp = test_resume.ResumeTests.setUp
    managed = test_resume.ResumeTests.managed
    start_receiver = test_resume.ResumeTests.start_receiver
    accept = test_resume.ResumeTests.accept
    approval = test_resume.ResumeTests.approval
    state_until = test_resume.ResumeTests.state_until
    old_session = test_resume.ResumeTests.wire_session
    send = test_folders.FolderTests.send
    finished = test_folders.FolderTests.finished
    staging = test_folders.FolderTests.staging

    def make_files(self, names):
        source = self.root / "outgoing"
        source.mkdir(exist_ok=True)
        paths = [source / name for name in names]
        for index, path in enumerate(paths):
            path.write_bytes(os.urandom(index * 70_000))
        return paths

    def pending(self, api, check=lambda item: True):
        return wait_for(lambda: next(filter(check, api("requests")[1]), None))

    def relocate(self, api, pending, directory):
        return api(f"requests/{pending['id']}/location", {"receive_directory": str(directory)})

    def contents(self, directory):
        return {path.name: path.read_bytes() for path in directory.iterdir()}

    @contextmanager
    def batch_session(self, count):
        context = tls_context(self.profile)
        context.set_alpn_protocols([RECEIPT_PROTOCOL, FILES_PROTOCOL])
        with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                self.assertEqual(peer.selected_alpn_protocol(), FILES_PROTOCOL)
                peer.sendall(b"ONB7" + struct.pack(">H", count))
                self.assertEqual(read_exact(peer, 1), READY)
                yield peer

    def offer_list(self, peer, entries):
        data = manifest(entries, root="Files")
        peer.sendall(struct.pack(">I", len(data)) + data)

    def test_several_files_need_one_approval_and_can_go_to_another_folder(self):
        paths = self.make_files(WIDE_NAMES)
        expected = {path.name: path.read_bytes() for path in paths}
        taken = self.destination / WIDE_NAMES[1]
        taken.parent.mkdir()
        taken.write_bytes(b"keep")
        chosen = self.root / "Chosen folder"
        chosen.mkdir()
        with self.managed() as (api, websocket, _):
            self.start_receiver(api)
            settings = api("settings")[1]["settings"]
            self.send(api, [], paths)
            pending = self.pending(api)
            self.assertEqual(
                {file["name"]: file["bytes"] for file in pending["files"]},
                {name: len(content) for name, content in expected.items()},
            )
            self.assertEqual(pending["total_bytes"], sum(map(len, expected.values())))
            self.assertEqual(pending["taken_names"], [taken.name])
            self.assertEqual(Path(pending["receive_directory"]), self.destination.resolve())
            wait_for(lambda: any(
                session["awaiting_receiver"] for session in api("state")[1]["sessions"]
            ))

            # The profile holds the keys and the trusted devices.
            for refused in (self.profile, self.profile / "security", "relative"):
                self.assertEqual(self.relocate(api, pending, refused)[0], 400)
            self.assertEqual(api("requests/unknown/location", {
                "receive_directory": str(chosen)
            })[0], 404)
            self.assertEqual(self.relocate(api, pending, chosen)[0], 200)
            moved = self.pending(api, lambda item: not item["taken_names"])
            self.assertEqual(moved["id"], pending["id"])
            self.assertEqual(Path(moved["receive_directory"]), chosen.resolve())
            self.accept(api, moved)

            state = self.state_until(websocket, lambda state: sum(
                row["status"] == "completed" for row in state["transfers"]
            ) == 2 * len(paths))
            self.assertFalse(state["resume_entries"])
            self.assertEqual(api("settings")[1]["settings"], settings)
            for row in self.finished(api, "receive"):
                self.assertEqual(Path(row["location"]), chosen.resolve())
                code, response = api(f"transfers/{row['id']}/location")
                self.assertEqual(code, 200, response)
                self.assertEqual(response, {
                    "filename": row["filename"], "location": row["location"],
                })
            for row in self.finished(api, "send"):
                self.assertIsNone(row["location"])
                self.assertEqual(api(f"transfers/{row['id']}/location")[0], 404)
        self.assertEqual(self.contents(chosen), expected)
        self.assertEqual(self.contents(self.destination), {taken.name: b"keep"})

    def test_single_files_and_folders_can_go_to_another_folder(self):
        path, = self.make_files([WIDE_NAMES[1]])
        folder = self.root / "outgoing/Photos (1)"
        folder.mkdir()
        (folder / "a.txt").write_bytes(b"a")
        chosen = self.root / "chosen"
        (chosen / folder.name).mkdir(parents=True)
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            for name, files, folders in ((path.name, [path], []), (folder.name, [], [folder])):
                self.send(api, folders, files)
                pending = self.approval(api, name)
                self.assertIsNone(pending["files"])
                self.assertEqual(self.relocate(api, pending, chosen)[0], 200)
                moved = self.pending(
                    api, lambda item: Path(item["receive_directory"]) == chosen.resolve()
                )
                self.assertEqual(
                    moved["saved_name"], f"{folder.name} (2)" if folders else None
                )
                self.accept(api, moved)
                count = len(files or [0, 0])
                wait_for(lambda count=count: len(self.finished(api, "receive")) == count)
            self.assertEqual(
                {row["filename"] for row in self.finished(api, "receive")},
                {path.name, f"{folder.name} (2)"},
            )
        self.assertEqual((chosen / path.name).read_bytes(), path.read_bytes())
        self.assertEqual((chosen / f"{folder.name} (2)/a.txt").read_bytes(), b"a")
        self.assertFalse(any((chosen / folder.name).iterdir()))
        self.assertFalse(self.staging())

    def test_a_batch_that_would_replace_a_file_or_is_rejected_saves_nothing(self):
        paths = self.make_files(["a.txt", "b.txt", "c.txt"])
        self.destination.mkdir()
        (self.destination / "b.txt").write_bytes(b"keep")
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            for accept, status in ((True, "failed"), (False, None)):
                self.send(api, [], paths)
                pending = self.pending(api)
                self.assertEqual(pending["taken_names"], ["b.txt"])
                self.assertEqual(
                    api(f"requests/{pending['id']}/decision", {"accept": accept})[0], 200
                )
                wait_for(lambda: not api("requests")[1] and not api("state")[1]["sessions"])
                if status:
                    row, = self.finished(api, "receive", status)
                    self.assertIn("“b.txt” already exists", row["error"])
            result = api("state")[1]["request_results"][-1]
            self.assertEqual(
                (result["decision"], result["filename"]), ("rejected", "a.txt and 2 more")
            )
            self.assertFalse(self.finished(api, "receive", "completed"))
        self.assertEqual(self.contents(self.destination), {"b.txt": b"keep"})

    def test_hostile_lists_and_files_outside_the_accepted_list_are_refused(self):
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            for count, entries in (
                (2, [("../a", b""), ("b", b"")]),
                (2, [("a", b""), ("sub", b""), "sub2"]),
                (3, [("a", b""), ("b", b"")]),
                (2, [("a", b""), (".onyx-1.part", b"")]),
                (2, [("a", b""), ("CON.txt", b"")]),
                (2, [("a", b""), ("a", b"")]),
                (2, ["d", ("a", b""), ("d/b", b"")]),
            ):
                with self.subTest(entries=entries), self.batch_session(count) as peer:
                    self.offer_list(peer, entries)
                    self.assertNotEqual(read_exact(peer, 1), READY)
                    self.assertFalse(api("requests")[1])

            # Other names, other sizes and resumed files were not accepted.
            for name, content, resume in (("c", b"1", 0), ("a", b"22", 0), ("a", b"1", 1)):
                with self.subTest(name=name, resume=resume), self.batch_session(2) as peer:
                    self.offer_list(peer, [("a", b"1"), ("b", b"2")])
                    self.accept(api, self.pending(api))
                    self.assertEqual(read_exact(peer, 1), READY)
                    send_header(peer, name, len(content))
                    peer.sendall(os.urandom(16) + digest(content) + bytes([resume]))
                    self.assertEqual(read_exact(peer, 1), REJECTED)
                wait_for(lambda: not api("state")[1]["sessions"])
        self.assertFalse(self.destination.exists() and any(self.destination.iterdir()))

    def test_older_versions_keep_their_protocol_and_names(self):
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            # An older sender asks for each file and may not use the new names.
            with self.old_session(receipts=True) as peer:
                test_resume.ResumeTests.offer(peer, "old.bin", os.urandom(16))
                pending = self.approval(api, "old.bin")
                self.assertIsNone(pending["files"])
                self.assertEqual(
                    api(f"requests/{pending['id']}/decision", {"accept": False})[0], 200
                )
                self.assertEqual(read_exact(peer, 1), REJECTED)
            context = tls_context(self.profile)
            context.set_alpn_protocols([RECEIPT_PROTOCOL])
            with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
                with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB5\0\x01")
                    self.assertEqual(read_exact(peer, 1), READY)
                    test_resume.ResumeTests.offer(peer, "new (1).bin", os.urandom(16))
                    with self.assertRaises((EOFError, OSError)):
                        read_exact(peer, 1)
            with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=8) as raw:
                with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB7\0\x02")
                    self.assertEqual(read_exact(peer, 1), INCOMPATIBLE)
            self.assertFalse(api("requests")[1])

            # An older receiver gets one offer per file, and only names it can store.
            receiver = tls_context(self.profile, server=True)
            receiver.set_alpn_protocols([RECEIPT_PROTOCOL])
            with socket.socket() as listener:
                listener.bind(("127.0.0.1", 0))
                listener.listen()
                listener.settimeout(8)
                address = f"127.0.0.1:{listener.getsockname()[1]}"
                paths = self.make_files(["b.txt", "a.txt"])
                self.send(api, [], paths, address)
                with listener.accept()[0] as raw, receiver.wrap_socket(raw, server_side=True) as peer:
                    self.assertEqual(peer.selected_alpn_protocol(), RECEIPT_PROTOCOL)
                    self.assertEqual(read_exact(peer, 6), b"ONB5\0\x02")
                    peer.sendall(READY)
                    size, _ = struct.unpack(">4xHQ", read_exact(peer, 14))
                    self.assertEqual(read_exact(peer, size), b"a.txt")
                    read_exact(peer, 49)
                    peer.sendall(REJECTED)

                job, = self.send(api, [], self.make_files(["plain.txt", "new (1).txt"]), address)
                # The sender leaves as soon as it knows the protocol, maybe during the handshake.
                with listener.accept()[0] as raw, self.assertRaises((EOFError, OSError)):
                    with receiver.wrap_socket(raw, server_side=True) as peer:
                        read_exact(peer, 1)
                failed = wait_for(lambda: next((
                    item for item in api("state")[1]["jobs"]
                    if item["id"] == job and item["status"] == "failed"
                ), None))
                self.assertIn("cannot receive a file named “new (1).txt”", failed["error"])


if __name__ == "__main__":
    unittest.main()
