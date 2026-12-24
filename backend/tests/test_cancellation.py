import hashlib
import socket
import ssl
import struct
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from websockets.sync.client import connect

from backend.config import ENGINE_PATH
from backend.tests.test_desktop import desktop, read_state, request, wait_for


def tls_context(profile, *, server=False):
    security = profile / "security"
    if server:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.verify_mode = ssl.CERT_REQUIRED
        context.load_verify_locations(cafile=str(security / "ca.pem"))
    else:
        context = ssl.create_default_context(cafile=str(security / "ca.pem"))
    context.load_cert_chain(security / "device.pem", security / "device.key")
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    return context


def read_exact(peer, size):
    data = bytearray()
    while len(data) < size:
        chunk = peer.recv(size - len(data))
        if not chunk:
            raise EOFError("Peer disconnected")
        data.extend(chunk)
    return bytes(data)


def send_header(peer, name, size):
    filename = name.encode()
    peer.sendall(b"ONX4" + struct.pack(">HQ", len(filename), size) + filename)


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class CancellationTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="onyx-cancel-test-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.profile = self.root / "profile"

    @contextmanager
    def managed(self):
        with desktop(self.profile) as (_, token, events):
            port = events.get(timeout=15)["port"]

            def api(path, body=None, *, method=None):
                return request(port, token, path, body, method=method)

            with connect(
                f"ws://127.0.0.1:{port}/ws", subprotocols=["onyx", token], proxy=None
            ) as websocket:
                read_state(websocket)
                yield api, websocket, port

    def start_receiver(self, api):
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", 7878))
            except OSError:
                self.skipTest("The receiver port is already in use")

        destination = self.root / "received"
        self.assertEqual(api("settings", {
            "device_name": "Receiver",
            "receive_directory": str(destination),
            "max_outgoing_sessions": 4,
        }, method="PUT")[0], 200)
        self.assertEqual(api("server/start", method="POST")[0], 202)
        wait_for(lambda: any(job["ready"] for job in api("state")[1]["jobs"]))
        return destination

    @contextmanager
    def incoming(self, files):
        context = tls_context(self.profile)
        with socket.create_connection(("127.0.0.1", 7878), timeout=5) as raw:
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                peer.sendall(b"ONB4" + struct.pack(">H", files))
                self.assertEqual(read_exact(peer, 1), b"\x01")
                yield peer

    def find_request(self, api, name):
        return wait_for(lambda: next((
            item for item in api("requests")[1] if item["filename"] == name
        ), None))

    def accept_file(self, api, peer, name, size):
        send_header(peer, name, size)
        pending = self.find_request(api, name)
        self.assertEqual(
            api(f"requests/{pending['id']}/decision", {"accept": True})[0], 200
        )
        self.assertEqual(read_exact(peer, 1), b"\x01")
        return pending["session_id"]

    def websocket_state(self, websocket, matches):
        for _ in range(30):
            state = read_state(websocket)
            if matches(state):
                return state
        self.fail("Expected WebSocket state was not received")

    def test_incoming_cancel_during_approval_and_remote_disconnect(self):
        with self.managed() as (api, websocket, port):
            destination = self.start_receiver(api)
            with self.incoming(1) as peer:
                send_header(peer, "waiting.txt", 10)
                pending = self.find_request(api, "waiting.txt")
                path = f"sessions/{pending['session_id']}/cancel"
                self.assertEqual(request(port, "invalid", path, method="POST")[0], 401)
                self.assertEqual(api(path, method="POST")[0], 202)
                state = self.websocket_state(websocket, lambda state: any(
                    item["status"] == "cancelled" for item in state["transfers"]
                ))
                self.assertFalse(state["pending_requests"])
                self.assertFalse(state["sessions"])
                self.assertEqual(state["request_results"][-1]["decision"], "cancelled")
                self.assertEqual(api(path, method="POST"), (202, {"status": "cancelled"}))
                self.assertFalse((destination / "waiting.txt").exists())

            with self.incoming(1) as peer:
                send_header(peer, "disconnected.txt", 10)
                pending = self.find_request(api, "disconnected.txt")
            state = self.websocket_state(websocket, lambda state: any(
                result["id"] == pending["id"] and result["decision"] == "interrupted"
                for result in state["request_results"]
            ))
            self.assertFalse(state["pending_requests"])
            self.assertEqual(api("history?status=cancelled")[1]["total"], 1)

            with self.incoming(1):
                session = wait_for(lambda: next(iter(api("state")[1]["sessions"]), None))
                self.assertEqual(api(f"sessions/{session['id']}/cancel", method="POST")[0], 202)
                self.websocket_state(websocket, lambda state: any(
                    item["id"] == session["id"] and item["status"] == "cancelled"
                    for item in state["transfers"]
                ))
            self.assertEqual(api("history?status=cancelled")[1]["total"], 2)

    def test_incoming_cancel_preserves_verified_files_and_parallel_session(self):
        with self.managed() as (api, websocket, _):
            destination = self.start_receiver(api)
            with self.incoming(2) as first, self.incoming(1) as other:
                body = b"verified earlier in the session"
                session = self.accept_file(api, first, "first.txt", len(body))
                first.sendall(body + hashlib.sha256(body).digest())
                self.assertEqual(read_exact(first, 1), b"\x02")

                self.assertEqual(self.accept_file(api, first, "partial.bin", 131072), session)
                time.sleep(0.3)
                first.sendall(b"a" * 65536)
                wait_for(lambda: any(
                    item["filename"] == "partial.bin" and item["transferred_bytes"] > 0
                    for item in api("transfers")[1]
                ))
                self.assertTrue(list(destination.glob(".onyx-*.part")))

                send_header(other, "parallel.txt", len(body))
                pending = self.find_request(api, "parallel.txt")
                path = f"sessions/{session}/cancel"
                with ThreadPoolExecutor(max_workers=2) as workers:
                    cancels = [workers.submit(api, path, method="POST") for _ in range(2)]
                    self.assertTrue(all(result.result()[0] == 202 for result in cancels))
                state = self.websocket_state(websocket, lambda state: any(
                    item["filename"] == "partial.bin" and item["status"] == "cancelled"
                    for item in state["transfers"]
                ))
                self.assertTrue(any(job["ready"] for job in state["jobs"]))
                self.assertIn(pending["id"], [entry["id"] for entry in state["pending_requests"]])
                self.assertFalse(list(destination.glob(".onyx-*.part")))
                self.assertFalse((destination / "partial.bin").exists())
                self.assertEqual((destination / "first.txt").read_bytes(), body)

                self.assertEqual(
                    api(f"requests/{pending['id']}/decision", {"accept": True})[0], 200
                )
                self.assertEqual(read_exact(other, 1), b"\x01")
                other.sendall(body + hashlib.sha256(body).digest())
                self.assertEqual(read_exact(other, 1), b"\x02")
                wait_for(lambda: not api("state")[1]["sessions"])
                self.assertEqual(
                    api(f"sessions/{pending['session_id']}/cancel", method="POST")[0], 404
                )
                completed = api("history?status=completed")[1]["items"]
                self.assertEqual({item["filename"] for item in completed}, {"first.txt", "parallel.txt"})
                cancelled = api("history?status=cancelled")[1]["items"]
                self.assertEqual([item["filename"] for item in cancelled], ["partial.bin"])

    def test_outgoing_cancel_while_waiting_and_during_data_transfer(self):
        with self.managed() as (api, websocket, _), socket.socket() as listener:
            context = tls_context(self.profile, server=True)
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(8)
            address = f"127.0.0.1:{listener.getsockname()[1]}"
            fingerprint = api("identity")[1]["fingerprint"]

            for waiting in (True, False):
                filename = "waiting.bin" if waiting else "sending.bin"
                source = self.root / filename
                with source.open("wb") as file:
                    file.truncate(8 * 1024 * 1024)
                code, response = api("transfers/send", {
                    "address": address, "peer_id": fingerprint, "files": [str(source)],
                })
                self.assertEqual(code, 202, response)
                raw, _ = listener.accept()
                with raw, context.wrap_socket(raw, server_side=True) as peer:
                    peer.settimeout(5)
                    self.assertEqual(read_exact(peer, 6), b"ONB5\0\x01")
                    peer.sendall(b"\x01")
                    header = read_exact(peer, 14)
                    self.assertEqual(header[:4], b"ONX4")
                    name_size, _ = struct.unpack(">HQ", header[4:])
                    self.assertEqual(read_exact(peer, name_size).decode(), filename)
                    self.assertEqual(read_exact(peer, 49)[-1], 0)
                    if not waiting:
                        peer.sendall(b"\x01" + struct.pack(">Q", 0) + hashlib.sha256(b"").digest())
                        self.assertEqual(read_exact(peer, 1), b"\x01")
                        self.assertEqual(read_exact(peer, 1024), bytes(1024))

                    transfer = wait_for(lambda: next((
                        item for item in api("transfers")[1] if item["filename"] == filename
                        and item["status"] == "active" and item["awaiting_receiver"] == waiting
                    ), None))
                    self.assertEqual(
                        api(f"sessions/{transfer['session_id']}/cancel", method="POST")[0], 202
                    )
                    try:
                        self.websocket_state(websocket, lambda state: any(
                            item["id"] == transfer["id"] and item["status"] == "cancelled"
                            for item in state["transfers"]
                        ))
                    except (AssertionError, TimeoutError) as error:
                        error.add_note(repr(api("state")[1]))
                        raise
                    # The peer never sends Complete; cancellation must unblock the engine.
                    wait_for(lambda: any(
                        job["id"] == response["job_id"] and job["status"] == "cancelled"
                        for job in api("state")[1]["jobs"]
                    ))

            self.assertEqual(api("history?direction=send&status=cancelled")[1]["total"], 2)
