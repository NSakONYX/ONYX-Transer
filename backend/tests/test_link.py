"""ONYX Link and file requests between two real profiles."""

import asyncio
import json
import unittest
from datetime import UTC, datetime, timedelta
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from backend.config import ENGINE_PATH
from backend.file_requests import MAX_KEPT, MAX_OPEN
from backend.link_report import write_report
from backend.tests import test_lan_pairing
from backend.tests.test_desktop import port_is_free
from backend.tests.test_lan_pairing import eventually

ADDRESS = "127.0.0.1:7878"


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class LinkTests(unittest.IsolatedAsyncioTestCase):
    profile = test_lan_pairing.ProtocolTests.profile
    listening = test_lan_pairing.ProtocolTests.listening

    async def asyncSetUp(self):
        if not port_is_free():
            self.skipTest("The receiver port is already in use")
        directory = TemporaryDirectory(prefix="onyx-link-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.sender = self.profile("Desk")
        self.receiver = self.profile("Laptop")
        self.sender_id = self.sender.security.identity()["fingerprint"]
        self.receiver_id = self.receiver.security.identity()["fingerprint"]
        await self.trust(self.sender, self.receiver, "Laptop")
        await self.trust(self.receiver, self.sender, "Desk")
        self.sender.profiles.seen(self.receiver_id, ADDRESS)
        self.receiver.receiver.start()
        await self.listening()

    async def trust(self, manager, other, name):
        identity = other.security.identity()
        manager.security.add_peer(
            name, identity["fingerprint"], identity["certificate_pem"], identity["ca_pem"]
        )
        manager.settings["automatic_discovery"] = False
        await manager.profiles.load()

    async def revoke(self, manager, fingerprint):
        await manager.change_peer(
            manager.security.remove_peer, fingerprint, fingerprint=fingerprint, revoke=True
        )

    async def check(self, test=False, answer=None):
        """Run a check to its end and return the result."""
        link = self.sender.link
        await link.start(self.receiver_id, test)
        if answer is not None:
            request = await eventually(
                lambda: next(iter(self.receiver.link.snapshot()["requests"]), None)
            )
            self.assertEqual(request["peer_id"], self.sender_id)
            await self.receiver.link.decide(request["id"], answer)
        await eventually(lambda: link.current is None)
        return link.snapshot()["results"][0]

    async def test_a_check_tells_what_the_devices_agreed_on(self):
        result = await self.check()
        report = result["report"]
        self.assertIsNone(report["problem"])
        self.assertEqual(report["negotiated"], "onyx-link/1")
        self.assertIn("onyx-files/2", report["remote"]["protocols"])
        self.assertGreater(report["latency"]["median_ms"], 0)
        self.assertEqual(result["last_contact"], result["checked_at"])
        self.assertIsNone(result["speed"])
        # The result is still there after a restart, and ends with the trust.
        await eventually(lambda: self.sender.database.load_link_results())
        await self.revoke(self.sender, self.receiver_id)
        self.assertEqual(self.sender.database.load_link_results(), {})
        self.assertEqual(self.sender.link.snapshot()["results"], [])

    async def test_a_speed_test_needs_consent_and_leaves_no_files(self):
        declined = await self.check(test=True, answer=False)
        self.assertEqual(declined["report"]["problem"]["code"], "declined")
        self.assertIsNone(declined["speed"])
        # Someone who has said no is not asked again right away.
        repeated = await self.check(test=True)
        self.assertEqual(repeated["report"]["problem"]["code"], "too_soon")
        self.assertEqual(self.receiver.link.snapshot()["requests"], [])
        self.assertEqual(self.receiver.database.get_history()["total"], 0)

    async def test_an_allowed_speed_test_measures_both_directions(self):
        await self.receiver.change_profile(self.sender_id, {"link_tests": "always"})
        await self.sender.link.start(self.receiver_id, True)
        await eventually(lambda: self.receiver.link.snapshot()["serving"])
        with self.assertRaises(RuntimeError):
            await self.sender.link.start(self.receiver_id, True)
        async with asyncio.timeout(40):
            while self.sender.link.current is not None:
                await asyncio.sleep(0.1)
        result, = self.sender.link.snapshot()["results"]
        self.assertIsNone(result["report"]["problem"])
        for direction in ("upload", "download"):
            measured = result["speed"][direction]
            self.assertGreater(measured["bytes"], 0)
            self.assertLessEqual(measured["bytes"], 512 * 1024 * 1024)
            self.assertAlmostEqual(
                measured["average_bps"], measured["bytes"] * 1000 / measured["ms"],
                delta=measured["average_bps"] * 0.02,
            )
            self.assertGreaterEqual(measured["peak_bps"], measured["average_bps"] * 0.98)
            # A fast connection moves all data before this can be judged.
            self.assertLessEqual(measured["stability"] or 0, 100)
        await eventually(lambda: not self.receiver.link.snapshot()["serving"])
        # Test data is no transfer and reaches no disk.
        self.assertEqual(self.receiver.database.get_history()["total"], 0)
        self.assertEqual(list((self.root / "Laptop/received").iterdir()), [])

        target = self.root / "report.json"
        await write_report(self.sender, self.receiver_id, target, "json", True)
        text = target.read_text(encoding="utf-8")
        for private in (self.receiver_id, "127.0.0.1", "Laptop", "Desk", str(self.root)):
            self.assertNotIn(private, text)
        self.assertEqual(
            json.loads(text)["speed_test"]["upload"]["bytes"], result["speed"]["upload"]["bytes"]
        )
        await write_report(self.sender, self.receiver_id, target, "txt", False)
        text = target.read_text(encoding="utf-8")
        self.assertIn(self.receiver_id, text)
        self.assertNotIn("PRIVATE KEY", text)

    async def test_never_busy_and_cancelled_tests(self):
        await self.receiver.change_profile(self.sender_id, {"link_tests": "never"})
        self.assertEqual(
            (await self.check(test=True))["report"]["problem"]["code"], "declined"
        )
        await self.sender.link.start(self.receiver_id, False)
        await self.sender.link.cancel(self.receiver_id)
        await eventually(lambda: self.sender.link.current is None)
        with patch.object(self.sender.link, "transferring", return_value=True):
            with self.assertRaises(RuntimeError):
                await self.sender.link.start(self.receiver_id, True)
            with self.assertRaises(RuntimeError):
                await self.sender.link.start_local()
        # The test of the storage would distort the measured speed.
        with (
            patch.object(self.sender.link, "local_task", object()),
            self.assertRaisesRegex(RuntimeError, "still running"),
        ):
            await self.sender.link.start(self.receiver_id, True)

    async def test_a_running_test_can_be_cancelled(self):
        await self.receiver.change_profile(self.sender_id, {"link_tests": "always"})
        await self.sender.link.start(self.receiver_id, True)
        await eventually(lambda: self.receiver.link.snapshot()["serving"])
        await self.sender.link.cancel(self.receiver_id)
        result, = self.sender.link.snapshot()["results"]
        self.assertEqual(result["report"]["problem"]["code"], "cancelled")
        self.assertIsNone(result["speed"])
        await eventually(lambda: not self.receiver.link.snapshot()["serving"])

    async def test_strangers_learn_nothing(self):
        self.receiver.security.remove_peer(self.sender_id)
        result = await self.check()
        self.assertIsNone(result["report"]["remote"])
        self.assertIsNotNone(result["report"]["problem"])
        await self.sender.file_requests.create(self.receiver_id, "Hello")
        request = await self.settled(self.sender)
        self.assertEqual(request["status"], "failed")
        self.assertEqual(self.receiver.file_requests.snapshot(), [])

    async def test_an_older_device_keeps_working_without_the_new_functions(self):
        other = self.profile("Other")
        identity = other.security.identity()
        self.sender.security.add_peer(
            "Other", identity["fingerprint"], identity["certificate_pem"], identity["ca_pem"]
        )
        await self.sender.profiles.load()
        self.sender.profiles.seen(identity["fingerprint"], ADDRESS)
        await self.sender.link.start(identity["fingerprint"], False)
        await eventually(lambda: self.sender.link.current is None)
        result, = self.sender.link.snapshot()["results"]
        # Another device now answers at the address of this one.
        self.assertEqual(result["report"]["problem"]["code"], "identity")

    async def test_the_local_test_uses_only_temporary_data(self):
        link = self.sender.link
        keep = self.root / "Desk/received/keep.txt"
        keep.write_bytes(b"keep")
        await link.start_local()
        with self.assertRaises(RuntimeError):
            await link.start_local()
        async with asyncio.timeout(30):
            while link.local["active"]:
                await asyncio.sleep(0.1)
        self.assertIsNone(link.local["error"])
        report = link.local["report"]
        for value in ("write_bps", "hash_bps", "free_bytes"):
            self.assertGreater(report[value], 0)
        self.assertEqual([keep], list(keep.parent.iterdir()))
        self.assertEqual(keep.read_bytes(), b"keep")

    async def settled(self, manager):
        return await eventually(lambda: next(
            (item for item in manager.file_requests.snapshot() if item["status"] != "sending"),
            None,
        ))

    def requests(self, manager):
        return {item["id"]: item["status"] for item in manager.file_requests.snapshot()}

    async def ask(self, text="The photos, please"):
        with patch.dict(self.sender.settings, incoming_transfers=True):
            return await self.sender.file_requests.create(self.receiver_id, text)

    async def test_a_request_is_answered_with_an_ordinary_transfer(self):
        self.sender.settings["incoming_transfers"] = False
        with self.assertRaises(RuntimeError):
            await self.sender.file_requests.create(self.receiver_id, "")
        self.sender.settings["incoming_transfers"] = True
        first = await self.ask()
        await eventually(lambda: self.requests(self.sender)[first] == "waiting")
        received, = self.receiver.file_requests.snapshot()
        self.assertEqual(
            (received["id"], received["peer_id"], received["text"], received["status"]),
            (first, self.sender_id, "The photos, please", "pending"),
        )

        sent = []

        async def send(peer_id):
            sent.append(peer_id)
            return ["job"], None

        async def broken(_):
            raise RuntimeError("The queue is full")

        with self.assertRaises(RuntimeError):
            await self.receiver.file_requests.fulfil(first, broken)
        await self.receiver.file_requests.fulfil(first, send)
        self.assertEqual(sent, [self.sender_id])
        with self.assertRaises(LookupError):
            await self.receiver.file_requests.fulfil(first, send)

        # Requests survive a restart, and an old one cannot come back.
        await self.receiver.file_requests.load()
        self.assertEqual(self.requests(self.receiver), {first: "accepted"})
        message = {"kind": "request", "id": first, "text": "", "valid_seconds": 60}
        self.assertEqual(
            await self.receiver.file_requests.apply(self.sender_id, message), (False, False)
        )

    async def test_requests_can_be_withdrawn_expire_and_are_limited(self):
        self.sender.settings["incoming_transfers"] = True
        first = await self.ask()
        await eventually(lambda: self.requests(self.sender)[first] == "waiting")
        await self.sender.file_requests.cancel(first)
        await eventually(lambda: self.requests(self.receiver)[first] == "withdrawn")
        await self.receiver.file_requests.dismiss("incoming", first)
        self.assertEqual(self.requests(self.receiver), {})

        second = await self.ask()
        await eventually(lambda: self.requests(self.sender)[second] == "waiting")
        apply = self.receiver.file_requests.apply
        for kind in ("cancel", "accept", "decline"):
            # Another paired device cannot touch it.
            self.assertEqual(await apply("c" * 64, {"kind": kind, "id": second}), (False, False))
        for number in range(MAX_OPEN - 1):
            self.assertEqual((await apply(self.sender_id, {
                "kind": "request", "id": f"{number:032x}", "text": "", "valid_seconds": 10**9,
            }))[0], True)
        self.assertEqual(await apply(self.sender_id, {
            "kind": "request", "id": "f" * 32, "text": "", "valid_seconds": 60,
        }), (False, True))
        request = self.receiver.file_requests.requests["incoming", second]
        request["expires_at"] = (datetime.now(UTC) - timedelta(seconds=1)).isoformat()
        with self.assertRaises(LookupError):
            await self.receiver.file_requests.fulfil(second, None)
        await self.receiver.file_requests.review()
        self.assertEqual(self.requests(self.receiver)[second], "expired")

        # One device cannot displace the open request of another one.
        requests = self.receiver.file_requests
        other = requests.new("e" * 32, "incoming", "c" * 64, "", 3600)
        requests.requests = {("incoming", other["id"]): other, **requests.requests}
        for number in range(2 * MAX_KEPT):
            requests.new(f"{number:032d}", "incoming", self.sender_id, "", 60)["status"] = "withdrawn"
        await requests.save()
        self.assertEqual(self.requests(self.receiver)["e" * 32], "pending")
        self.assertLessEqual(len(requests.requests), MAX_KEPT + MAX_OPEN + 1)

        # Nothing is left once the trust ends.
        await self.revoke(self.receiver, self.sender_id)
        self.assertEqual(list(self.requests(self.receiver)), [other["id"]])


if __name__ == "__main__":
    unittest.main()
