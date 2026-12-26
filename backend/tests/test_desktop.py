import hashlib
import json
import os
import queue
import secrets
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from contextlib import contextmanager
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener

from websockets.exceptions import InvalidStatus
from websockets.sync.client import connect

from backend.config import ENGINE_PATH, PROJECT_ROOT
from backend.database import Database


def port_is_free():
    with socket.socket() as probe:
        if os.name != "nt":
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            # Windows permits a loopback bind next to the engine's wildcard one.
            probe.bind(("0.0.0.0", 7878))
        except OSError:
            return False
        return True


def client_tls(profile):
    """Trust the identity of a profile like the engine does. Python 3.13 and later would also
    ask for certificate fields that ONYX identities do not have."""
    context = ssl.create_default_context(cafile=str(profile / "security" / "ca.pem"))
    context.verify_flags &= ~ssl.VERIFY_X509_STRICT
    return context


@contextmanager
def desktop(profile, *, port=0, receive=False):
    """Run a backend. All profiles on a host share the receiver port, so tests
    opt in to receiving. Use receive=None to keep the profile's own setting."""
    if receive is not None:
        database = Database(Path(profile) / "onyx.db")
        database.initialize()
        database.update_settings(
            database.get_settings() | {"incoming_transfers": receive}
        )
    token = secrets.token_hex(32)
    environment = {
        **os.environ,
        "ONYX_API_TOKEN": token,
        "ONYX_DATA_DIR": str(profile),
    }
    command = [sys.executable, "-B", "-m", "backend.desktop"]
    if port:
        command = [
            sys.executable,
            "-B",
            "-c",
            (
                "import asyncio, sys; from backend.desktop import serve; "
                "raise SystemExit(asyncio.run(serve(int(sys.argv[1]))))"
            ),
            str(port),
        ]
    with tempfile.TemporaryFile() as logs, subprocess.Popen(
        command,
        cwd=PROJECT_ROOT,
        env=environment,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=logs,
        text=True,
        encoding="utf-8",
    ) as process:
        events = queue.Queue()

        def read_stdout():
            for line in process.stdout:
                events.put(json.loads(line))
            events.put(None)

        reader = threading.Thread(target=read_stdout, daemon=True)
        reader.start()
        try:
            yield process, token, events
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=16)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
            reader.join(timeout=3)
            logs.seek(0)
            assert token.encode() not in logs.read(), "Backend logs contained credentials"


def request(port, token, path, body=None, *, method=None):
    opener = build_opener(ProxyHandler({}))
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        headers["Content-Type"] = "application/json"
    req = Request(
        f"http://127.0.0.1:{port}/api/{path}",
        data=json.dumps(body).encode() if body is not None else None,
        method=method,
        headers=headers,
    )
    try:
        with opener.open(req, timeout=8) as response:
            return response.status, json.load(response)
    except HTTPError as error:
        return error.code, json.load(error)


def wait_for(check, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.025)
    raise AssertionError("Expected condition was not reached")


def allow_incoming(api, allowed=True):
    settings = api("settings")[1]["settings"] | {"incoming_transfers": allowed}
    code, response = api("settings", settings, method="PUT")
    assert code == 200, response
    status = "listening" if allowed else "disabled"
    return wait_for(lambda: receiver_job(api, status))


def receiver_job(api, status="listening"):
    """Return the latest receiver job, or True without one, in the given status."""
    state = api("state")[1]
    if state["receiver"]["status"] != status:
        return None
    jobs = [job for job in state["jobs"] if job["kind"] == "server"]
    return jobs[-1] if jobs else True


def read_state(websocket):
    event = json.loads(websocket.recv(timeout=5))
    assert event["event"] == "state_updated", event
    return event["data"]


class ManagedBackendTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="onyx-managed-test-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def test_port_authentication_and_controlled_shutdown(self):
        with desktop(self.root / "profile") as (process, token, events):
            ready = events.get(timeout=15)
            self.assertEqual(ready["event"], "desktop_ready")
            port = ready["port"]
            self.assertEqual(request(port, "invalid", "state")[0], 401)
            self.assertEqual(request(port, token, "state")[0], 200)

            url = f"ws://127.0.0.1:{port}/ws"
            with (
                self.assertRaises(InvalidStatus),
                connect(url, subprotocols=["onyx", "invalid"], proxy=None),
            ):
                self.fail("An unauthenticated WebSocket connected")
            with connect(url, subprotocols=["onyx", token], proxy=None) as websocket:
                self.assertEqual(websocket.subprotocol, "onyx")
                first = read_state(websocket)
                self.assertEqual(first["jobs"], [])
                settings = first["settings"] | {"device_name": "Realtime-Test"}
                self.assertEqual(request(port, token, "settings", settings, method="PUT")[0], 200)
                self.assertEqual(read_state(websocket)["settings"]["device_name"], "Realtime-Test")

            with connect(url, subprotocols=["onyx", token], proxy=None) as websocket:
                self.assertEqual(read_state(websocket)["settings"]["device_name"], "Realtime-Test")

            self.assertEqual(request(port, "invalid", "desktop/shutdown", {"force": True})[0], 401)
            self.assertEqual(request(port, token, "desktop/shutdown", {"force": False})[0], 200)
            self.assertEqual(process.wait(timeout=10), 0)

    def test_parent_eof_releases_profile(self):
        profile = self.root / "profile"
        with desktop(profile) as (process, first_token, events):
            ready = events.get(timeout=15)
            self.assertEqual(ready["event"], "desktop_ready")
            process.stdin.close()
            self.assertEqual(process.wait(timeout=10), 0)
        with desktop(profile) as (_, second_token, events):
            self.assertNotEqual(first_token, second_token)
            self.assertEqual(events.get(timeout=15)["event"], "desktop_ready")

    def test_profile_collision_and_initialization_failure(self):
        profile = self.root / "profile"
        with desktop(profile) as (first_process, token, first_events):
            first = first_events.get(timeout=15)
            self.assertEqual(first["event"], "desktop_ready")
            with desktop(profile) as (second_process, _, second_events):
                self.assertEqual(second_events.get(timeout=15), {
                    "event": "desktop_error", "code": "profile_in_use",
                })
                self.assertNotEqual(second_process.wait(timeout=10), 0)
            self.assertIsNone(first_process.poll())
            self.assertEqual(request(first["port"], token, "state")[0], 200)

        broken = self.root / "broken"
        (broken / "security").mkdir(parents=True)
        (broken / "security" / "device.key").write_text("incomplete", encoding="utf-8")
        with desktop(broken) as (process, _, events):
            self.assertEqual(events.get(timeout=15), {
                "event": "desktop_error", "code": "initialization_failed",
            })
            self.assertNotEqual(process.wait(timeout=10), 0)

    def test_ephemeral_ports_and_bind_conflict(self):
        with desktop(self.root / "one") as (_, _, first_events):
            first = first_events.get(timeout=15)
            with desktop(self.root / "two") as (_, _, second_events):
                second = second_events.get(timeout=15)
                self.assertNotEqual(first["port"], second["port"])
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            with desktop(self.root / "conflict", port=listener.getsockname()[1]) as (process, _, events):
                self.assertEqual(events.get(timeout=15), {
                    "event": "desktop_error", "code": "bind_failed",
                })
                self.assertNotEqual(process.wait(timeout=10), 0)

    @unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine to test an incoming session")
    def test_shutdown_guard_preserves_incoming_transfer(self):
        if not port_is_free():
            self.skipTest("The receiver port is already in use")

        profile = self.root / "receiving-profile"
        with desktop(profile) as (process, token, events):
            port = events.get(timeout=15)["port"]
            destination = self.root / "received"
            self.assertEqual(request(port, token, "settings", {
                "device_name": "Closing-Test",
                "receive_directory": str(destination),
                "max_outgoing_sessions": 4,
            }, method="PUT")[0], 200)
            allow_incoming(lambda *args, **options: request(port, token, *args, **options))

            security = profile / "security"
            context = client_tls(profile)
            context.load_cert_chain(security / "device.pem", security / "device.key")
            body = b"keep the active session"
            filename = b"test.txt"
            raw = socket.create_connection(("127.0.0.1", 7878), timeout=5)
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                peer.sendall(b"ONB4" + struct.pack(">H", 1))
                self.assertEqual(peer.recv(1), b"\x01")
                # The engine must refuse even before the incoming file is visible.
                self.assertEqual(request(port, token, "desktop/shutdown", {"force": False})[0], 409)
                peer.sendall(b"ONX4" + struct.pack(">HQ", len(filename), len(body)) + filename)
                pending = wait_for(lambda: request(port, token, "requests")[1])[0]
                self.assertEqual(request(port, token, "desktop/shutdown", {"force": False})[0], 409)
                self.assertEqual(request(port, token, f"requests/{pending['id']}/decision", {"accept": True})[0], 200)
                self.assertEqual(peer.recv(1), b"\x01")
                peer.sendall(body + hashlib.sha256(body).digest())
                self.assertEqual(peer.recv(1), b"\x02")
            self.assertEqual((destination / filename.decode()).read_bytes(), body)

            wait_for(lambda: request(port, token, "desktop/shutdown", {"force": False})[0] == 200)
            self.assertEqual(process.wait(timeout=10), 0)

    @unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
    def test_paired_concurrent_sends_receive_decisions_and_disconnect(self):
        if not port_is_free():
            self.skipTest("The receiver port is already in use")

        source = self.root / "source with spaces"
        source.mkdir()
        receiver_profile = self.root / "receive-profile"
        sender_profile = self.root / "send-profile"
        destination = self.root / "received"
        files = {
            "Zażółć 東京.txt": b"data across TLS" * 50_000,
            "empty.txt": b"",
            "decline.txt": b"declined",
        }
        for name, body in files.items():
            (source / name).write_bytes(body)

        with (
            desktop(receiver_profile) as (_, receive_token, receive_events),
            desktop(sender_profile) as (_, send_token, send_events),
        ):
            receive_port = receive_events.get(timeout=15)["port"]
            send_port = send_events.get(timeout=15)["port"]

            def receiver(path, body=None, **options):
                return request(receive_port, receive_token, path, body, **options)

            def sender(path, body=None, **options):
                return request(send_port, send_token, path, body, **options)

            receiver_id = receiver("identity")[1]
            sender_id = sender("identity")[1]
            for api, identity, name in (
                (receiver, sender_id, "Sender"),
                (sender, receiver_id, "Receiver"),
            ):
                code, peer = api(
                    "peers",
                    {
                        "name": name,
                        "expected_fingerprint": identity["fingerprint"],
                        "certificate_pem": identity["certificate_pem"],
                        "ca_pem": identity["ca_pem"],
                    },
                )
                self.assertEqual(code, 200, peer)
                self.assertEqual(peer["fingerprint"], identity["fingerprint"])

            self.assertEqual(
                receiver(
                    "settings",
                    {
                        "device_name": "Receiver",
                        "receive_directory": str(destination),
                        "max_outgoing_sessions": 4,
                    },
                    method="PUT",
                )[0],
                200,
            )
            allow_incoming(receiver)
            self.assertEqual(sender("devices/discover", method="POST")[0], 202)
            device = wait_for(
                lambda: next(
                    (
                        item
                        for item in sender("devices")[1]
                        if item["peer_id"] == receiver_id["fingerprint"]
                        and item["address"] == "127.0.0.1:7878"
                    ),
                    None,
                )
            )

            def send(*names, peer_id=device["peer_id"], address=device["address"]):
                return sender(
                    "transfers/send",
                    {
                        "peer_id": peer_id,
                        "address": address,
                        "files": [str(source / name) for name in names],
                    },
                )

            self.assertEqual(send("missing.txt")[0], 400)
            self.assertEqual(send("empty.txt", peer_id="0" * 64)[0], 400)
            self.assertEqual(send("empty.txt", address="8.8.8.8:7878")[0], 400)

            url = f"ws://127.0.0.1:{receive_port}/ws"
            with connect(
                url, subprotocols=["onyx", receive_token], proxy=None
            ) as websocket:
                read_state(websocket)
                job_ids = set()
                for name in files:
                    code, response = send(name)
                    self.assertEqual(code, 202, response)
                    job_ids.add(response["job_id"])
                self.assertEqual(len(job_ids), 3)
                for _ in range(25):
                    incoming = read_state(websocket)["pending_requests"]
                    if len(incoming) == 3:
                        break
                self.assertEqual(len(incoming), 3)
                self.assertEqual(len({entry["id"] for entry in incoming}), 3)
                wait_for(
                    lambda: (
                        sum(
                            item["awaiting_receiver"] for item in sender("transfers")[1]
                        )
                        == 3
                    )
                )

                for entry in incoming:
                    self.assertEqual(entry["peer_id"], sender_id["fingerprint"])
                    self.assertEqual(entry["receive_directory"], str(destination))
                    self.assertEqual(
                        entry["total_bytes"], len(files[entry["filename"]])
                    )
                    decision = f"requests/{entry['id']}/decision"
                    body = {"accept": entry["filename"] != "decline.txt"}
                    self.assertEqual(receiver(decision, body)[0], 200)
                    self.assertIn(receiver(decision, body)[0], (404, 409))

                for _ in range(30):
                    transfers = read_state(websocket)["transfers"]
                    if sum(item["status"] == "completed" for item in transfers) == 2:
                        break
                self.assertEqual(
                    sum(item["status"] == "completed" for item in transfers), 2
                )
                wait_for(
                    lambda: (
                        sum(
                            item["status"] == "completed"
                            for item in sender("transfers")[1]
                        )
                        == 2
                    )
                )
                for item in sender("transfers")[1]:
                    name = item["filename"]
                    if name == "decline.txt":
                        self.assertEqual(item["status"], "failed")
                        self.assertIn("rejected", item["error"])
                    else:
                        received = (destination / name).read_bytes()
                        digest = hashlib.sha256(files[name]).hexdigest()
                        self.assertEqual(hashlib.sha256(received).hexdigest(), digest)
                        self.assertEqual(item["sha256"], digest)
                self.assertFalse((destination / "decline.txt").exists())
                self.assertEqual(
                    receiver("state")[1]["request_results"][-1]["decision"], "rejected"
                )

                security = sender_profile / "security"
                context = client_tls(receiver_profile)
                context.load_cert_chain(
                    security / "device.pem", security / "device.key"
                )
                raw = socket.create_connection(("127.0.0.1", 7878), timeout=5)
                partial = b"part.bin"
                with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                    peer.sendall(b"ONB4" + struct.pack(">H", 1))
                    self.assertEqual(peer.recv(1), b"\x01")
                    peer.sendall(
                        b"ONX4" + struct.pack(">HQ", len(partial), 131072) + partial
                    )
                    pending = wait_for(lambda: receiver("requests")[1])[0]
                    self.assertEqual(
                        receiver(
                            f"requests/{pending['id']}/decision", {"accept": True}
                        )[0],
                        200,
                    )
                    self.assertEqual(peer.recv(1), b"\x01")
                    time.sleep(0.3)
                    peer.sendall(b"a" * 65536)
                    for _ in range(20):
                        progress = next(
                            (
                                item
                                for item in read_state(websocket)["transfers"]
                                if item["filename"] == "part.bin"
                            ),
                            None,
                        )
                        if progress and progress["transferred_bytes"]:
                            break
                    self.assertGreater(progress["transferred_bytes"], 0)
                    self.assertLessEqual(progress["transferred_bytes"], 65536)
                    self.assertEqual(progress["status"], "active")
                    self.assertEqual(
                        progress["percentage"],
                        progress["transferred_bytes"] / 131072 * 100,
                    )
                wait_for(
                    lambda: any(
                        item["filename"] == "part.bin" and item["status"] == "interrupted"
                        for item in receiver("transfers")[1]
                    )
                )
                self.assertFalse((destination / "part.bin").exists())
                self.assertFalse(list(destination.glob(".onyx-*.part")))


if __name__ == "__main__":
    unittest.main()
