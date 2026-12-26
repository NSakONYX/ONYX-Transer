"""Choosing what is transferred, where it goes, and whether it is still the same."""

import asyncio
import os
import unittest
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

from pydantic import ValidationError

from backend.config import ENGINE_PATH
from backend.database import Database
from backend.device_profiles import NEW_PROFILE
from backend.directories import device_folder
from backend.models import Exclusions, PresetUpdate
from backend.presets import Presets
from backend.tests import test_batches, test_folder_update
from backend.tests.test_desktop import wait_for
from backend.tests.test_folders import tree

PEER = "a" * 64


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class ContentTests(unittest.TestCase):
    setUp = test_batches.BatchTests.setUp
    managed = test_batches.BatchTests.managed
    start_receiver = test_batches.BatchTests.start_receiver
    approval = test_batches.BatchTests.approval
    accept = test_batches.BatchTests.accept
    state_until = test_batches.BatchTests.state_until
    make_files = test_batches.BatchTests.make_files
    pending = test_batches.BatchTests.pending
    contents = test_batches.BatchTests.contents
    batch_session = test_batches.BatchTests.batch_session
    offer_list = test_batches.BatchTests.offer_list
    finished = test_batches.BatchTests.finished
    configure = test_folder_update.FolderUpdateTests.configure

    def send(self, api, files=(), folders=(), **options):
        code, response = api("transfers/send", {
            "address": "127.0.0.1:7878",
            "peer_id": api("identity")[1]["fingerprint"],
            "files": [str(path) for path in files],
            "folders": [str(path) for path in folders],
        } | options)
        self.assertEqual(code, 202, response)
        return response["job_ids"]

    def completed(self, api, count):
        return wait_for(lambda: (
            len(self.finished(api, "send")) >= count
            and len(self.finished(api, "receive")) >= count
        ), 20)

    def test_the_receiver_can_take_only_some_files(self):
        paths = self.make_files([f"photo {number}.jpg" for number in range(1, 8)])
        chosen = [1, 4, 6]
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.send(api, paths)
            pending = self.pending(api)
            self.assertTrue(pending["selectable"])
            decision = f"requests/{pending['id']}/decision"
            for invalid in ([7], [-1], [0, 99]):
                code, _ = api(decision, {"accept": True, "files": invalid})
                self.assertEqual(code, 409, invalid)
            self.assertEqual(api(decision, {"accept": True, "files": []})[0], 422)
            self.assertEqual(api(decision, {"accept": False, "files": [1]})[0], 409)
            self.assertEqual(api(decision, {"accept": True, "files": [6, 1, 4, 1]})[0], 200)
            self.completed(api, 3)
            state = api("state")[1]
            wanted = {paths[index].name: paths[index].read_bytes() for index in chosen}
            self.assertEqual(self.contents(self.destination), wanted)

            for direction in ("send", "receive"):
                rows = self.finished(api, direction)
                # A file that was not wanted is no transfer, and never a completed one.
                self.assertEqual({row["filename"] for row in rows}, set(wanted))
                self.assertEqual(api(f"history?direction={direction}")[1]["total"], 3)
                for row in rows:
                    self.assertEqual(
                        (row["selection"]["offered_files"], row["selection"]["accepted_files"]),
                        (7, 3),
                    )
            notices = {item["direction"]: item for item in state["selections"]}
            self.assertEqual(set(notices), {"send", "receive"})
            self.assertEqual(
                set(notices["send"]["skipped"]), {path.name for path in paths} - set(wanted)
            )
            self.assertEqual(
                notices["send"]["accepted_bytes"], sum(map(len, wanted.values()))
            )
            self.assertEqual(state["queue"], [])
            totals = api("statistics?range=today")[1]["totals"]
            self.assertEqual(totals["received"], notices["send"]["accepted_bytes"])

    def test_an_older_sender_is_accepted_as_a_whole(self):
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            with self.batch_session(2) as peer:
                self.offer_list(peer, [("a.txt", b"a"), ("b.txt", b"b")])
                pending = self.pending(api)
                self.assertFalse(pending["selectable"])
                code, _ = api(
                    f"requests/{pending['id']}/decision", {"accept": True, "files": [0]}
                )
                self.assertEqual(code, 409)
                self.accept(api, pending)
                # The answer of the older protocol has not changed.
                self.assertEqual(peer.recv(1), b"\x01")

    def make_project(self):
        source = self.root / "outgoing/Project"
        for path, size in {
            "src/main.rs": 300, "src/target/kept.txt": 10, "target/debug/app.exe": 90_000,
            "node_modules/a/index.js": 5_000, "docs/notes.TMP": 20, "docs/notes.txt": 40,
            ".env": 15, "build/out/log-1.txt": 70, "build/out/log-1.md": 30,
        }.items():
            path = source / path
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(os.urandom(size))
        return source

    def test_excluded_files_are_never_offered(self):
        source = self.make_project()
        before = tree(source)
        rules = {
            "directories": ["/target", "node_modules"], "files": [".env"],
            "extensions": ["tmp"], "patterns": ["build/**/*.txt"],
        }
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            for invalid in ("../other", "C:/Windows", "/../x", "a/../../b"):
                for kind in ("directories", "patterns"):
                    self.send(api, folders=[source], exclusions={kind: [invalid]})
            failed = wait_for(lambda: [
                job for job in api("state")[1]["jobs"] if job["status"] == "failed"
            ][7:], 30)
            self.assertIn("cannot be used as an exclusion", failed[0]["error"])
            self.assertEqual(api("requests")[1], [])

            self.send(api, folders=[source], exclusions=rules)
            pending = self.approval(api, "Project")
            self.assertEqual((pending["file_count"], pending["total_bytes"]), (4, 380))
            self.accept(api, pending)
            self.completed(api, 1)
            received = {
                path.relative_to(self.destination / "Project").as_posix()
                for path in (self.destination / "Project").rglob("*") if path.is_file()
            }
            self.assertEqual(received, {
                "src/main.rs", "src/target/kept.txt", "docs/notes.txt", "build/out/log-1.md",
            })
            sent, = self.finished(api, "send")
            self.assertEqual(sent["exclusions"], rules)

            # An update compares the same selection, so nothing has to travel again.
            self.send(api, folders=[source], exclusions=rules, update=True)
            pending = self.approval(api, "Project")
            self.assertEqual(pending["file_count"], 4)
            code, _ = api(f"requests/{pending['id']}/decision", {
                "accept": True, "base": str(self.destination / "Project"),
            })
            self.assertEqual(code, 200)
            self.completed(api, 2)
            updated = next(row for row in self.finished(api, "receive") if row["mode"] == "update")
            self.assertEqual((updated["network_bytes"], updated["reused_bytes"]), (0, 380))
        self.assertEqual(tree(source), before)

    def verify(self, api, row):
        self.assertEqual(api(f"history/{row['id']}/verify", {})[0], 202)
        check = wait_for(lambda: (
            (check := api("state")[1]["integrity"]) and not check["active"] and check
        ))
        self.assertEqual(check["transfer_id"], row["id"])
        self.assertIsNone(check["error"])
        return check["report"]

    def test_received_files_are_compared_with_their_transfer(self):
        path, = self.make_files(["report.bin"])
        path.write_bytes(os.urandom(100_000))
        source = self.make_project()
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.send(api, [path], [source])
            for name in (path.name, "Project"):
                self.accept(api, self.approval(api, name))
            self.completed(api, 2)
            rows = {row["filename"]: row for row in self.finished(api, "receive")}
            file, folder = rows[path.name], rows["Project"]
            saved, project = self.destination / path.name, self.destination / "Project"
            self.assertEqual(self.verify(api, file)["outcome"], "verified")
            report = self.verify(api, folder)
            self.assertEqual((report["outcome"], report["matching"]), ("verified", 9))
            self.assertEqual(report["extra"], 0)

            # The same size and time do not hide a change.
            times = saved.stat()
            saved.write_bytes(b"x" * 100_000)
            os.utime(saved, ns=(times.st_atime_ns, times.st_mtime_ns))
            (project / "src/main.rs").write_bytes(b"other")
            (project / ".env").unlink()
            (project / "added.txt").write_bytes(b"new")
            before = tree(project)
            self.assertEqual(self.verify(api, file)["outcome"], "modified")
            report = self.verify(api, folder)
            self.assertEqual(
                [report[key] for key in ("outcome", "matching", "modified", "missing", "extra")],
                ["modified", 7, 1, 1, 1],
            )
            self.assertEqual(report["modified_names"], ["src/main.rs"])
            self.assertEqual(report["missing_names"], [".env"])
            self.assertEqual(tree(project), before)
            saved.unlink()
            self.assertEqual(self.verify(api, file)["outcome"], "missing")
            entry = next(
                row for row in self.finished(api, "receive") if row["id"] == file["id"]
            )
            self.assertEqual(entry["integrity"]["outcome"], "missing")

            records = list((self.profile / "integrity").glob("*.digests"))
            self.assertEqual(len(records), 1)
            sent, = (row for row in self.finished(api, "send") if row["filename"] == path.name)
            self.assertEqual(api(f"history/{sent['id']}/verify", {})[0], 404)
            # Without the saved digests there is nothing to compare with.
            records[0].unlink()
            report = self.verify(api, folder)
            self.assertEqual((report["outcome"], report["matching"]), ("unable", 0))
            self.assertIn("checksums from this transfer were not saved", report["reason"])

    def test_the_stages_of_a_transfer_are_measured(self):
        source = self.make_project()
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.send(api, folders=[source])
            self.accept(api, self.approval(api, "Project"))
            self.completed(api, 1)
            for direction in ("send", "receive"):
                row, = self.finished(api, direction)
                steps = row["steps"]
                self.assertGreater(steps["total_ms"], 0)
                self.assertGreater(steps["wait_ms"], 0)
                # Stages follow each other, so together they cannot be longer.
                stages = sum(
                    value for key, value in steps.items()
                    if key.endswith("_ms") and key != "total_ms"
                )
                self.assertLessEqual(stages, steps["total_ms"] * 1.02 + 5)
            self.assertIn("scan_ms", self.finished(api, "send")[0]["steps"])

    def test_received_files_can_be_organised(self):
        photo, note = self.make_files(["holiday.JPG", "notes.txt"])
        source = self.make_project()
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, organize="device_day_type")
            keep = self.destination / "old.txt"
            keep.parent.mkdir(exist_ok=True)
            keep.write_bytes(b"old")
            peer_id = api("identity")[1]["fingerprint"]
            self.send(api, [photo, note], [source])
            day = datetime.now().strftime("%Y-%m-%d")
            files = self.pending(api, lambda item: item["files"] and item["subfolders"])
            self.assertEqual(files["subfolders"], ["Photos", "Documents"])
            directory = Path(files["receive_directory"])
            self.assertEqual(directory.name, day)
            self.assertEqual(directory.parent.parent, self.destination.resolve())
            folder = self.pending(
                api, lambda item: Path(item["receive_directory"]).name == "Folders"
            )
            self.accept(api, files)
            self.accept(api, folder)
            self.completed(api, 3)
            self.assertEqual((directory / "Photos/holiday.JPG").read_bytes(), photo.read_bytes())
            self.assertEqual((directory / "Documents/notes.txt").read_bytes(), note.read_bytes())
            self.assertTrue((directory / "Folders/Project/src/main.rs").is_file())
            self.assertEqual(keep.read_bytes(), b"old")
            row = next(
                row for row in self.finished(api, "receive") if row["filename"] == photo.name
            )
            self.assertEqual(Path(row["location"]), directory / "Photos")
            self.assertEqual(peer_id, row["peer_id"])

    def test_presets_survive_a_restart_and_send_nothing(self):
        rules = {"directories": ["target"]}
        with self.managed() as (api, _, __):
            code, preset = api("presets", {
                "kind": "exclusions", "name": "Rust", "exclusions": rules
            })
            self.assertEqual(code, 200, preset)
            self.assertEqual(api("presets", {
                "kind": "exclusions", "name": "rust", "exclusions": rules
            })[0], 409)
            code, transfer = api("presets", {"kind": "transfer", "name": "Backup", "transfer": {
                "recipients": [PEER], "folders": [str(self.root)], "update": True,
                "exclusions": rules, "priority": "normal",
            }})
            self.assertEqual(code, 200, transfer)
            self.assertEqual(api(f"presets/{preset['id']}", {
                "kind": "exclusions", "name": "Rust and more",
                "exclusions": {"directories": ["target"], "extensions": ["log"]},
            }, method="PUT")[0], 200)
        with self.managed() as (api, _, __):
            state = api("state")[1]
            self.assertEqual(
                [item["name"] for item in state["presets"]], ["Backup", "Rust and more"]
            )
            self.assertEqual(state["presets"][0]["content"]["recipients"], [PEER])
            self.assertEqual(state["operations"], [])
            self.assertEqual(api(f"presets/{preset['id']}", method="DELETE")[0], 200)
            self.assertEqual(api(f"presets/{preset['id']}", method="DELETE")[0], 404)


