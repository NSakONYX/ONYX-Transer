import asyncio
import socket
import sqlite3
import ssl
import struct
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import AsyncMock, Mock, patch
from urllib.parse import urlencode

from websockets.sync.client import connect

from backend.config import ENGINE_PATH
from backend.database import TRANSFER_COLUMNS, Database
from backend.engine_manager import RECENT_JOB_LIMIT, EngineManager
from backend.tests.test_desktop import (
    allow_incoming,
    desktop,
    read_state,
    request,
    wait_for,
)
from backend.transfer_manager import RECENT_TRANSFER_LIMIT


def row(number, **changes):
    return {
        "id": f"job:{number:05}",
        "job_id": "job",
        "engine_id": number,
        "filename": f"File {number} \u017bo\u0142\u0107 100%.txt",
        "direction": "send" if number % 2 else "receive",
        "peer": "127.0.0.1:7878",
        "peer_name": "Pracownia \u0141\u00f3d\u017a" if number % 2 else None,
        "total_bytes": 100,
        "transferred_bytes": 100,
        "percentage": 100.0,
        "speed_bps": 50.0,
        "eta_seconds": 0.0,
        "status": "completed" if number % 2 else "failed",
        "sha256": None,
        "error": None,
        "started_at": "2026-01-01T10:00:00+00:00",
        "finished_at": "2026-01-01T10:00:02+00:00",
        "resume_key": None,
    } | changes


def insert_rows(database, rows):
    columns = ", ".join(TRANSFER_COLUMNS)
    placeholders = ", ".join("?" for _ in TRANSFER_COLUMNS)
    with closing(database.connect()) as connection, connection:
        connection.executemany(
            f"INSERT INTO transfers ({columns}) VALUES ({placeholders})",
            (tuple(record[column] for column in TRANSFER_COLUMNS) for record in rows),
        )


class DatabaseHistoryTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.database = Database(Path(directory.name) / "history.db")
        self.database.initialize()

    def test_existing_settings_enable_new_features_after_migration(self):
        original = self.database.get_settings() | {"device_name": "Saved-Device"}
        self.database.update_settings(original)
        with closing(self.database.connect()) as connection, connection:
            connection.execute("ALTER TABLE settings DROP COLUMN automatic_discovery")
            connection.execute("ALTER TABLE settings DROP COLUMN incoming_pairing")
            connection.execute("ALTER TABLE settings DROP COLUMN incoming_transfers")

        self.database.initialize()
        self.assertEqual(self.database.get_settings(), original)
        disabled = original | {
            "automatic_discovery": False,
            "incoming_pairing": False,
            "incoming_transfers": False,
        }
        self.database.update_settings(disabled)
        self.database.initialize()
        self.assertEqual(self.database.get_settings(), disabled)

    def test_large_history_stable_pages_search_and_filters(self):
        self.assertEqual(
            self.database.get_history(),
            {
                "items": [],
                "total": 0,
                "limit": 50,
                "offset": 0,
            },
        )
        insert_rows(self.database, (row(number) for number in range(6000)))
        page = self.database.get_history()
        next_page = self.database.get_history(offset=50)
        self.assertEqual(page["total"], 6000)
        self.assertEqual(next_page["total"], 6000)
        self.assertEqual(
            [item["id"] for item in page["items"]],
            [f"job:{number:05}" for number in range(5999, 5949, -1)],
        )
        self.assertEqual(next_page["items"][0]["id"], "job:05949")
        self.assertEqual(self.database.get_history(offset=6000)["items"], [])
        self.assertEqual(
            self.database.get_history(limit=1, order="asc")["items"][0]["id"],
            "job:00000",
        )
        self.assertEqual(
            self.database.get_history(
                search="\u0141\u00d3D\u0179", direction="send", status="completed"
            )["total"],
            3000,
        )
        self.assertEqual(
            self.database.get_history(
                search="\u017bo\u0142\u0107 100%", direction="receive", status="failed"
            )["total"],
            3000,
        )
        self.assertEqual(self.database.get_history(search="_")["total"], 0)
        self.assertEqual(self.database.get_history(search="' OR 1=1 --")["total"], 0)
        self.assertEqual(
            self.database.get_history(direction="send", status="failed")["total"], 0
        )
        restarted = Database(self.database.path)
        restarted.initialize()
        self.assertEqual(restarted.get_history(search="pracownia")["total"], 3000)

    def test_count_and_results_use_same_snapshot_during_write(self):
        self.database.save_transfer(row(0))
        counting = threading.Event()
        wrote = threading.Event()
        database = self.database

        class PausedReader(Database):
            def connect(self):
                connection = super().connect()

                def before_execute(sql):
                    if sql.startswith("SELECT COUNT"):
                        counting.set()
                        wrote.wait(5)

                connection.set_trace_callback(before_execute)
                return connection

        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(PausedReader(database.path).get_history, search="File")
            try:
                self.assertTrue(counting.wait(5))
                database.save_transfer(row(1))
            finally:
                wrote.set()
            observed = result.result(timeout=5)

        self.assertEqual(observed["total"], 1)
        self.assertEqual([item["id"] for item in observed["items"]], ["job:00000"])
        self.assertEqual(database.get_history(search="File")["total"], 2)

    def test_legacy_rows_survive_migration_and_interruption(self):
        self.database.save_transfer(row(0, status="active", finished_at=None))
        with closing(self.database.connect()) as connection, connection:
            connection.execute("ALTER TABLE transfers DROP COLUMN peer_name")
            connection.execute("DROP INDEX idx_transfers_started_at_id")
            connection.execute(
                "CREATE INDEX idx_transfers_started_at ON transfers(started_at DESC)"
            )
        self.database.initialize()
        with closing(self.database.connect()) as connection:
            indexes = {
                index["name"]
                for index in connection.execute("PRAGMA index_list(transfers)")
            }
            self.assertIn("idx_transfers_started_at_id", indexes)
            self.assertNotIn("idx_transfers_started_at", indexes)
        record = self.database.get_history()["items"][0]
        self.assertEqual(record["status"], "interrupted")
        self.assertIsNone(record["peer_name"])
        self.assertIsNotNone(record["finished_at"])
        self.assertEqual(self.database.get_history(search="127.0.0.1")["total"], 1)


