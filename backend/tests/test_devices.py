"""Rules that belong to paired devices, and connections by address."""

import asyncio
import hashlib
import sqlite3
import time
import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import AsyncMock, Mock, patch

from backend import incoming
from backend.config import ENGINE_PATH
from backend.database import Database
from backend.direct_connection import Responder, parse_address
from backend.engine_manager import EngineManager
from backend.pairing import Pairing
from backend.tests import test_lan_pairing
from backend.tests.test_lan_pairing import eventually

PEER, OTHER = "a" * 64, "b" * 64
MIB = 1024 * 1024


class ProfileTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = TemporaryDirectory()
        self.addAsyncCleanup(asyncio.to_thread, directory.cleanup)
        self.root = Path(directory.name)
        self.database = Database(self.root / "state.db")
        self.database.initialize()
        self.peers = [{"name": "Laptop", "fingerprint": PEER}, {"name": "PC", "fingerprint": OTHER}]
        await self.open()

    async def open(self):
        security = Mock()
        security.list_peers.side_effect = lambda: self.peers
        security.get_peer.side_effect = lambda fingerprint: next(
            peer for peer in self.peers if peer["fingerprint"] == fingerprint
        )
        self.manager = EngineManager(self.database, self.database.get_settings(), security)
        self.manager.bridge.storage = AsyncMock(return_value=[])
        self.manager.bridge.send_decision = AsyncMock()
        self.manager.bridge.relocate = AsyncMock()
        await self.manager.profiles.load()

    async def test_choices_survive_a_restart_and_end_with_the_trust(self):
        manager = self.manager
        await manager.change_profile(PEER, {"alias": "Studio", "favorite": True, "priority": "low"})
        profile = await manager.change_profile(PEER, {"auto_accept": True})
        self.assertEqual((profile["alias"], profile["auto_accept_limit"]), ("Studio", 1024 * MIB))
        home = await manager.save_group("Home", [PEER, OTHER, PEER])
        await manager.save_group("Work", [PEER])
        with self.assertRaises(RuntimeError):
            await manager.save_group("home", [])
        with self.assertRaises(ValueError):
            await manager.save_group("Unknown", ["c" * 64])

        await self.open()
        manager = self.manager
        shown = manager.snapshot()
        self.assertEqual(shown["device_profiles"][0]["alias"], "Studio")
        self.assertEqual(
            [(group["name"], group["members"]) for group in shown["device_groups"]],
            [("Home", [PEER, OTHER]), ("Work", [PEER])],
        )
        await manager.delete_group(home["id"])
        self.assertTrue(manager.profiles.get(PEER)["auto_accept"])

        await manager.change_peer(Mock(), PEER, fingerprint=PEER, revoke=True)
        self.assertFalse(manager.profiles.get(PEER)["auto_accept"])
        self.assertEqual(manager.snapshot()["device_groups"][0]["members"], [])
        self.assertEqual(self.database.load_profiles(), {})
        with self.assertRaises(ValueError):
            await manager.save_group("Again", [PEER])

        # Pairing the same device again starts without the earlier permission.
        await manager.change_peer(lambda: self.peers[0], fingerprint=PEER)
        self.assertFalse(manager.profiles.get(PEER)["auto_accept"])
        self.assertIsNotNone(manager.profiles.get(PEER)["paired_at"])

    async def test_a_device_that_lost_trust_elsewhere_leaves_nothing_behind(self):
        await self.manager.change_profile(PEER, {"auto_accept": True})
        await self.manager.save_group("Home", [PEER, OTHER])
        self.peers = self.peers[1:]
        await self.open()
        self.assertEqual(self.manager.snapshot()["device_profiles"], [])
        self.assertEqual(self.database.load_profiles(), {})
        self.assertEqual(self.manager.snapshot()["device_groups"][0]["members"], [OTHER])

    async def offer(self, number, size, **changes):
        """Do what the engine reports for a new request, and wait for the rules."""
        manager = self.manager
        manager.jobs.setdefault("server", {
            "id": "server", "kind": "server", "stop_requested": False, "status": "running",
            "ready": True,
        })
        manager.processes.setdefault("server", object())
        await manager.handle_event("server", {
            "event": "session_started", "session_id": number, "direction": "receive",
            "file_count": 1, "peer": "192.168.1.20:5000",
        })
        event = {
            "event": "incoming_request", "request_id": number, "session_id": number,
            "peer_id": PEER, "filename": f"{number}.bin", "total_bytes": size,
            "receive_directory": str(self.root), "resuming": False, "taken_names": [],
        } | changes
        await manager.handle_event("server", event)
        await self.settle()
        if manager.bridge.relocate.await_count:
            _, _, directory, _ = manager.bridge.relocate.await_args.args
            manager.bridge.relocate.reset_mock()
            await manager.handle_event("server", event | {"receive_directory": directory})
            await self.settle()
        return manager.pending_requests[f"server:{number}"]

    async def settle(self):
        while self.manager.incoming.tasks:
            await asyncio.gather(*self.manager.incoming.tasks)
            await asyncio.sleep(0)

    async def test_auto_accept_needs_consent_and_respects_every_limit(self):
        decisions = self.manager.bridge.send_decision
        self.assertEqual((await self.offer(1, 10))["status"], "pending")
        await self.manager.change_profile(
            PEER, {"auto_accept": True, "auto_accept_limit": 100 * MIB}
        )
        accepted = await self.offer(2, 60 * MIB)
        self.assertEqual(accepted["status"], "responded")
        decisions.assert_awaited_once()
        notice, = self.manager.snapshot()["auto_accepted"]
        self.assertEqual((notice["filename"], notice["peer_id"]), ("2.bin", PEER))

        for number, changes in enumerate((
            {"total_bytes": 101 * MIB},
            # Parallel transfers share the limit.
            {"total_bytes": 60 * MIB},
            {"total_bytes": 10, "resuming": True},
            {"total_bytes": 10, "taken_names": ["x"]},
            {"total_bytes": 10, "folder": {"file_count": 1, "saved_name": "x", "update": True}},
            {"total_bytes": 10, "peer_id": OTHER},
        ), 3):
            with self.subTest(changes=changes):
                self.assertEqual((await self.offer(number, 0, **changes))["status"], "pending")
        decisions.assert_awaited_once()

        await self.manager.handle_event("server", {
            "event": "session_finished", "session_id": 2, "cancelled": False, "paused": False,
        })
        with patch.object(incoming, "space_on_volume", return_value=(1, incoming.SPACE_MARGIN + 5)):
            low = await self.offer(20, 6)
            self.assertEqual(low["status"], "pending")
            self.assertIn("disk space", low["notice"])
        with patch.object(
            incoming, "space_on_volume", return_value=(1, incoming.SPACE_MARGIN + 15 * MIB)
        ):
            self.assertEqual((await self.offer(21, 10 * MIB))["status"], "responded")
            # The space is promised to the first transfer, although nothing is written yet.
            self.assertEqual((await self.offer(22, 10 * MIB))["status"], "pending")

        self.manager.jobs["server"]["stop_requested"] = True
        self.assertEqual((await self.offer(30, 10))["status"], "pending")

    async def test_auto_accept_ignores_requests_that_ended_meanwhile(self):
        manager = self.manager
        decisions = manager.bridge.send_decision
        await manager.change_profile(PEER, {"auto_accept": True})

        def ending(event):
            async def objection(*_):
                await manager.handle_event("server", event)
            return objection

        for number, event in enumerate((
            {"event": "request_closed", "request_id": 1, "decision": "expired"},
            {"event": "session_finished", "session_id": 2, "cancelled": True, "paused": False},
        ), 1):
            with self.subTest(event=event), patch.object(
                manager.incoming, "objection", ending(event)
            ):
                try:
                    await self.offer(number, 10)
                except KeyError:
                    # The request is gone.
                    pass
        decisions.assert_not_awaited()

        # An answer that cannot be delivered leaves the request to the user.
        decisions.side_effect = OSError("closed")
        with self.assertLogs("backend.incoming"):
            self.assertEqual((await self.offer(3, 10))["status"], "pending")
        with self.assertRaises(OSError):
            await manager.approve_request("server:3", True)
        self.assertEqual(manager.pending_requests["server:3"]["status"], "pending")
        self.assertFalse(manager.incoming.reserved)
        self.assertFalse(manager.snapshot()["auto_accepted"])

    async def test_an_unreachable_folder_does_not_block_the_manager(self):
        manager = self.manager
        await manager.change_profile(PEER, {"auto_accept": True})

        def stuck(_):
            time.sleep(0.5)
            return 1, 10 ** 15

        with (
            patch.object(incoming, "space_on_volume", side_effect=stuck),
            patch.object(incoming, "STORAGE_SECONDS", 0.05),
        ):
            request = await self.offer(1, 10)
        self.assertEqual(request["status"], "pending")
        self.assertIn("not available", request["notice"])
        manager.bridge.send_decision.assert_not_awaited()

    async def test_a_device_has_its_own_directory(self):
        own = self.root / "From laptop"
        own.mkdir()
        await self.manager.change_profile(
            PEER, {"receive_directory": str(own), "organize": "month"}
        )
        request = await self.offer(1, 10)
        self.assertEqual(request["status"], "pending")
        self.assertEqual(Path(request["receive_directory"]).parent, own.resolve())
        self.assertIsNone(request["notice"])

        await self.manager.change_profile(
            PEER, {"receive_directory": str(self.root / "Missing drive"), "auto_accept": True}
        )
        request = await self.offer(2, 10)
        self.assertEqual(request["status"], "pending")
        self.assertIn("not available", request["notice"])
        self.assertFalse((self.root / "Missing drive").exists())
        self.manager.bridge.send_decision.assert_not_awaited()


