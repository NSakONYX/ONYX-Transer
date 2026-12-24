import hashlib
import json
import select
import socket
import ssl
import struct
import threading
import unittest
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from websockets.sync.client import connect

from backend.config import ENGINE_PATH
from backend.security import DeviceSecurity
from backend.tests.test_cancellation import read_exact, send_header, tls_context
from backend.tests.test_desktop import desktop, read_state, request, wait_for


BODY = bytes(range(251)) * 3000
HASH = hashlib.sha256(BODY).digest()
EMPTY_HASH = hashlib.sha256(b"").digest()
RECEIVER_PORT = 7878


@contextmanager
def sever_after(listener, budget):
    """Forward TLS unchanged and close the connection after a fixed upload budget."""
    stopped = threading.Event()
    errors = []

    def relay():
        try:
            with listener.accept()[0] as sender:
                with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=5) as receiver:
                    pipes = {sender: receiver, receiver: sender}
                    sent = 0
                    while not stopped.is_set():
                        readable, _, _ = select.select(list(pipes), [], [], 0.1)
                        for source in readable:
                            data = source.recv(65536)
                            if not data:
                                return
                            if source is sender:
                                data = data[:budget - sent]
                                sent += len(data)
                            pipes[source].sendall(data)
                            if sent == budget:
                                return
        except OSError as error:
            if not stopped.is_set():
                errors.append(error)

    worker = threading.Thread(target=relay, daemon=True)
    worker.start()
    try:
        yield
    finally:
        stopped.set()
        worker.join(timeout=6)
    if errors:
        raise errors[0]


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the transfer engine first")
class ResumeTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory(prefix="onyx-resume-test-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.profile = self.root / "profile"
        self.destination = self.root / "received"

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
                probe.bind(("127.0.0.1", RECEIVER_PORT))
            except OSError:
                self.skipTest("The receiver port is already in use")
        self.assertEqual(api("settings", {
            "device_name": "Receiver",
            "receive_directory": str(self.destination),
            "max_outgoing_sessions": 4,
        }, method="PUT")[0], 200)
        self.assertEqual(api("server/start", method="POST")[0], 202)
        wait_for(lambda: any(job["ready"] for job in api("state")[1]["jobs"]))

    def approval(self, api, filename):
        return wait_for(lambda: next((
            item for item in api("requests")[1] if item["filename"] == filename
        ), None))

    def accept(self, api, pending):
        self.assertEqual(
            api(f"requests/{pending['id']}/decision", {"accept": True})[0], 200
        )

    def entries(self, api):
        return api("state")[1]["resume_entries"]

    def state_until(self, websocket, predicate):
        for _ in range(60):
            state = read_state(websocket)
            if predicate(state):
                return state
        self.fail("Expected WebSocket state was not received")

    @contextmanager
    def wire_session(self, *, context=None):
        context = context or tls_context(self.profile)
        with socket.create_connection(("127.0.0.1", RECEIVER_PORT), timeout=5) as raw:
            with context.wrap_socket(raw, server_hostname="onyx.invalid") as peer:
                peer.sendall(b"ONB5\0\x01")
                self.assertEqual(read_exact(peer, 1), b"\x01")
                yield peer

    @staticmethod
    def offer(peer, filename, transfer_id, resume=False):
        send_header(peer, filename, len(BODY))
        peer.sendall(transfer_id + HASH + bytes([resume]))

    def negotiate(self, peer):
        self.assertEqual(read_exact(peer, 1), b"\x01")
        offset = struct.unpack(">Q", read_exact(peer, 8))[0]
        self.assertEqual(read_exact(peer, 32), hashlib.sha256(BODY[:offset]).digest())
        peer.sendall(b"\x01")
        return offset

    def make_partial(self, api, filename, transfer_id):
        with self.wire_session() as peer:
            self.offer(peer, filename, transfer_id)
            self.accept(api, self.approval(api, filename))
            self.assertEqual(self.negotiate(peer), 0)
            peer.sendall(BODY[:110000])
        entry = wait_for(lambda: next((
            item for item in self.entries(api) if item["filename"] == filename
        ), None))
        self.assertEqual(entry["offset"], 110000)
        return entry

    def test_real_transfer_resumes_after_restart_and_rejects_changed_source(self):
        source = self.root / "sample.bin"
        source.write_bytes(BODY)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(6)
            relay_address = f"127.0.0.1:{listener.getsockname()[1]}"
            with self.managed() as (api, websocket, _):
                self.start_receiver(api)
                identity = api("identity")[1]
                with sever_after(listener, 220000):
                    self.assertEqual(api("transfers/send", {
                        "address": relay_address, "peer_id": identity["fingerprint"],
                        "files": [str(source)],
                    })[0], 202)
                    self.accept(api, self.approval(api, source.name))
                    state = self.state_until(websocket, lambda state: len(state["resume_entries"]) == 2)

            entries = {item["direction"]: item for item in state["resume_entries"]}
            self.assertGreater(entries["receive"]["offset"], 0)
            self.assertLess(entries["receive"]["offset"], len(BODY))
            self.assertFalse((self.destination / source.name).exists())
            resume = f"partials/{entries['send']['id']}/resume"
            with self.managed() as (api, websocket, port):
                self.assertEqual({item["id"] for item in self.entries(api)}, {
                    item["id"] for item in entries.values()
                })
                self.assertEqual(request(port, "bad-token", resume, method="POST")[0], 401)
                self.start_receiver(api)
                # Resume may use a newly discovered address for the same TLS identity.
                self.assertEqual(api("devices/discover", method="POST")[0], 202)
                wait_for(lambda: any(
                    item["peer_id"] == identity["fingerprint"]
                    and item["address"] == f"127.0.0.1:{RECEIVER_PORT}"
                    for item in api("devices")[1]
                ))
                source.unlink()
                missing = api(resume, method="POST")
                self.assertEqual(missing[0], 409, missing)
                self.assertIn("Source file is missing", missing[1]["detail"])
                source.write_bytes(b"x" + BODY[1:])
                response = api(resume, method="POST")
                self.assertEqual(response[0], 202, response)
                wait_for(lambda: any(
                    job["id"] == response[1]["job_id"] and job["status"] == "failed"
                    and "contents changed" in job["error"] for job in api("state")[1]["jobs"]
                ))
                self.assertFalse(api("requests")[1])
                source.write_bytes(BODY)
                response = api(resume, method="POST")
                self.assertEqual(response[0], 202, response)
                pending = self.approval(api, source.name)
                self.assertEqual(api(resume, method="POST")[0], 409)
                self.accept(api, pending)
                final = self.state_until(websocket, lambda state: sum(
                    row["status"] == "completed" for row in state["transfers"]
                ) == 2 and not state["resume_entries"])
                rows = [row for row in final["transfers"] if row["status"] == "completed"]
                self.assertEqual({row["sha256"] for row in rows}, {HASH.hex()})
                self.assertEqual({row["resume_key"] for row in rows}, {
                    item["id"] for item in entries.values()
                })
                self.assertEqual((self.destination / source.name).read_bytes(), BODY)
                self.assertFalse(list(self.destination.glob(".onyx-*.part")))

    def test_receiver_negotiates_verified_offset_and_preserves_name_collision(self):
        with self.managed() as (api, _, __):
            self.start_receiver(api)
            name, transfer_id = "collision.bin", bytes([1]) * 16
            saved = self.make_partial(api, name, transfer_id)
            part = next(self.destination.glob(".onyx-*.part"))
            # Emulate a process crash after writing beyond the durable checkpoint.
            with part.open("ab") as file:
                file.write(b"uncommitted data")
            destination = self.destination / name
            destination.write_bytes(b"existing file")
            with self.wire_session() as peer:
                self.offer(peer, name, transfer_id, resume=True)
                self.accept(api, self.approval(api, name))
                self.assertEqual(read_exact(peer, 1), b"\x00")
            self.assertEqual(destination.read_bytes(), b"existing file")
            destination.unlink()
            wait_for(lambda: any(item["id"] == saved["id"] for item in self.entries(api)))

            with self.wire_session() as peer:
                self.offer(peer, name, transfer_id, resume=True)
                pending = self.approval(api, name)
                with self.wire_session() as competing:
                    self.offer(competing, name, transfer_id, resume=True)
                    self.assertEqual(read_exact(competing, 1), b"\x00")
                self.accept(api, pending)
                self.assertEqual(self.negotiate(peer), saved["offset"])
                peer.sendall(BODY[saved["offset"]:] + HASH)
                self.assertEqual(read_exact(peer, 1), b"\x02")
            self.assertEqual(hashlib.sha256(destination.read_bytes()).digest(), HASH)
            self.assertFalse(part.exists())

    def test_partial_is_bound_to_sender_and_corruption_is_rejected(self):
        other = DeviceSecurity(self.root / "other-security")
        other.initialize()
        with self.managed() as (api, _, __):
            identity = other.identity()
            code, response = api("peers", {
                "name": "Other sender",
                "expected_fingerprint": identity["fingerprint"],
                "certificate_pem": identity["certificate_pem"],
                "ca_pem": identity["ca_pem"],
            })
            self.assertEqual(code, 200, response)
            self.start_receiver(api)
            name, transfer_id = "bound.bin", bytes([2]) * 16
            self.make_partial(api, name, transfer_id)
            alternate = ssl.create_default_context(cafile=str(self.profile / "security" / "ca.pem"))
            alternate.load_cert_chain(other.cert_path, other.key_path)
            with self.wire_session(context=alternate) as peer:
                self.offer(peer, name, transfer_id, resume=True)
                self.assertEqual(read_exact(peer, 1), b"\x04")
            self.assertFalse(api("requests")[1])

            part = next(self.destination.glob(".onyx-*.part"))
            with part.open("r+b") as file:
                file.write(b"corruption")
            with self.wire_session() as peer:
                self.offer(peer, name, transfer_id, resume=True)
                self.accept(api, self.approval(api, name))
                self.assertEqual(read_exact(peer, 1), b"\x05")
            self.assertFalse(part.exists())
            self.assertFalse((self.destination / name).exists())
            wait_for(lambda: any(
                row["filename"] == name and row["status"] == "failed"
                for row in api("history")[1]["items"]
            ))

    def test_cancel_and_discard_remove_receiver_partial(self):
        with self.managed() as (api, websocket, _):
            self.start_receiver(api)
            name, transfer_id = "cancel.bin", bytes([3]) * 16
            self.make_partial(api, name, transfer_id)
            with self.wire_session() as peer:
                self.offer(peer, name, transfer_id, resume=True)
                pending = self.approval(api, name)
                self.assertEqual(api(f"sessions/{pending['session_id']}/cancel", method="POST")[0], 202)
                self.state_until(websocket, lambda state: any(
                    row["filename"] == name and row["status"] == "cancelled"
                    for row in state["transfers"]
                ))
            self.assertFalse(list(self.destination.glob(".onyx-*.part")))

            saved = self.make_partial(api, "discard.bin", bytes([4]) * 16)
            discard = f"partials/{saved['id']}/discard"
            self.assertEqual(api(discard, method="POST"), (200, {"status": "discarded"}))
            self.assertEqual(api(discard, method="POST")[0], 404)
            self.assertFalse(list(self.destination.glob(".onyx-*.part")))
            with self.wire_session() as peer:
                self.offer(peer, "discard.bin", bytes([4]) * 16, resume=True)
                self.assertEqual(read_exact(peer, 1), b"\x04")

    def test_sender_rejects_invalid_offset_before_sending_data(self):
        source = self.root / "invalid-offset.bin"
        source.write_bytes(BODY)
        with self.managed() as (api, _, __), socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.settimeout(5)
            address = f"127.0.0.1:{listener.getsockname()[1]}"
            identity = api("identity")[1]
            response = api("transfers/send", {
                "address": address, "peer_id": identity["fingerprint"], "files": [str(source)],
            })
            self.assertEqual(response[0], 202, response)
            context = tls_context(self.profile, server=True)
            with listener.accept()[0] as raw, context.wrap_socket(raw, server_side=True) as peer:
                peer.settimeout(5)
                self.assertEqual(read_exact(peer, 6), b"ONB5\0\x01")
                peer.sendall(b"\x01")
                header = read_exact(peer, 14)
                name_size, size = struct.unpack(">HQ", header[4:])
                read_exact(peer, name_size + 49)
                peer.sendall(b"\x01" + struct.pack(">Q", size + 1) + EMPTY_HASH)
                self.assertEqual(peer.recv(1), b"")
            wait_for(lambda: any(
                row["status"] == "failed" and row["error"] == "Invalid resume offset"
                for row in api("history")[1]["items"]
            ))
            self.assertFalse(self.entries(api))
