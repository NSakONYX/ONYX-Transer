import asyncio
import json
import unittest
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from backend.config import ENGINE_PATH
from backend.database import Database
from backend.engine_manager import EngineManager
from backend.pairing import (
    GLOBAL_REQUESTS,
    RATE_WINDOW,
    SOURCE_REQUESTS,
    Pairing,
    RequestLimit,
)
from backend.pairing_protocol import (
    MAX_FRAME,
    Channel,
    PairingFailure,
    hello,
    sign_proof,
    transcript,
    validate_hello,
)
from backend.security import DeviceSecurity
from backend.tests.test_desktop import desktop, request, wait_for

ADDRESS = "127.0.0.1:7878"


class RequestLimitTests(unittest.TestCase):
    def test_limit_has_per_source_and_global_windows(self):
        limit = RequestLimit()
        for _ in range(SOURCE_REQUESTS):
            self.assertTrue(limit.allow("192.168.1.1", 1))
        self.assertFalse(limit.allow("192.168.1.1", 2))
        for number in range(GLOBAL_REQUESTS - SOURCE_REQUESTS):
            self.assertTrue(limit.allow(f"192.168.1.{number + 2}", 2))
        self.assertFalse(limit.allow("192.168.1.100", 3))
        self.assertTrue(limit.allow("192.168.1.1", 1 + RATE_WINDOW))


