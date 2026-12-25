import asyncio
import hashlib
import os
import socket
import ssl
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from backend.config import ENGINE_PATH
from backend.database import Database
from backend.engine_manager import EngineManager
from backend.receiver import RETRY_DELAYS
from backend.security import DeviceSecurity
from backend.tests.test_cancellation import read_exact, send_header
from backend.tests.test_desktop import (
    allow_incoming,
    desktop,
    receiver_job,
    request,
    wait_for,
)
from backend.tests.test_lan_pairing import eventually
from backend.tests.test_pairing import identity_at, pair_request

ADDRESS = ("127.0.0.1", 7878)


def port_is_free():
    with socket.socket() as probe:
        if os.name != "nt":
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            # Windows permits a loopback bind next to the engine's wildcard one.
            probe.bind(("0.0.0.0", ADDRESS[1]))
        except OSError:
            return False
        return True


def client_context(profile, identity):
    """Connect to the receiver of a profile with another device's identity."""
    context = ssl.create_default_context(cafile=str(profile / "security" / "ca.pem"))
    context.load_cert_chain(identity.cert_path, identity.key_path)
    return context


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class AutomaticReceiverTests(unittest.TestCase):
    def setUp(self):
        if not port_is_free():
            self.skipTest("The receiver port is already in use")
        directory = TemporaryDirectory(prefix="onyx-receiver-test-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.profile = self.root / "profile"

    def connect_api(self, events, token):
        port = events.get(timeout=15)["port"]

        def api(path, body=None, *, method=None):
            return request(port, token, path, body, method=method)

        return api

    def test_new_profile_receives_by_default_and_setting_persists(self):
        with desktop(self.profile, receive=None) as (process, token, events):
            api = self.connect_api(events, token)
            self.assertTrue(api("settings")[1]["settings"]["incoming_transfers"])
            wait_for(lambda: receiver_job(api))
            self.assertFalse(port_is_free())
            self.assertEqual(api("desktop/shutdown", {"force": False})[0], 200)
            self.assertEqual(process.wait(timeout=10), 0)
        self.assertTrue(port_is_free())

        # The next start resumes receiving. Closing the owner pipe stops it too.
        with desktop(self.profile, receive=None) as (process, token, events):
            api = self.connect_api(events, token)
            wait_for(lambda: receiver_job(api))
            allow_incoming(api, False)
            self.assertTrue(port_is_free())
            self.assertEqual(api("server/restart", method="POST")[0], 409)

        with desktop(self.profile, receive=None) as (process, token, events):
            api = self.connect_api(events, token)
            self.assertEqual(api("state")[1]["receiver"]["status"], "disabled")
            self.assertEqual(api("state")[1]["jobs"], [])
            allow_incoming(api)
            process.stdin.close()
            self.assertEqual(process.wait(timeout=10), 0)
        self.assertTrue(port_is_free())

    def test_only_a_trusted_peer_reaches_approval_and_nothing_is_auto_accepted(self):
        destination = self.root / "received"
        other, identity = identity_at(self.root / "other")
        body = b"approved by a person" * 5000
        with desktop(self.profile) as (process, token, events):
            api = self.connect_api(events, token)
            settings = api("settings")[1]["settings"] | {
                "receive_directory": str(destination)
            }
            self.assertEqual(api("settings", settings, method="PUT")[0], 200)
            job = allow_incoming(api)
            context = client_context(self.profile, other)

            def connect():
                raw = socket.create_connection(ADDRESS, timeout=5)
                peer = context.wrap_socket(raw, server_hostname="onyx.invalid")
                self.addCleanup(peer.close)
                peer.sendall(b"ONB4\0\x01")
                return peer

            def offer(name):
                peer = connect()
                self.assertEqual(read_exact(peer, 1), b"\x01")
                send_header(peer, name, len(body))
                pending = wait_for(lambda: api("requests")[1])[0]
                self.assertEqual(pending["filename"], name)
                self.assertEqual(pending["peer_id"], identity["fingerprint"])
                return peer, pending

            def decide(pending, accept):
                self.assertEqual(
                    api(f"requests/{pending['id']}/decision", {"accept": accept})[0],
                    200,
                )

            with self.assertRaises((OSError, EOFError)):
                read_exact(connect(), 1)
            anonymous = ssl.create_default_context(
                cafile=str(self.profile / "security" / "ca.pem")
            )
            with self.assertRaises(OSError):
                raw = socket.create_connection(ADDRESS, timeout=5)
                with anonymous.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB4\0\x01")
                    if not peer.recv(1):
                        raise ConnectionError
            state = api("state")[1]
            self.assertEqual(state["sessions"], [])
            self.assertEqual(state["pending_requests"], [])
            self.assertEqual(state["request_results"], [])

            self.assertEqual(api("peers", pair_request(identity))[0], 200)
            peer, pending = offer("declined.bin")
            decide(pending, False)
            self.assertEqual(read_exact(peer, 1), b"\x00")
            wait_for(lambda: not api("state")[1]["sessions"])
            self.assertFalse((destination / "declined.bin").exists())

            peer, pending = offer("accepted.bin")
            # A settled trust relationship still waits for an explicit answer.
            peer.settimeout(1.5)
            with self.assertRaises(TimeoutError):
                peer.recv(1)
            peer.settimeout(5)
            self.assertEqual(api("requests")[1][0]["status"], "pending")

            # Unrelated settings leave the active session and its receiver alone.
            unrelated = settings | {
                "max_outgoing_sessions": 7,
                "automatic_discovery": False,
                "incoming_pairing": False,
                "incoming_transfers": True,
            }
            self.assertEqual(api("settings", unrelated, method="PUT")[0], 200)
            self.assertEqual(receiver_job(api)["id"], job["id"])
            decide(pending, True)
            self.assertEqual(read_exact(peer, 1), b"\x01")
            peer.sendall(body[:1000])

            # Turning incoming transfers off refuses new connections at once and
            # lets the accepted transfer finish.
            self.assertEqual(
                api("settings", unrelated | {"incoming_transfers": False}, method="PUT")[0],
                200,
            )
            wait_for(lambda: receiver_job(api, "stopping"))
            wait_for(port_is_free)
            with self.assertRaises(OSError):
                socket.create_connection(ADDRESS, timeout=3).close()
            self.assertEqual(
                api(f"peers/{identity['fingerprint']}", method="DELETE")[0], 409
            )
            self.assertEqual(api("desktop/shutdown", {"force": False})[0], 409)
            peer.sendall(body[1000:] + hashlib.sha256(body).digest())
            self.assertEqual(read_exact(peer, 1), b"\x02")
            wait_for(lambda: receiver_job(api, "disabled"))
            self.assertEqual((destination / "accepted.bin").read_bytes(), body)
            self.assertEqual(api("history?status=completed")[1]["total"], 1)

            self.assertEqual(
                api(f"peers/{identity['fingerprint']}", method="DELETE")[0], 200
            )
            self.assertEqual(api("state")[1]["receiver"]["status"], "disabled")
            allow_incoming(api)
            with self.assertRaises((OSError, EOFError)):
                read_exact(connect(), 1)
            self.assertEqual(api("requests")[1], [])
            wait_for(lambda: api("desktop/shutdown", {"force": False})[0] == 200)
            self.assertEqual(process.wait(timeout=10), 0)
        self.assertTrue(port_is_free())


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class ReceiverRecoveryTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        if not port_is_free():
            self.skipTest("The receiver port is already in use")
        directory = TemporaryDirectory(prefix="onyx-recovery-test-")
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        database = Database(root / "profile.db")
        database.initialize()
        settings = database.get_settings() | {"receive_directory": str(root)}
        security = DeviceSecurity(root / "security")
        security.initialize()
        self.manager = EngineManager(database, settings, security)
        self.addAsyncCleanup(self.manager.close)
        delays = patch("backend.receiver.RETRY_DELAYS", (0.05,) * len(RETRY_DELAYS))
        delays.start()
        self.addCleanup(delays.stop)

    def status(self):
        return self.manager.receiver.snapshot()["status"]

    async def reach(self, status):
        await eventually(lambda: self.status() == status)

    def attempts(self):
        return [job for job in self.manager.jobs.values() if job["kind"] == "server"]

    async def test_occupied_port_stops_after_bounded_retries_until_restarted(self):
        with socket.socket() as occupied:
            occupied.bind(("0.0.0.0", ADDRESS[1]))
            occupied.listen()
            self.manager.receiver.start()
            await self.reach("failed")
            self.assertEqual(len(self.attempts()), len(RETRY_DELAYS) + 1)
            self.assertIn("TCP 7878", self.manager.receiver.snapshot()["error"])
            self.assertFalse(self.manager.discovery_configuration()[1])
            await asyncio.sleep(0.5)
            self.assertEqual(len(self.attempts()), len(RETRY_DELAYS) + 1)

        await self.manager.restart_server()
        await self.reach("listening")
        self.assertIsNone(self.manager.receiver.snapshot()["error"])
        self.assertTrue(self.manager.discovery_configuration()[1])

    async def test_crash_restarts_the_receiver_and_repeated_crashes_are_bounded(self):
        self.manager.receiver.start()
        seen = set()
        for _ in range(len(RETRY_DELAYS) + 1):
            await self.reach("listening")
            job = self.manager.server_job()
            self.assertNotIn(job["id"], seen)
            seen.add(job["id"])
            self.manager.processes[job["id"]].kill()
            await eventually(lambda job=job: job["finished_at"] is not None)
        await self.reach("failed")
        self.assertEqual(len(self.attempts()), len(seen))

        # Turning the setting off and on is an explicit new start as well.
        await self.manager.update_settings({"incoming_transfers": False})
        self.assertEqual(self.status(), "disabled")
        await self.manager.update_settings({"incoming_transfers": True})
        await self.reach("listening")

        # A receiver that ran for a while starts over with all its retries.
        with patch("backend.receiver.STABLE_SECONDS", 0):
            for _ in range(len(RETRY_DELAYS) + 2):
                job = self.manager.server_job()
                self.manager.processes[job["id"]].kill()
                await eventually(lambda job=job: job["finished_at"] is not None)
                await self.reach("listening")

    async def test_missing_engine_and_silent_startup_are_reported(self):
        with (
            patch("backend.engine_bridge.ENGINE_PATH", Path("missing-engine")),
            self.assertLogs("backend.receiver", "WARNING") as logs,
        ):
            self.manager.receiver.start()
            await self.reach("failed")
        self.assertEqual(len(logs.records), len(RETRY_DELAYS) + 1)
        self.assertIn("not found", self.manager.receiver.snapshot()["error"])

        async def silent(process):
            await process.wait()
            for event in ():
                yield event

        with (
            patch.object(self.manager.bridge, "read_events", silent),
            patch("backend.receiver.START_SECONDS", 0.2),
        ):
            await self.manager.restart_server()
            await self.reach("failed")
        self.assertIn("in time", self.manager.receiver.snapshot()["error"])
        self.assertTrue(port_is_free())

    async def test_quick_toggles_and_shutdown_leave_no_receiver_behind(self):
        self.manager.receiver.start()
        for allowed in (False, True, False, True):
            await self.manager.update_settings({"incoming_transfers": allowed})
        await self.reach("listening")
        self.assertEqual(
            sum(job["finished_at"] is None for job in self.attempts()), 1
        )
        await self.manager.update_settings({"incoming_transfers": False})
        await self.manager.update_settings({"incoming_transfers": True})
        await self.manager.close()
        self.assertEqual(self.manager.processes, {})
        self.assertTrue(self.manager.receiver.task.done())
        self.assertTrue(port_is_free())