def event(kind, number):
    return {
        "event": kind,
        "transfer": {
            "id": number,
            "filename": f"File {number}.txt",
            "direction": "send",
            "peer": "127.0.0.1:7878",
            "total_bytes": 100,
        },
        "sha256": "a" * 64,
        "message": "Test failure",
    }


class StateRetentionTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.directory = TemporaryDirectory()
        self.addAsyncCleanup(asyncio.to_thread, self.directory.cleanup)
        self.database = Database(Path(self.directory.name) / "state.db")
        self.database.initialize()
        security = Mock()
        security.get_peer.return_value = {"name": "Trusted name"}
        self.manager = EngineManager(
            self.database, self.database.get_settings(), security
        )
        self.manager.bridge.storage = AsyncMock(return_value=[])

    def track(self, job_id, process=None):
        self.manager.jobs[job_id] = {
            "id": job_id,
            "kind": "send",
            "status": "running",
            "error": None,
            "peer_id": "a" * 64,
            "stop_requested": False,
        }
        self.manager.processes[job_id] = process or object()

    async def test_cancel_submits_once_and_waits_for_session_completion(self):
        manager = self.manager
        self.track("send")
        manager.bridge.cancel_session = AsyncMock()
        await manager.handle_event("send", {
            "event": "session_started", "session_id": 1, "direction": "send",
            "file_count": 1, "peer": "127.0.0.1:7878",
        })
        started = event("transfer_awaiting_receiver", 2)
        started["transfer"]["session_id"] = 1
        await manager.handle_event("send", started)

        self.assertEqual(await asyncio.gather(
            manager.cancel_session("send:1"), manager.cancel_session("send:1"),
        ), ["submitted", "submitted"])
        manager.bridge.cancel_session.assert_awaited_once_with(manager.processes["send"], 1)
        self.assertTrue(manager.snapshot()["sessions"][0]["cancel_requested"])

        await manager.handle_event("send", {
            "event": "transfer_cancelled", "transfer": started["transfer"],
        })
        self.assertEqual(manager.snapshot()["transfers"][0]["status"], "active")
        self.assertEqual(self.database.get_history(status="cancelled")["total"], 0)

        await manager.handle_event("send", {
            "event": "session_finished", "session_id": 1, "cancelled": True,
        })
        self.assertEqual(await manager.cancel_session("send:1"), "cancelled")
        self.assertEqual(manager.snapshot()["transfers"][0]["status"], "cancelled")
        self.assertEqual(manager.snapshot()["history_revision"], 1)
        self.assertEqual(self.database.get_history(status="cancelled")["total"], 1)

    async def test_pruning_preserves_active_requests_and_durable_history(self):
        manager = self.manager
        self.track("active")
        self.track("left")
        self.track("right")
        manager.pending_requests["server:1"] = {"job_id": "server", "status": "pending"}
        manager.jobs["previous-server"] = {
            "id": "previous-server",
            "kind": "server",
            "finished_at": "2000-01-01",
        }
        await manager.handle_event("active", event("transfer_started", 1))

        await manager.handle_event("left", event("transfer_completed", 0))

        async def send(job_id, start=0):
            for number in range(start, RECENT_TRANSFER_LIMIT):
                await manager.handle_event(job_id, event("transfer_completed", number))

        await asyncio.gather(send("left", start=1), send("right"))
        completed = manager.snapshot()["transfers"]
        self.assertEqual(len(completed), RECENT_TRANSFER_LIMIT + 1)
        self.assertEqual(completed[0]["id"], "active:1")
        self.assertEqual(manager.history_revision, 2 * RECENT_TRANSFER_LIMIT)
        self.assertEqual(len(manager.snapshot()["pending_requests"]), 1)

        # The old event is outside the live cache while its job is still running.
        self.assertNotIn("left:0", manager.transfer_manager.transfers)
        await manager.handle_event("left", event("transfer_started", 0))
        await manager.handle_event("left", event("transfer_failed", 0))
        self.assertNotIn("left:0", manager.transfer_manager.transfers)
        self.assertEqual(manager.history_revision, 2 * RECENT_TRANSFER_LIMIT)
        self.assertEqual(
            self.database.get_history(status="completed")["total"],
            2 * RECENT_TRANSFER_LIMIT,
        )

        exited = Mock(wait=AsyncMock(return_value=0))

        async def no_events(_):
            for item in ():
                yield item

        manager.bridge.read_events = no_events
        for number in range(RECENT_JOB_LIMIT + 12):
            job_id = f"old-{number}"
            self.track(job_id, exited)
            await manager.watch_process(job_id, exited)
        await manager.watch_process("active", exited)

        self.assertEqual(set(manager.processes), {"left", "right"})
        self.assertIn("previous-server", manager.jobs)
        self.assertEqual(len(manager.jobs), RECENT_JOB_LIMIT + 2)
        self.assertEqual(self.database.get_history(status="interrupted")["total"], 1)
        self.assertEqual(
            self.database.get_history()["total"], 2 * RECENT_TRANSFER_LIMIT + 1
        )

    async def test_failed_write_retains_terminal_state_until_retry(self):
        self.track("send")
        database = self.database
        attempted = threading.Event()

        def unavailable(_):
            attempted.set()
            raise sqlite3.OperationalError("simulated temporary failure")

        await self.manager.handle_event("send", event("transfer_started", 1))
        with (
            self.assertLogs("backend.engine_manager", "ERROR"),
            patch.object(database, "save_transfer", side_effect=unavailable),
        ):
            retry = asyncio.create_task(
                self.manager.handle_event("send", event("transfer_completed", 1))
            )
            self.assertTrue(await asyncio.to_thread(attempted.wait, 3))
            while "storage_error" not in self.manager.jobs["send"]:
                await asyncio.sleep(0)
            self.assertEqual(
                self.manager.snapshot()["transfers"][0]["status"], "completed"
            )
            self.assertEqual(self.manager.history_revision, 0)
            self.assertEqual(database.get_history(status="active")["total"], 1)
        await asyncio.wait_for(retry, 4)
        self.assertEqual(database.get_history(status="completed")["total"], 1)
        self.assertEqual(self.manager.history_revision, 1)


class HistorySettingsApiTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def test_query_validation_history_and_settings_survive_reopen(self):
        profile = self.root / "profile"
        database = Database(profile / "onyx.db")
        database.initialize()
        database.save_transfer(row(1))
        with desktop(profile) as (_, token, events):
            port = events.get(timeout=15)["port"]
            query = urlencode(
                {
                    "search": "\u0142\u00f3d\u017a",
                    "direction": "send",
                    "status": "completed",
                    "order": "asc",
                }
            )
            status, data = request(port, token, "history?" + query)
            self.assertEqual(status, 200)
            self.assertEqual(
                data["items"][0]["peer_name"], "Pracownia \u0141\u00f3d\u017a"
            )
            for query in (
                "limit=201",
                "limit=0",
                "offset=-1",
                "offset=9223372036854775808",
                "direction=invalid",
                "status=rejected",
                "order=random",
                "search=" + "a" * 129,
            ):
                with self.subTest(query=query):
                    self.assertEqual(request(port, token, "history?" + query)[0], 422)
            self.assertEqual(
                request(port, token, "history?search=%27%20OR%201%3D1%20--")[1][
                    "total"
                ],
                0,
            )

            initial = request(port, token, "settings")[1]["settings"]
            for field, value in (
                ("device_name", "Bad Name"),
                ("max_outgoing_sessions", 17),
                ("receive_directory", "relative path"),
            ):
                with self.subTest(field=field):
                    code, _ = request(
                        port, token, "settings", initial | {field: value}, method="PUT"
                    )
                    self.assertIn(code, (400, 422))
            occupied = self.root / "existing file"
            occupied.touch()
            code, _ = request(
                port,
                token,
                "settings",
                initial | {"receive_directory": str(occupied)},
                method="PUT",
            )
            self.assertEqual(code, 400)
            self.assertEqual(request(port, token, "settings")[1]["settings"], initial)

            destination = self.root / "Odebrane pliki \u0141\u00f3d\u017a"
            updated = initial | {
                "device_name": "History-Test",
                "max_outgoing_sessions": 8,
                "receive_directory": str(destination),
            }
            url = f"ws://127.0.0.1:{port}/ws"
            with connect(url, subprotocols=["onyx", token], proxy=None) as websocket:
                self.assertEqual(read_state(websocket)["settings"], initial)
                self.assertEqual(
                    request(port, token, "settings", updated, method="PUT"),
                    (
                        200,
                        {"settings": updated, "server_restart_required": False},
                    ),
                )
                self.assertEqual(read_state(websocket)["settings"], updated)
            self.assertTrue(destination.is_dir())
            self.assertEqual(list(destination.iterdir()), [])

        with desktop(profile) as (_, token, events):
            port = events.get(timeout=15)["port"]
            self.assertEqual(request(port, token, "settings")[1]["settings"], updated)
            self.assertEqual(request(port, token, "history")[1]["total"], 1)

    @unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
    def test_restart_applies_settings_and_protects_active_receiver(self):
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", 7878))
            except OSError:
                self.skipTest("Receiver port already in use")

        profile = self.root / "receiver"
        with desktop(profile) as (_, token, events):
            port = events.get(timeout=15)["port"]

            def api(path, body=None, method=None):
                return request(port, token, path, body, method=method)

            def listening():
                return next(
                    (job for job in api("state")[1]["jobs"] if job["ready"]), None
                )

            self.assertEqual(api("server/restart", method="POST")[0], 409)
            original = allow_incoming(api)
            settings = api("settings")[1]["settings"]
            self.assertFalse(
                api("settings", settings | {"max_outgoing_sessions": 6}, "PUT")[1][
                    "server_restart_required"
                ]
            )
            self.assertTrue(
                api(
                    "settings",
                    settings | {"receive_directory": str(self.root / "next folder")},
                    "PUT",
                )[1]["server_restart_required"]
            )

            security = profile / "security"
            context = ssl.create_default_context(cafile=str(security / "ca.pem"))
            context.load_cert_chain(security / "device.pem", security / "device.key")
            with (
                socket.create_connection(("127.0.0.1", 7878), timeout=5) as raw,
                context.wrap_socket(raw, server_hostname="onyx.invalid") as peer,
            ):
                peer.sendall(b"ONB4" + struct.pack(">H", 1))
                self.assertEqual(peer.recv(1), b"\x01")
                self.assertEqual(api("server/restart", method="POST")[0], 409)
                self.assertEqual(listening()["id"], original["id"])
                self.assertTrue(api("settings")[1]["server_restart_required"])

            def restart():
                code, result = api("server/restart", method="POST")
                return result if code == 202 else None

            replacement = wait_for(restart)
            self.assertNotEqual(replacement["job_id"], original["id"])
            self.assertEqual(wait_for(listening)["id"], replacement["job_id"])
            self.assertFalse(api("settings")[1]["server_restart_required"])
            self.assertEqual(api("server/restart", method="POST")[0], 409)