async def eventually(predicate):
    async with asyncio.timeout(12):
        while True:
            result = predicate()
            if result:
                return result
            await asyncio.sleep(0.02)


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class ProtocolTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = TemporaryDirectory(prefix="onyx-pairing-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.sender = self.profile("Initiator")
        self.receiver = self.profile("Receiver")
        self.receiver.pairing = Pairing(self.receiver, "127.0.0.1", 0)
        await self.receiver.pairing.configure()
        self.port = self.receiver.pairing.server.sockets[0].getsockname()[1]
        self.sender.pairing.port = self.port
        self.sender_id = self.sender.security.identity()["fingerprint"]
        self.receiver_id = self.receiver.security.identity()["fingerprint"]
        self.discover(self.receiver_id)

    def profile(self, name):
        root = self.root / name
        database = Database(root / "profile.db")
        database.initialize()
        settings = database.get_settings() | {
            "device_name": name,
            "receive_directory": str(root / "received"),
        }
        Path(settings["receive_directory"]).mkdir()
        database.update_settings(settings)
        security = DeviceSecurity(root / "security")
        security.initialize()
        manager = EngineManager(database, settings, security)
        self.addAsyncCleanup(manager.close)
        return manager

    def discover(self, fingerprint):
        self.sender.discovery.observe(
            {
                "name": "UntrustedAdvertisementName",
                "peer_id": fingerprint,
                "address": ADDRESS,
                "receiver_available": False,
                "pairing_available": True,
            }
        )

    async def listening(self):
        def ready_job():
            job = self.receiver.server_job()
            return job["id"] if job is not None and job["ready"] else None

        return await eventually(ready_job)

    async def phase(self, manager, phase):
        return await eventually(
            lambda: next(
                (
                    item
                    for item in manager.pairing.active.values()
                    if item.visible and item.phase == phase
                ),
                None,
            )
        )

    async def result(self, manager, phase):
        return await eventually(
            lambda: any(item["phase"] == phase for item in manager.pairing.results)
        )

    async def request_pairing(self):
        self.sender.pairing.start(self.receiver_id, ADDRESS)
        return await self.phase(self.receiver, "request")

    async def open_code(self):
        receiver = await self.request_pairing()
        self.receiver.pairing.act(receiver.id, "accept", None)
        sender = await self.phase(self.sender, "code")
        code = self.receiver.pairing.get_code(receiver.id)
        self.assertRegex(code, r"^[0-9]{8}$")
        self.assertNotIn(f'"{code}"', json.dumps(self.receiver.snapshot()))
        return sender, receiver, code

    async def verify_and_confirm(self, sender, receiver, code):
        self.sender.pairing.act(sender.id, "submit", code)
        await self.phase(self.sender, "confirm")
        self.assertEqual(self.receiver.security.list_peers(), [])
        self.sender.pairing.act(sender.id, "confirm", None)
        await self.phase(self.receiver, "confirm")
        self.assertEqual(self.sender.security.list_peers(), [])
        self.receiver.pairing.act(receiver.id, "confirm", None)

    async def transfer(self, sender, receiver_id, name):
        source = self.root / name
        source.write_bytes(bytes(range(251)) * 8192)
        job, = await sender.send_files(ADDRESS, [str(source)], [], receiver_id)
        return source, job

    async def approve_transfer(self, filename, fingerprint):
        pending = await eventually(
            lambda: next(
                (
                    item
                    for item in self.receiver.pending_requests.values()
                    if item["filename"] == filename
                ),
                None,
            )
        )
        self.assertEqual(pending["peer_id"], fingerprint)
        await self.receiver.approve_request(pending["id"], True)

    async def test_live_receiver_and_mutual_trust_survive_pairing_and_restart(self):
        # A previously trusted sender holds a live, authenticated connection
        # while the new profile pairs on the separate LAN endpoint.
        prior = self.profile("Known")
        prior_identity = prior.security.identity()
        receiver_identity = self.receiver.security.identity()
        for local, other, name in (
            (self.receiver, prior_identity, "Known"),
            (prior, receiver_identity, "Receiver"),
        ):
            local.security.add_peer(
                name, other["fingerprint"], other["certificate_pem"], other["ca_pem"]
            )
        self.receiver.receiver.start()
        receiver_job = await self.listening()
        existing, existing_job = await self.transfer(
            prior, self.receiver_id, "existing.bin"
        )
        incoming = await eventually(
            lambda: next(iter(self.receiver.pending_requests), None)
        )

        with patch("backend.pairing.secrets.randbelow", return_value=1234):
            sender, receiver, code = await self.open_code()
        self.assertEqual(code, "00001234")
        self.assertEqual(sender.name, "Receiver")
        self.assertEqual(receiver.name, "Initiator")
        self.sender.pairing.act(sender.id, "submit", "99999999")
        await eventually(lambda: sender.phase == "code" and sender.incorrect)
        self.assertEqual(sender.remaining, 2)
        await eventually(lambda: receiver.remaining == 2)
        self.sender.pairing.act(sender.id, "submit", code)
        await self.phase(self.sender, "confirm")
        self.assertEqual(len(self.receiver.security.list_peers()), 1)
        self.sender.pairing.act(sender.id, "confirm", None)
        await self.phase(self.receiver, "confirm")
        self.assertEqual(self.sender.security.list_peers(), [])
        self.receiver.pairing.act(receiver.id, "confirm", None)
        await self.result(self.sender, "success")
        await self.result(self.receiver, "success")
        with self.assertRaises(ValueError):
            self.receiver.pairing.get_code(receiver.id)
        self.assertIn(incoming, self.receiver.pending_requests)
        self.assertTrue(self.receiver.jobs[receiver_job]["ready"])

        source, job = await self.transfer(self.sender, self.receiver_id, "new.bin")
        await self.approve_transfer(source.name, self.sender_id)
        await self.approve_transfer(existing.name, prior_identity["fingerprint"])
        for file in (source, existing):
            received = Path(self.receiver.settings["receive_directory"]) / file.name
            await eventually(received.exists)
            self.assertEqual(received.read_bytes(), file.read_bytes())
        await eventually(
            lambda: all(
                manager.jobs[key]["status"] == "completed"
                for manager, key in ((self.sender, job), (prior, existing_job))
            )
        )

        for manager, fingerprint in (
            (self.sender, self.receiver_id),
            (self.receiver, self.sender_id),
        ):
            reopened = DeviceSecurity(manager.security.directory)
            reopened.initialize()
            peer = reopened.get_peer(fingerprint)
            self.assertEqual(peer["fingerprint"], fingerprint)
            self.assertNotIn("pairing_unconfirmed", peer)
            self.assertEqual(list(reopened.peers_directory.glob("*.pairing")), [])
        await eventually(lambda: not self.receiver.sessions)
        await self.receiver.change_peer(
            self.receiver.security.remove_peer,
            self.sender_id,
            fingerprint=self.sender_id,
            revoke=True,
        )
        self.assertNotEqual(await self.listening(), receiver_job)
        _, revoked_job = await self.transfer(
            self.sender, self.receiver_id, "revoked.bin"
        )
        await eventually(lambda: self.sender.jobs[revoked_job]["status"] == "failed")
        self.assertEqual(self.receiver.pending_requests, {})

    async def test_incorrect_code_is_limited_to_three_attempts(self):
        sender, receiver, code = await self.open_code()
        wrong = "1" + code[1:] if code[0] == "0" else "0" + code[1:]
        for remaining in (2, 1, 0):
            self.sender.pairing.act(sender.id, "submit", wrong)
            await eventually(lambda remaining=remaining: sender.remaining == remaining)
        await self.result(self.sender, "incorrect_code")
        await self.result(self.receiver, "incorrect_code")
        with self.assertRaises(ValueError):
            self.receiver.pairing.get_code(receiver.id)
        self.assert_unpaired()

    async def test_expired_code_is_removed(self):
        with patch("backend.pairing.SESSION_SECONDS", 1.0):
            _, receiver, _ = await self.open_code()
        await self.result(self.receiver, "expired")
        await self.result(self.sender, "expired")
        with self.assertRaises(ValueError):
            self.receiver.pairing.get_code(receiver.id)
        self.assert_unpaired()

    async def test_declined_cancelled_and_disconnected_requests(self):
        receiver = await self.request_pairing()
        self.receiver.pairing.act(receiver.id, "decline", None)
        await self.result(self.sender, "rejected")

        await self.request_pairing()
        sender = await self.phase(self.sender, "waiting")
        self.sender.pairing.act(sender.id, "cancel", None)
        await self.result(self.receiver, "cancelled")
        await self.result(self.sender, "cancelled")

        sender, receiver, _ = await self.open_code()
        sender.channel.writer.transport.abort()
        await self.result(self.receiver, "connection_failed")
        with self.assertRaises(ValueError):
            self.receiver.pairing.get_code(receiver.id)
        self.assert_unpaired()

    async def test_live_setting_disables_incoming_and_persists(self):
        await self.request_pairing()
        await self.receiver.update_settings({"incoming_pairing": False})
        await self.result(self.sender, "cancelled")
        self.assertFalse(self.receiver.pairing.available)
        self.assertFalse(self.receiver.database.get_settings()["incoming_pairing"])
        self.assert_unpaired()

    async def test_invitation_names_the_device_and_holds_no_secret(self):
        def code(addresses):
            return f"ONYX-PAIR|1|{self.receiver_id}|Receiver|{','.join(addresses)}"

        [event] = await self.receiver.bridge.run(
            ["invitation"],
            {"ONYX_DEVICE_NAME": "Receiver", "ONYX_IDENTITY_ID": self.receiver_id}, 5, "",
        )
        # The computer that runs this test does not have to be in a network.
        found = event["addresses"]
        self.assertEqual(event["code"], code(found) if found else None)

        address = "192.168.1.20"
        events = [{"event": "invitation", "addresses": [address], "code": code([address])}]
        with patch.object(self.receiver.bridge, "run", return_value=events):
            self.assertEqual(
                await self.receiver.pairing.invitation(),
                {"code": code([address]), "name": "Receiver", "addresses": [address]},
            )
        # Showing the code does not start or accept anything.
        self.assertEqual(self.receiver.pairing.snapshot()["sessions"], [])
        self.assert_unpaired()

        events[0] |= {"code": None, "addresses": []}
        with (
            patch.object(self.receiver.bridge, "run", return_value=events),
            self.assertRaisesRegex(RuntimeError, "local network"),
        ):
            await self.receiver.pairing.invitation()
        await self.receiver.update_settings({"incoming_pairing": False})
        with self.assertRaisesRegex(RuntimeError, "turned off"):
            await self.receiver.pairing.invitation()

    async def test_discovery_fingerprint_cannot_substitute_an_identity(self):
        wrong_fingerprint = "a" * 64
        self.discover(wrong_fingerprint)
        self.sender.pairing.start(wrong_fingerprint, ADDRESS)
        await self.result(self.sender, "verification_failed")
        self.assertEqual(self.receiver.pairing.snapshot()["sessions"], [])
        self.assert_unpaired()

    async def test_a_valid_certificate_proof_is_rejected_in_a_fresh_session(self):
        local = self.sender.pairing.local_identity()
        offer = hello(local, "a" * 32, self.receiver_id)
        previous = None
        for _ in range(2):
            reader, writer = await asyncio.open_connection(
                "127.0.0.1", self.port, limit=MAX_FRAME
            )
            channel = Channel(reader, writer, "initiator")
            try:
                await channel.send("hello", **offer)
                reply = validate_hello(
                    self.sender.security,
                    await channel.receive("hello"),
                    self.sender_id,
                    self.receiver_id,
                )
                binding = transcript(offer, reply)
                if previous is None:
                    previous = sign_proof(self.sender.security, "initiator", binding)
                    await channel.send("proof", signature=previous)
                    await channel.receive("proof")
                    await self.phase(self.receiver, "request")
                else:
                    await channel.send("proof", signature=previous)
                    with self.assertRaisesRegex(PairingFailure, "verification_failed"):
                        await channel.receive("proof")
            finally:
                writer.close()
                await writer.wait_closed()
            await eventually(lambda: not self.receiver.pairing.active)
        self.assert_unpaired()

    async def test_parallel_sockets_hit_per_source_and_concurrency_limits(self):
        writers = []
        try:
            for _ in range(SOURCE_REQUESTS):
                _, writer = await asyncio.open_connection("127.0.0.1", self.port)
                writers.append(writer)
            await eventually(
                lambda: len(self.receiver.pairing.active) == SOURCE_REQUESTS
            )
            reader, writer = await asyncio.open_connection("127.0.0.1", self.port)
            writers.append(writer)
            self.assertEqual(json.loads(await reader.readline())["type"], "busy")
            self.assertEqual(len(self.receiver.pairing.active), SOURCE_REQUESTS)
            # A separate concurrency limit also applies to sources still
            # within the admission window.
            with (
                patch("backend.pairing.MAX_INCOMING", SOURCE_REQUESTS),
                patch("backend.pairing.SOURCE_REQUESTS", SOURCE_REQUESTS + 2),
            ):
                reader, writer = await asyncio.open_connection("127.0.0.1", self.port)
                writers.append(writer)
                self.assertEqual(json.loads(await reader.readline())["type"], "busy")
        finally:
            for writer in writers:
                writer.close()
                await writer.wait_closed()

    async def test_storage_error_after_remote_commit_rolls_back(self):
        sender, receiver, code = await self.open_code()
        with patch.object(self.sender.security, "activate_peer", side_effect=OSError):
            await self.verify_and_confirm(sender, receiver, code)
            await self.result(self.sender, "storage_failed")
            await self.result(self.receiver, "storage_failed")
        self.assert_unpaired()

    async def test_lost_final_receipt_has_no_success_claim(self):
        sender, receiver, code = await self.open_code()
        send = receiver.channel.send

        async def disconnect(kind, **fields):
            if kind == "finished":
                receiver.channel.writer.transport.abort()
                raise ConnectionError
            await send(kind, **fields)

        with patch.object(receiver.channel, "send", side_effect=disconnect):
            await self.verify_and_confirm(sender, receiver, code)
            await self.result(self.sender, "unconfirmed")
            await self.result(self.receiver, "unconfirmed")
        for manager, fingerprint in (
            (self.sender, self.receiver_id),
            (self.receiver, self.sender_id),
        ):
            reopened = DeviceSecurity(manager.security.directory)
            reopened.initialize()
            self.assertTrue(reopened.get_peer(fingerprint)["pairing_unconfirmed"])

    def assert_unpaired(self):
        for manager in (self.sender, self.receiver):
            self.assertEqual(manager.security.list_peers(), [])
            self.assertEqual(
                list(manager.security.peers_directory.glob("*.pairing")), []
            )


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class DesktopPairingTests(unittest.TestCase):
    def test_discovery_pairing_and_code_actions_over_authenticated_local_api(self):
        with (
            TemporaryDirectory(prefix="onyx-pairing-api-") as directory,
            ExitStack() as stack,
        ):
            _, receiver_token, receiver_events = stack.enter_context(
                desktop(Path(directory) / "receiver")
            )
            receiver_port = receiver_events.get(timeout=15)["port"]
            _, sender_token, sender_events = stack.enter_context(
                desktop(Path(directory) / "sender")
            )
            sender_port = sender_events.get(timeout=15)["port"]

            def receiver(path, body=None, *, method=None):
                return request(receiver_port, receiver_token, path, body, method=method)

            def sender(path, body=None, *, method=None):
                return request(sender_port, sender_token, path, body, method=method)

            receiver_id = receiver("identity")[1]["fingerprint"]
            sender_id = sender("identity")[1]["fingerprint"]
            report = wait_for(
                lambda: next(
                    (
                        device
                        for device in sender("devices")[1]
                        if device["peer_id"] == receiver_id
                        and device["pairing_available"]
                    ),
                    None,
                )
            )
            self.assertFalse(report["receiver_available"])
            self.assertEqual(
                sender(
                    "pairing",
                    {"fingerprint": receiver_id, "address": report["address"]},
                )[0],
                202,
            )

            def session(api, phase):
                return wait_for(
                    lambda: next(
                        (
                            item
                            for item in api("state")[1]["pairing"]["sessions"]
                            if item["phase"] == phase
                        ),
                        None,
                    )
                )

            incoming = session(receiver, "request")
            incoming_path = f"pairing/{incoming['id']}"
            self.assertEqual(
                receiver(f"{incoming_path}/action", {"action": "accept"})[0], 202
            )
            outgoing = session(sender, "code")
            outgoing_path = f"pairing/{outgoing['id']}"
            self.assertEqual(
                request(receiver_port, "invalid", f"{incoming_path}/code")[0], 401
            )
            status, code_reply = receiver(f"{incoming_path}/code")
            self.assertEqual(status, 200)
            self.assertNotIn(
                code_reply["code"], json.dumps(receiver("state")[1]["pairing"])
            )
            marker = "invalid-code-do-not-echo"
            status, error = sender(
                f"{outgoing_path}/action", {"action": "submit", "code": marker}
            )
            self.assertEqual(status, 400)
            self.assertNotIn(marker, json.dumps(error))
            self.assertEqual(
                sender(f"{outgoing_path}/action", {"action": "submit", **code_reply})[
                    0
                ],
                202,
            )
            session(sender, "confirm")
            self.assertEqual(
                sender(f"{outgoing_path}/action", {"action": "confirm"})[0], 202
            )
            session(receiver, "confirm")
            self.assertEqual(
                receiver(f"{incoming_path}/action", {"action": "confirm"})[0], 202
            )
            for api, fingerprint in ((sender, receiver_id), (receiver, sender_id)):
                wait_for(
                    lambda api=api: any(
                        item["phase"] == "success"
                        for item in api("state")[1]["pairing"]["results"]
                    )
                )
                self.assertEqual(
                    [peer["fingerprint"] for peer in api("peers")[1]], [fingerprint]
                )
