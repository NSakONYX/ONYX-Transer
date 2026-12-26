"""Pausing, queueing and limiting transfers."""
import asyncio
import os
import socket
import sqlite3
import threading
import time
import unittest
from contextlib import closing
from datetime import UTC, datetime, timedelta
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import AsyncMock, Mock, patch

from backend.config import ENGINE_PATH
from backend.database import Database
from backend.engine_manager import EngineManager
from backend.tests import test_folders, test_resume
from backend.tests.test_desktop import wait_for
from backend.tests.test_folders import MIB, tree
from backend.transfer_queue import BUSY_DELAY, OVERTAKEN_LIMIT

PEER = "a" * 64
ADDRESS = "192.168.1.20:7878"
KEY = "s-" + "2" * 32


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class TransferControlTests(unittest.TestCase):
    setUp = test_resume.ResumeTests.setUp
    managed = test_resume.ResumeTests.managed
    start_receiver = test_resume.ResumeTests.start_receiver
    accept = test_resume.ResumeTests.accept
    approval = test_resume.ResumeTests.approval
    send = test_folders.FolderTests.send
    finished = test_folders.FolderTests.finished
    make_folder = test_folders.FolderTests.make_folder

    def configure(self, api, **changes):
        settings = api("settings")[1]["settings"] | changes
        code, response = api("settings", settings, method="PUT")
        self.assertEqual(code, 200, response)
        self.assertEqual(response["settings"], settings)

    def make_file(self, name, size):
        path = self.root / "outgoing" / name
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(os.urandom(size))
        return path

    def rows(self, api, status, filename=None):
        """The live transfers of both directions, the sender first."""
        rows = [
            row for row in api("state")[1]["transfers"]
            if row["status"] == status and filename in (None, row["filename"])
        ]
        return sorted(rows, key=lambda row: row["direction"], reverse=True)

    def sending(self, api, filename, minimum=0):
        def progress():
            state = api("state")[1]
            return next((
                next(item for item in state["sessions"] if item["id"] == row["session_id"])
                for row in state["transfers"]
                if row["filename"] == filename and row["direction"] == "send"
                and row["status"] == "active" and row["transferred_bytes"] > minimum
            ), None)

        return wait_for(progress, 20)

    def pause(self, api, filename, minimum=0):
        session = self.sending(api, filename, minimum)
        self.assertTrue(session["can_pause"])
        code, response = api(f"sessions/{session['id']}/pause", method="POST")
        self.assertEqual(code, 202, response)
        rows = wait_for(lambda: (
            rows if len(rows := self.rows(api, "paused", filename)) == 2 else None
        ), 15)
        self.assertEqual([row["direction"] for row in rows], ["send", "receive"])
        job = wait_for(lambda: next((
            job for job in api("state")[1]["jobs"]
            if job["id"] == session["job_id"] and job["finished_at"]
        ), None))
        self.assertEqual((job["status"], job["error"]), ("paused", None))
        # Both sides release the saved transfer.
        wait_for(lambda: {row["resume_key"] for row in rows} <= self.saved(api).keys())
        return rows

    def saved(self, api):
        return {entry["id"]: entry for entry in api("state")[1]["resume_entries"]}

    def resume(self, api, key, filename):
        code, response = api(f"partials/{key}/resume", method="POST")
        self.assertEqual(code, 202, response)
        pending = self.approval(api, filename)
        self.assertTrue(pending["resuming"])
        return pending

    def test_a_paused_file_survives_a_restart_and_needs_approval_again(self):
        source = self.make_file("paused.bin", 24 * MIB + 7)
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, send_limit=6)
            self.send(api, [], [source])
            pending = self.approval(api, source.name)
            waiting = next(
                item for item in api("state")[1]["sessions"] if item["direction"] == "send"
            )
            self.assertEqual(api(f"sessions/{waiting['id']}/pause", method="POST")[0], 409)
            self.accept(api, pending)
            active = self.sending(api, source.name, 5 * MIB)
            receiving = next(
                item for item in api("state")[1]["sessions"] if item["direction"] == "receive"
            )
            self.assertEqual(api(f"sessions/{receiving['id']}/pause", method="POST")[0], 409)

            sent, received = self.pause(api, source.name)
            self.assertEqual(api(f"sessions/{active['id']}/pause", method="POST")[0], 404)
            for row in (sent, received):
                self.assertGreater(row["transferred_bytes"], 5 * MIB)
                self.assertIsNone(row["error"])
            # Nothing that has left the sender is lost.
            offset = self.saved(api)[received["resume_key"]]["offset"]
            self.assertGreaterEqual(offset, 5 * MIB)
            self.assertLess(offset, 24 * MIB)
            self.assertFalse((self.destination / source.name).exists())
            for status in ("interrupted", "cancelled", "failed"):
                self.assertFalse(self.rows(api, status))

        with self.managed() as (api, _, __):
            self.assertEqual(
                [row["id"] for row in self.rows(api, "paused")], [sent["id"], received["id"]]
            )
            self.assertEqual(api("history?status=paused")[1]["total"], 2)
            self.start_receiver(api)
            self.configure(api, send_limit=None)
            pending = self.resume(api, sent["resume_key"], source.name)
            self.assertFalse((self.destination / source.name).exists())
            self.assertEqual(api(f"partials/{sent['resume_key']}/resume", method="POST")[0], 409)
            self.accept(api, pending)
            rows = wait_for(lambda: (
                rows if len(rows := self.rows(api, "completed")) == 2 else None
            ), 20)
            self.assertEqual(rows[0]["sha256"], rows[1]["sha256"])
            self.assertEqual((self.destination / source.name).read_bytes(), source.read_bytes())
            self.assertFalse(self.rows(api, "paused"))
            self.assertEqual(api("history?status=paused")[1]["total"], 0)
            wait_for(lambda: not self.saved(api))

    def test_a_paused_folder_resumes_and_can_still_be_cancelled(self):
        source = self.make_folder()
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, send_limit=4)
            self.send(api, [source])
            self.accept(api, self.approval(api, source.name))
            sent, received = self.pause(api, source.name, 2 * MIB)
            self.assertFalse((self.destination / source.name).exists())

            # Cancel keeps its meaning and removes the saved data.
            self.accept(api, self.resume(api, sent["resume_key"], source.name))
            session = self.sending(api, source.name, received["transferred_bytes"] - MIB)
            self.assertFalse(self.rows(api, "paused"))
            self.assertEqual(api(f"sessions/{session['id']}/cancel", method="POST")[0], 202)
            wait_for(lambda: self.finished(api, "send", "cancelled"))
            wait_for(lambda: sent["resume_key"] not in self.saved(api))

            self.configure(api, send_limit=8)
            self.send(api, [source])
            self.accept(api, self.approval(api, source.name))
            sent, _ = self.pause(api, source.name, MIB)
            self.configure(api, send_limit=None)
            self.accept(api, self.resume(api, sent["resume_key"], source.name))
            wait_for(lambda: self.finished(api, "receive"), 20)
            self.assertEqual(tree(self.destination / source.name), tree(source))

    def test_discarding_a_paused_transfer_removes_it_with_its_unsent_files(self):
        files = [self.make_file("a.bin", 12 * MIB), self.make_file("b.txt", 20)]
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, send_limit=4)
            self.send(api, [], files)
            self.accept(api, self.approval(api, "a.bin and 1 more"))
            rows = self.pause(api, "a.bin", MIB)
            wait_for(lambda: api("state")[1]["queue"])
            for row in rows:
                code, response = api(f"partials/{row['resume_key']}/discard", method="POST")
                self.assertEqual(code, 200, response)
            state = api("state")[1]
            self.assertFalse(state["queue"] or state["resume_entries"])
            self.assertEqual({row["status"] for row in state["transfers"]}, {"cancelled"})
            self.assertEqual(api("history?status=cancelled")[1]["total"], 2)

    def test_a_connection_that_offered_nothing_is_recognized(self):
        source = self.make_file("offline.txt", 10)

        def close_connections(listener):
            try:
                while True:
                    listener.accept()[0].close()
            except OSError:
                pass

        with self.managed() as (api, _, __), socket.socket() as listener, socket.socket() as unused:
            unused.bind(("127.0.0.1", 0))
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            threading.Thread(target=close_connections, args=[listener], daemon=True).start()
            for peer, reason in ((unused, "connect"), (listener, "busy")):
                address = f"127.0.0.1:{peer.getsockname()[1]}"
                sent, = self.send(api, [], [source], address=address)
                job = wait_for(lambda sent=sent: next((
                    job for job in api("state")[1]["jobs"]
                    if job["id"] == sent and job["status"] == "failed"
                ), None), 12)
                self.assertEqual(job["unreachable"], reason)
                self.assertFalse(api("state")[1]["queue"])

    def test_the_unsent_files_of_a_paused_session_are_not_forgotten(self):
        files = [
            self.make_file("a.txt", 10), self.make_file("b.bin", 12 * MIB),
            self.make_file("c.txt", 20), self.make_file("d.txt", 30),
        ]
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, send_limit=4, automatic_discovery=False)
            self.send(api, [], files)
            self.accept(api, self.approval(api, "a.txt and 3 more"))
            sent, _ = self.pause(api, "b.bin", MIB)
            rest, = wait_for(lambda: api("state")[1]["queue"])
            self.assertEqual(
                (rest["state"], rest["position"], rest["filename"], rest["resume_key"]),
                ("paused", None, "c.txt and 1 more", sent["resume_key"]),
            )
            self.assertNotIn("paths", rest)

        with self.managed() as (api, _, __):
            self.assertEqual(api("state")[1]["queue"][0]["id"], rest["id"])
            self.start_receiver(api)
            self.configure(api, send_limit=None)
            self.accept(api, self.resume(api, sent["resume_key"], "b.bin"))
            self.accept(api, self.approval(api, "c.txt and 1 more"))
            wait_for(lambda: len(self.finished(api, "receive")) == 4, 20)
            for path in files:
                self.assertEqual((self.destination / path.name).read_bytes(), path.read_bytes())
            self.assertFalse(api("state")[1]["queue"])

    def test_transfers_above_the_limit_start_one_after_another(self):
        files = [self.make_file(f"{number}.bin", 1000 + number) for number in range(5)]
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, max_outgoing_sessions=1, automatic_discovery=False)
            jobs = [self.send(api, [], [path])[0] for path in files]
            queue = api("state")[1]["queue"]
            self.assertEqual([item["id"] for item in queue], jobs[1:])
            self.assertEqual([item["position"] for item in queue], [1, 2, 3, 4])
            self.assertEqual([item["waiting"] for item in queue], ["session"] + ["earlier"] * 3)

            self.assertEqual(api(f"queue/{jobs[2]}", method="DELETE")[0], 200)
            self.assertEqual(api(f"queue/{jobs[2]}", method="DELETE")[0], 404)
            self.assertEqual(api(f"queue/{jobs[0]}", method="DELETE")[0], 404)

            # The receiver refuses the first transfer. It is not sent again.
            pending = self.approval(api, "0.bin")
            api(f"requests/{pending['id']}/decision", {"accept": False})
            self.accept(api, self.approval(api, "1.bin"))
            self.approval(api, "3.bin")
            state = api("state")[1]
            self.assertEqual(
                [(item["id"], item["position"]) for item in state["queue"]], [(jobs[4], 1)]
            )
            self.assertEqual(
                [job["id"] for job in state["jobs"] if job["kind"] == "send"],
                [jobs[0], jobs[1], jobs[3]],
            )
            # After the restart, the queue waits for the device and not the other way round.
            self.configure(api, automatic_discovery=True)

        # The active transfer may have reached the receiver, so only the queued one starts.
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.assertEqual([item["id"] for item in api("state")[1]["queue"]], [jobs[4]])
            self.configure(api, automatic_discovery=False)
            self.accept(api, self.approval(api, "4.bin"))
            wait_for(lambda: len(self.finished(api, "receive")) == 2)
            state = api("state")[1]
            self.assertFalse(state["queue"])
            self.assertEqual(
                [job["id"] for job in state["jobs"] if job["kind"] == "send"], [jobs[4]]
            )
            self.assertEqual(
                sorted(path.name for path in self.destination.glob("*.bin")), ["1.bin", "4.bin"]
            )

    def test_parallel_transfers_share_one_limit_in_each_direction(self):
        for direction in ("send_limit", "receive_limit"):
            files = [self.make_file(f"{direction}-{number}.bin", 5 * MIB) for number in range(3)]
            with self.subTest(direction), self.managed() as (api, _, __):
                self.start_receiver(api)
                self.configure(api, send_limit=None, receive_limit=None)
                self.configure(api, **{direction: 5})
                for path in files:
                    self.send(api, [], [path])
                pending = [self.approval(api, path.name) for path in files]
                start = time.monotonic()
                for item in pending:
                    self.accept(api, item)
                wait_for(lambda paths=files: all(
                    (self.destination / path.name).exists() for path in paths
                ), 20)
                elapsed = time.monotonic() - start
                # 15 MiB at 5 MiB/s. Buffers and the last slices make small differences.
                self.assertGreater(elapsed, 2.5)
                self.assertLess(elapsed, 8)

    def test_a_limit_changes_active_transfers_and_does_not_delay_cancelling(self):
        source = self.make_file("limited.bin", 40 * MIB)
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            self.configure(api, send_limit=1)
            self.send(api, [], [source])
            self.accept(api, self.approval(api, source.name))
            session = self.sending(api, source.name, MIB)
            time.sleep(2)
            row, = (row for row in self.rows(api, "active") if row["direction"] == "send")
            self.assertLess(row["transferred_bytes"], 6 * MIB)
            self.assertAlmostEqual(row["speed_bps"] / MIB, 1, delta=0.4)
            remaining = row["total_bytes"] - row["transferred_bytes"]
            self.assertAlmostEqual(row["eta_seconds"], remaining / row["speed_bps"], delta=2)
            start = time.monotonic()
            self.assertEqual(api(f"sessions/{session['id']}/cancel", method="POST")[0], 202)
            wait_for(lambda: self.finished(api, "send", "cancelled"))
            self.assertLess(time.monotonic() - start, 2)

            self.send(api, [], [source])
            self.accept(api, self.approval(api, source.name))
            self.sending(api, source.name, MIB)
            self.configure(api, send_limit=None)
            wait_for(lambda: self.finished(api, "receive"), 15)
            self.assertEqual((self.destination / source.name).read_bytes(), source.read_bytes())

        for limit in (0, 10001, 1.5, "1"):
            with self.managed() as (api, _, __):
                settings = api("settings")[1]["settings"] | {"send_limit": limit}
                self.assertEqual(api("settings", settings, method="PUT")[0], 422)


class QueueTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = TemporaryDirectory()
        self.addAsyncCleanup(asyncio.to_thread, directory.cleanup)
        self.database = Database(Path(directory.name) / "state.db")
        self.database.initialize()
        self.open()

    def open(self, **settings):
        security = Mock()
        security.get_peer.side_effect = lambda peer: {"name": "Laptop", "fingerprint": peer}
        self.manager = EngineManager(
            self.database,
            self.database.get_settings() | {"max_outgoing_sessions": 1} | settings,
            security,
        )
        self.manager.bridge.storage = AsyncMock(return_value=[])
        self.manager._job_environment = Mock(return_value={})
        self.manager.watch_process = AsyncMock()
        self.manager.bridge.start = AsyncMock(return_value=Mock(pid=1))
        self.queue = self.manager.queue

    async def send(self, name, peer=PEER):
        job, = await self.manager.send_files(ADDRESS, [f"C:/{name}"], [], peer)
        return job

    async def advance(self):
        async with self.manager.lock:
            await self.queue.advance()

    async def finish(self, job_id, **details):
        """Do what the watcher does after an engine has ended."""
        job = self.manager.jobs[job_id]
        job.update(details, finished_at=datetime.now(UTC).isoformat())
        del self.manager.processes[job_id]
        task = self.queue.running[job_id]
        waiting = self.queue.finished(job)
        await self.manager.record_part(task, job, waiting)
        if waiting:
            del self.manager.jobs[job_id]
        await self.advance()
        return waiting

    def announce(self, address=ADDRESS, available=True):
        self.manager.discovery.observe({
            "name": "Laptop", "address": address, "peer_id": PEER,
            "receiver_available": available, "pairing_available": False,
        })

    def shown(self):
        return [(item["filename"], item["waiting"]) for item in self.queue.snapshot()]

    async def test_an_absent_device_does_not_block_others_and_can_return_elsewhere(self):
        running = await self.send("0.txt")
        first = await self.send("1.txt")
        await self.send("2.txt", "b" * 64)
        await self.finish(running)
        self.assertEqual(self.shown(), [("1.txt", "device"), ("2.txt", "device")])
        self.announce(available=False)
        await self.advance()
        self.assertEqual(len(self.queue.tasks), 2)

        self.announce("192.168.1.99:7878")
        await self.advance()
        self.assertEqual(self.shown(), [("2.txt", "device")])
        self.assertEqual(self.manager.jobs[first]["address"], "192.168.1.99:7878")
        # A new transfer does not wait behind one whose device is away.
        await self.finish(first)
        self.assertIn(await self.send("3.txt"), self.manager.processes)

    async def test_a_busy_receiver_is_asked_again_without_losing_the_queue(self):
        running = await self.send("0.txt")
        first, second = await self.send("1.txt"), await self.send("2.txt")
        self.announce()
        await self.finish(running)
        for _ in range(5):
            self.assertTrue(await self.finish(first, unreachable="busy", status="failed"))
            self.announce()
            await self.advance()
            self.assertEqual(self.shown(), [("1.txt", "busy"), ("2.txt", "busy")])
            self.queue.holds[PEER] = (
                datetime.fromisoformat(self.queue.holds[PEER]) - BUSY_DELAY - timedelta(seconds=1)
            ).isoformat()
            await self.advance()
            self.assertEqual(self.shown(), [("2.txt", "session")])
        self.assertTrue(first in self.manager.processes and second not in self.manager.processes)

    async def test_only_a_failed_connection_returns_to_the_queue(self):
        running = await self.send("0.txt")
        lost = await self.send("1.txt")
        self.announce()
        self.assertFalse(await self.finish(running, unreachable="connect", status="failed"))
        for _ in range(2):
            self.assertIn(lost, self.manager.processes)
            self.assertFalse(self.database.load_queue())
            self.assertTrue(await self.finish(lost, unreachable="connect", status="failed"))
            # The same announcement is not enough for another attempt.
            self.assertEqual(self.shown(), [("1.txt", "connection")])
            self.assertEqual(self.database.load_queue()[0]["id"], lost)
            await asyncio.sleep(0.02)
            self.announce()
            await self.advance()
        self.assertFalse(await self.finish(lost, unreachable="connect", status="failed"))

        await asyncio.sleep(0.02)
        self.announce()
        await self.send("2.txt")
        ambiguous = await self.send("3.txt")
        await self.finish(next(iter(self.manager.processes)))
        self.assertIn(ambiguous, self.manager.processes)
        self.assertFalse(await self.finish(ambiguous, status="failed"))
        self.assertFalse(self.shown())

    async def test_files_that_were_only_announced_stay_unsent(self):
        job, = await self.manager.send_files(ADDRESS, ["C:/a.txt", "C:/b.txt"], [], PEER)
        info = {"id": 2, "session_id": 1, "direction": "send", "peer": ADDRESS, "total_bytes": 1}
        for event in (
            {"event": "session_started", "session_id": 1, "direction": "send",
             "file_count": 2, "peer": ADDRESS},
            {"event": "transfer_started", "offset": 0,
             "transfer": info | {"filename": "a.txt", "resume_key": "s-1"}},
            {"event": "transfer_completed", "sha256": "a" * 64,
             "transfer": info | {"filename": "a.txt", "resume_key": "s-1"}},
            {"event": "transfer_awaiting_receiver",
             "transfer": info | {"id": 3, "filename": "b.txt", "resume_key": "s-2"}},
            {"event": "session_finished", "session_id": 1, "cancelled": False, "paused": True},
        ):
            await self.manager.handle_event(job, event)
        self.assertEqual(
            [item["filename"] for item in self.database.get_history()["items"]], ["a.txt"]
        )
        self.assertEqual(len(self.manager.snapshot()["transfers"]), 1)
        await self.finish(job)
        rest, = self.queue.snapshot()
        self.assertEqual((rest["filename"], rest["state"], rest["resume_key"]), ("b.txt", "paused", None))
        await self.manager.resume_queued(rest["id"])
        self.announce()
        await self.advance()
        self.assertIn(rest["id"], self.manager.processes)

    async def test_a_pause_ends_when_its_saved_data_has_expired(self):
        self.database.save_transfer({
            "id": "job:1", "job_id": "job", "engine_id": 1, "filename": "a.txt",
            "direction": "send", "peer": ADDRESS, "total_bytes": 10, "transferred_bytes": 4,
            "percentage": 40.0, "speed_bps": 0.0, "eta_seconds": None, "status": "paused",
            "sha256": None, "error": None, "started_at": "2026-01-01T00:00:00+00:00",
            "finished_at": None, "resume_key": "s-" + "1" * 32,
        })
        self.database.initialize()
        self.assertEqual(self.database.get_history(status="paused")["total"], 1)
        await self.manager.restore_paused()
        self.assertFalse(self.manager.snapshot()["transfers"])
        row, = self.database.get_history(status="interrupted")["items"]
        self.assertIn("no longer available", row["error"])

    async def test_removed_trust_empties_the_queue_of_a_device(self):
        running = await self.send("0.txt", "b" * 64)
        dropped = await self.send("1.txt")
        kept = await self.send("2.txt", "b" * 64)
        with self.assertRaises(RuntimeError):
            await self.manager.change_peer(Mock(), PEER, fingerprint=PEER, revoke=True)
        del self.manager.processes[running]
        self.manager.queue.finished(self.manager.jobs[running])
        await self.manager.change_peer(Mock(), PEER, fingerprint=PEER, revoke=True)
        self.assertEqual([item["id"] for item in self.queue.snapshot()], [kept])
        self.assertEqual([item["id"] for item in self.database.load_queue()], [kept])
        job = self.manager.jobs[dropped]
        self.assertEqual(job["status"], "failed")
        self.assertIn("Trust in this device was removed", job["error"])

    async def order(self, *priorities):
        """Queue one file for each priority behind a running transfer."""
        await self.manager.send([PEER], ["C:/running.txt"], [])
        for number, priority in enumerate(priorities, 1):
            await self.manager.send([PEER], [f"C:/{number}.txt"], [], priority=priority)
        return [item["filename"] for item in self.queue.snapshot()]

    async def test_priorities_order_waiting_transfers_and_survive_a_restart(self):
        self.announce()
        self.assertEqual(
            await self.order("low", "normal", "high", "normal", "high"),
            ["3.txt", "5.txt", "2.txt", "4.txt", "1.txt"],
        )
        self.assertEqual(len(self.manager.processes), 1)
        waiting = [item["waiting"] for item in self.queue.snapshot()]
        self.assertEqual(waiting, ["session", *["earlier"] * 4])
        items = {item["filename"]: item for item in self.queue.snapshot()}
        self.assertFalse(items["2.txt"]["can_move_up"])
        self.assertTrue(items["2.txt"]["can_move_down"])

        # Transfers change places only within their priority.
        await self.manager.move_queued(items["4.txt"]["id"], "up")
        with self.assertRaises(RuntimeError):
            await self.manager.move_queued(items["4.txt"]["id"], "up")
        await self.manager.prioritize_queued(items["1.txt"]["id"], "high")
        expected = ["1.txt", "3.txt", "5.txt", "4.txt", "2.txt"]
        self.assertEqual([item["filename"] for item in self.queue.snapshot()], expected)

        self.open()
        await self.queue.start()
        self.addAsyncCleanup(self.close_queue)
        self.assertEqual([item["filename"] for item in self.queue.snapshot()], expected)
        self.assertEqual(self.queue.snapshot()[0]["priority"], "high")

    async def close_queue(self):
        self.manager.closing = True
        await self.queue.close()

    async def test_a_low_priority_starts_after_a_limited_number_of_others(self):
        self.announce()
        await self.order("low")
        started = []
        for number in range(2 * OVERTAKEN_LIMIT + 2):
            await self.manager.send([PEER], [f"C:/high {number}.txt"], [], priority="high")
            job_id = next(iter(self.manager.processes))
            await self.finish(job_id, status="completed")
            started.append(self.manager.jobs[next(iter(self.manager.processes))]["filename"])
        self.assertEqual(started.index("1.txt"), 2 * OVERTAKEN_LIMIT)

    async def test_one_selection_goes_to_every_device_on_its_own(self):
        other, away = "b" * 64, "c" * 64
        self.manager.settings["max_outgoing_sessions"] = 2
        self.announce()
        self.manager.discovery.observe({
            "name": "Other", "address": "192.168.1.60:7878", "peer_id": other,
            "receiver_available": True, "pairing_available": False,
        })
        job_ids, operation_id = await self.manager.send(
            [PEER, other, away], ["C:/a.txt", "C:/b.txt"], []
        )
        self.assertEqual(len(job_ids), 3)
        self.assertEqual(self.statuses(), ["active", "active", "queued"])
        self.assertEqual(
            {self.manager.jobs[job_id]["address"] for job_id in self.manager.processes},
            {ADDRESS, "192.168.1.60:7878"},
        )
        await self.finish(job_ids[0], status="failed", error="The device declined.")
        await self.finish(job_ids[1], status="completed")
        self.assertEqual(self.statuses(), ["failed", "completed", "queued"])
        # The absent device does not stop another transfer.
        later, _ = await self.manager.send([other], ["C:/c.txt"], [])
        self.assertIn(later[0], self.manager.processes)

        with self.assertRaises(RuntimeError):
            await self.manager.remove_operation(operation_id)
        await self.manager.cancel_operation(operation_id)
        self.assertEqual(self.statuses(), ["failed", "completed", "cancelled"])
        self.assertFalse(self.queue.tasks)
        with self.assertRaises(RuntimeError):
            await self.manager.retry_operation(operation_id, other)
        with (
            patch("backend.engine_manager.Path.exists", return_value=True),
            patch("backend.engine_manager.Path.is_dir", return_value=False),
        ):
            await self.manager.retry_operation(operation_id, PEER)
        self.assertEqual(self.statuses(), ["completed", "cancelled", "active"])

        # The list survives a restart, but a transfer that was active did not finish.
        self.open()
        await self.manager.operations.load()
        await self.manager.operations.review()
        self.assertEqual(self.statuses(), ["completed", "cancelled", "interrupted"])

    def statuses(self):
        operation, = self.manager.operations.snapshot()
        return [part["status"] for part in operation["parts"]]

    async def start_operation(self, *names):
        """Send files to a device that is there and to one that is away."""
        self.announce()
        (job_id, _), operation_id = await self.manager.send(
            [PEER, "b" * 64], [f"C:/{name}" for name in names], []
        )
        session = {
            "event": "session_started", "session_id": 1, "direction": "send",
            "file_count": len(names), "peer": ADDRESS,
        }
        await self.manager.handle_event(job_id, session)
        return job_id, operation_id

    async def report(self, job_id, event, filename, **details):
        await self.manager.handle_event(job_id, {
            "event": event, "transfer": {
                "id": int(filename[0]) + 1, "session_id": 1, "filename": filename,
                "direction": "send", "peer": ADDRESS, "total_bytes": 10,
                "resume_key": "s-" + filename[0] * 32,
            },
        } | details)

    def parts(self, peer=PEER):
        """The files and states of what one device gets."""
        operation, = self.manager.operations.operations.values()
        return [
            ([Path(path).name for path in part["paths"]], part["sent"], part["status"])
            for part in operation["parts"].values() if part["peer_id"] == peer
        ]

    async def test_a_session_paused_between_files_leaves_nothing_open(self):
        job_id, operation_id = await self.start_operation("1.txt", "2.txt", "3.txt")
        await self.report(job_id, "transfer_started", "1.txt", offset=0)
        await self.report(job_id, "transfer_completed", "1.txt", sha256="0" * 64)
        await self.manager.handle_event(job_id, {
            "event": "session_finished", "session_id": 1, "cancelled": False, "paused": True,
        })
        await self.finish(job_id, status="paused")
        self.assertEqual(self.parts(), [
            (["1.txt"], ["1.txt"], "completed"), (["2.txt", "3.txt"], [], "paused"),
        ])
        await self.manager.cancel_operation(operation_id)
        self.assertEqual([part[2] for part in self.parts()], ["completed", "cancelled"])
        self.assertFalse(self.queue.tasks)

    async def test_a_resumed_file_leaves_the_others_of_its_session_to_a_retry(self):
        job_id, operation_id = await self.start_operation("1.txt", "2.txt", "3.txt")
        await self.report(job_id, "transfer_started", "1.txt", offset=0)
        await self.report(job_id, "transfer_completed", "1.txt", sha256="0" * 64)
        await self.report(job_id, "transfer_started", "2.txt", offset=0)

        # The application ends without a chance to write anything.
        self.open()
        self.database.initialize()
        await self.manager.operations.load()
        await self.manager.operations.review()
        self.assertEqual(
            self.parts(), [(["1.txt", "2.txt", "3.txt"], ["1.txt"], "interrupted")]
        )
        self.manager.bridge.storage.return_value = [{
            "event": "resume_entry", "source_available": True, "metadata": {
                "key": KEY, "filename": "2.txt", "peer_id": PEER, "address": ADDRESS,
                "total_bytes": 10, "offset": 4, "location": "C:/2.txt", "folder": None,
            },
        }]
        with patch("backend.engine_manager.Path.is_file", return_value=True):
            resumed = await self.manager.resume_transfer(KEY)
        self.assertEqual(self.parts(), [
            (["1.txt", "3.txt"], ["1.txt"], "interrupted"), (["2.txt"], [], "active"),
        ])
        # The device cannot be reached, but the saved data stays usable.
        await self.finish(resumed, status="failed", error="lost")
        part = self.manager.operations.find(operation_id)["parts"][resumed]
        self.assertEqual(part["resume_keys"], [KEY])
        with (
            patch("backend.engine_manager.Path.exists", return_value=True),
            patch("backend.engine_manager.Path.is_dir", return_value=False),
            patch("backend.engine_manager.Path.is_file", return_value=True),
        ):
            await self.manager.retry_operation(operation_id, PEER)
        self.assertEqual(sorted(self.parts()), [
            (["1.txt"], ["1.txt"], "completed"), (["2.txt"], [], "active"),
            (["3.txt"], [], "queued"),
        ])

    async def test_a_transfer_that_just_returned_to_the_queue_can_be_changed(self):
        for action in ("cancel", "remove", "priority"):
            with self.subTest(action=action):
                self.open()
                await self.queue.start()
                self.announce()
                (job_id, _), operation_id = await self.manager.send(
                    [PEER, "b" * 64], ["C:/1.txt"], []
                )
                self.queue.worker.cancel()
                task = self.queue.running.pop(job_id)
                del self.manager.processes[job_id]
                self.queue.returned.append(task)
                if action == "cancel":
                    await self.manager.cancel_operation(operation_id)
                    self.assertFalse(self.queue.tasks)
                elif action == "remove":
                    await self.manager.remove_queued(job_id)
                    self.assertNotIn(job_id, [item["id"] for item in self.queue.tasks])
                else:
                    await self.manager.prioritize_queued(job_id, "high")
                    self.assertEqual(self.queue.find(job_id)["priority"], "high")
                self.assertFalse(self.queue.returned)
                await self.manager.clear_queue()

    async def test_the_last_state_of_an_operation_is_the_one_that_is_saved(self):
        _, operation_id = await self.start_operation("1.txt")
        operation = self.manager.operations.find(operation_id)
        save = self.database.save_operation
        delays = iter((0.2, 0))

        def slow(saved):
            time.sleep(next(delays))
            save(saved)

        with patch.object(self.database, "save_operation", side_effect=slow):
            first = asyncio.create_task(self.manager.operations.save(operation))
            await asyncio.sleep(0.05)
            operation["label"] = "changed"
            await asyncio.gather(first, self.manager.operations.save(operation))
        self.assertEqual(self.database.load_operations()[0]["label"], "changed")

    async def test_an_accepted_transfer_survives_a_storage_error(self):
        self.announce()
        save = self.database.save_queue
        with patch.object(
            self.database, "save_queue", side_effect=[None, sqlite3.OperationalError("full")]
        ) as saved:
            with self.assertLogs("backend.transfer_queue"):
                (job_id,), _ = await self.manager.send([PEER], ["C:/1.txt"], [])
            save(saved.call_args_list[0].args[0])
        self.assertFalse(self.manager.processes)
        self.assertEqual([task["id"] for task in self.queue.tasks], [job_id])
        self.assertTrue(self.queue.changed.is_set())
        await self.advance()
        self.assertIn(job_id, self.manager.processes)

    async def test_a_retry_that_finds_no_place_can_be_repeated(self):
        job_id, operation_id = await self.start_operation("1.txt")
        await self.finish(job_id, status="failed", error="lost")
        with (
            patch("backend.engine_manager.Path.exists", return_value=True),
            patch("backend.engine_manager.Path.is_dir", return_value=False),
        ):
            with patch("backend.transfer_queue.QUEUE_LIMIT", 1), self.assertRaises(RuntimeError):
                await self.manager.retry_operation(operation_id, PEER)
            self.assertEqual(self.parts(), [(["1.txt"], [], "failed")])
            await self.manager.retry_operation(operation_id, PEER)
        self.assertEqual(self.parts(), [(["1.txt"], [], "active")])

    async def test_clearing_the_queue_keeps_paused_and_active_transfers(self):
        self.announce()
        await self.order("normal", "high")
        self.queue.tasks[0]["state"] = "paused"
        self.assertEqual(await self.manager.clear_queue(), 1)
        self.assertEqual([item["filename"] for item in self.queue.snapshot()], ["1.txt"])
        self.assertEqual(len(self.manager.processes), 1)

    async def test_a_device_without_an_address_needs_discovery(self):
        self.manager.settings["automatic_discovery"] = False
        with self.assertRaises(ValueError):
            await self.manager.send([PEER], ["C:/a.txt"], [])
        # The last known address is enough, but it still has to prove its identity.
        self.manager.profiles.names[PEER] = "Laptop"
        self.manager.profiles.seen(PEER, ADDRESS)
        (job_id,), _ = await self.manager.send([PEER], ["C:/a.txt"], [])
        self.assertEqual(self.manager.jobs[job_id]["address"], ADDRESS)

    async def test_a_queue_that_cannot_be_saved_starts_nothing(self):
        running = await self.send("0.txt")
        await self.send("1.txt")
        self.announce()
        with patch.object(self.database, "save_queue", side_effect=sqlite3.OperationalError):
            with self.assertRaises(sqlite3.OperationalError):
                await self.send("2.txt")
            with self.assertRaises(sqlite3.OperationalError):
                await self.finish(running)
        self.assertFalse(self.manager.processes)
        self.assertEqual([name for name, _ in self.shown()], ["1.txt"])

    async def test_an_older_profile_gets_no_limits_and_keeps_its_settings(self):
        with closing(sqlite3.connect(self.database.path)) as connection, connection:
            connection.execute("ALTER TABLE settings DROP COLUMN send_limit")
            connection.execute("ALTER TABLE settings DROP COLUMN receive_limit")
            connection.execute("DROP TABLE queue")
            connection.execute("UPDATE settings SET device_name = 'Older'")
        self.database.initialize()
        settings = self.database.get_settings()
        self.assertEqual(
            (settings["device_name"], settings["send_limit"], settings["receive_limit"]),
            ("Older", None, None),
        )
        self.assertEqual(self.database.load_queue(), [])
        self.database.update_settings(settings | {"receive_limit": 3})
        self.assertEqual(self.database.get_settings()["receive_limit"], 3)


if __name__ == "__main__":
    unittest.main()