class RuleTests(unittest.IsolatedAsyncioTestCase):
    def test_folder_names_of_devices_are_safe(self):
        for name, expected in {
            "Galaxy S24 Ultra": "Galaxy-S24-Ultra",
            "Zażółć": "Zażółć",
            "../../Windows": "Windows",
            "C:\\Windows\\System32": "C-Windows-System32",
            "a/b\u202e\0": "a-b",
            "x" * 200: "x" * 64,
        }.items():
            self.assertEqual(device_folder(name, PEER), expected)
        for name in ("", "..", "CON", "nul.txt", "///", None):
            self.assertEqual(device_folder(name, PEER), "Device-aaaaaaaa")

    def test_limits_of_the_forms(self):
        with self.assertRaises(ValidationError):
            Exclusions(directories=["a"] * 201)
        with self.assertRaises(ValidationError):
            Exclusions(directories=["a"] * 150, files=["b"] * 51)
        self.assertIsNone(Exclusions().rules())
        for content in ({"exclusions": {}}, {"transfer": {"folders": ["x"]}}):
            with self.assertRaises(ValidationError):
                PresetUpdate(kind="exclusions", name="Empty", **content)

    def test_new_permissions_are_off(self):
        self.assertEqual((NEW_PROFILE["link_tests"], NEW_PROFILE["organize"]), ("ask", "none"))

    async def test_presets_are_limited(self):
        directory = TemporaryDirectory()
        self.addAsyncCleanup(asyncio.to_thread, directory.cleanup)
        database = Database(Path(directory.name) / "state.db")
        database.initialize()
        presets = Presets(Mock(database=database))
        for number in range(64):
            await presets.save("exclusions", str(number), {})
        with self.assertRaises(RuntimeError):
            await presets.save("exclusions", "one more", {})
        await presets.load()
        self.assertEqual(len(presets.snapshot()), 64)


if __name__ == "__main__":
    unittest.main()