class AddressTests(unittest.TestCase):
    def test_only_local_ipv4_addresses_are_accepted(self):
        self.assertEqual(parse_address(" 192.168.1.20 "), ("192.168.1.20", 7878))
        self.assertEqual(parse_address("10.0.0.5:9000"), ("10.0.0.5", 9000))
        for value in (
            "", "8.8.8.8", "example.com", "192.168.1", "192.168.1.20:0", "192.168.1.20:x",
            "fe80::1", "192.168.1.20/24", "0.0.0.0", "192.168.1.20:70000",
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                parse_address(value)

    def test_unexpected_answers_are_ignored(self):
        found = Mock()
        responder = Responder(found)
        for data, source in (
            (b"ONX4_DEVICE|Laptop|7878|" + b"a" * 64, "8.8.8.8"),
            (b"ONX4_DEVICE|Laptop|7878|" + b"z" * 64, "192.168.1.9"),
            (b"ONX4_DEVICE|<b>|7878|" + b"a" * 64, "192.168.1.9"),
            (b"ONX4_DEVICE|Laptop|0|" + b"a" * 64, "192.168.1.9"),
            (b"\xff\xfe", "192.168.1.9"),
        ):
            responder.datagram_received(data, (source, 7879))
        found.assert_not_called()
        responder.datagram_received(b"ONX4_DEVICE|Laptop|7878|" + b"a" * 64, ("192.168.1.9", 7879))
        found.assert_called_once_with("192.168.1.9", 7878, "Laptop", PEER)


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class DirectConnectionTests(unittest.IsolatedAsyncioTestCase):
    """Two real profiles that find each other only by the address."""

    profile = test_lan_pairing.ProtocolTests.profile
    phase = test_lan_pairing.ProtocolTests.phase
    listening = test_lan_pairing.ProtocolTests.listening
    result = test_lan_pairing.ProtocolTests.result
    verify_and_confirm = test_lan_pairing.ProtocolTests.verify_and_confirm

    async def asyncSetUp(self):
        directory = TemporaryDirectory(prefix="onyx-direct-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.sender = self.profile("Initiator")
        self.receiver = self.profile("Receiver")
        for manager in (self.sender, self.receiver):
            manager.settings["automatic_discovery"] = False
        self.receiver.pairing = Pairing(self.receiver, "127.0.0.1", 0)
        await self.receiver.pairing.configure()
        self.sender.pairing.port = self.receiver.pairing.server.sockets[0].getsockname()[1]
        self.receiver_id = self.receiver.security.identity()["fingerprint"]

    async def connect(self, address="127.0.0.1", **options):
        self.sender.direct.start(address, **options)
        await self.sender.direct.task
        return self.sender.direct.snapshot()

    async def test_pairing_and_a_transfer_without_discovery(self):
        self.receiver.receiver.start()
        await self.listening()
        found = await self.connect()
        self.assertEqual((found["status"], found["fingerprint"]), ("unknown", self.receiver_id))
        # Finding a device does not make it trusted.
        self.assertEqual(self.sender.security.list_peers(), [])
        with self.assertRaises(ValueError):
            await self.sender.send([self.receiver_id], [str(self.root)], [])
        with self.assertRaises(ValueError):
            self.sender.pairing.start("c" * 64, found["endpoint"])

        self.sender.pairing.start(self.receiver_id, found["endpoint"])
        receiver = await self.phase(self.receiver, "request")
        self.receiver.pairing.act(receiver.id, "accept", None)
        sender = await self.phase(self.sender, "code")
        code = self.receiver.pairing.get_code(receiver.id)
        await self.verify_and_confirm(sender, receiver, code)
        await self.result(self.sender, "success")

        found = await self.connect()
        self.assertEqual((found["status"], found["name"]), ("paired", "Receiver"))
        self.assertEqual(len(self.sender.security.list_peers()), 1)
        source = self.root / "sent.bin"
        source.write_bytes(bytes(range(251)) * 4096)
        await self.sender.send([self.receiver_id], [str(source)], [])
        request = await eventually(
            lambda: next(iter(self.receiver.pending_requests.values()), None)
        )
        await self.receiver.approve_request(request["id"], True)
        received = self.root / "Receiver" / "received" / source.name
        await eventually(received.is_file)
        await eventually(lambda: self.sender.database.get_history(status="completed")["total"])
        entry, = self.sender.database.get_history()["items"]
        self.assertEqual(entry["network_bytes"], source.stat().st_size)
        self.assertEqual((entry["peer_id"], entry["source"]), (self.receiver_id, str(source)))
        self.assertEqual(hashlib.sha256(received.read_bytes()).hexdigest(), entry["sha256"])

    async def test_an_identity_is_checked_even_if_the_receiver_is_off(self):
        with patch("backend.direct_connection.RECEIVER_PORT", 9):
            found = await self.connect("127.0.0.1:9")
            self.assertEqual((found["status"], found["name"]), ("unknown", "Receiver"))

            # Another device now has the address of a paired one.
            self.sender.profiles.names[PEER] = "Laptop"
            self.sender.profiles.seen(PEER, "127.0.0.1:9")
            found = await self.connect("127.0.0.1:9")
            self.assertEqual((found["status"], found["expected"]), ("mismatch", PEER))
            self.assertNotIn(PEER, self.sender.direct.verified)

            self.receiver.pairing.stop_listening()
            self.assertEqual((await self.connect("127.0.0.1:9"))["status"], "unavailable")

    async def test_an_attempt_can_be_cancelled(self):
        async def never(*_):
            await asyncio.Event().wait()

        with patch("backend.direct_connection.read_identity", side_effect=never):
            self.sender.direct.start("127.0.0.1")
            with self.assertRaises(RuntimeError):
                self.sender.direct.start("127.0.0.1")
            await asyncio.sleep(0)
            self.sender.direct.cancel()
            await self.sender.direct.task
        self.assertEqual(self.sender.direct.snapshot()["status"], "cancelled")


class MigrationTests(unittest.TestCase):
    def test_an_older_profile_gets_no_new_permissions(self):
        with TemporaryDirectory() as directory:
            database = Database(Path(directory) / "old.db")
            database.initialize()
            with closing(sqlite3.connect(database.path)) as connection, connection:
                for table in ("device_profiles", "device_groups", "operations"):
                    connection.execute(f"DROP TABLE {table}")
                connection.execute("DROP INDEX idx_transfers_peer_id")
                for column in ("peer_id", "network_bytes", "earlier_bytes"):
                    connection.execute(f"ALTER TABLE transfers DROP COLUMN {column}")
                connection.execute("ALTER TABLE settings DROP COLUMN minimize_to_tray")
                connection.execute("INSERT INTO queue VALUES (0, '{\"id\": \"1\"}')")
            database.initialize()
            self.assertFalse(database.get_settings()["minimize_to_tray"])
            self.assertEqual(database.load_profiles(), {})
            self.assertEqual(database.load_queue(), [{"id": "1"}])


if __name__ == "__main__":
    unittest.main()
