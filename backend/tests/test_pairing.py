import hashlib
import socket
import tempfile
import unittest
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import serialization

from backend.config import ENGINE_PATH
from backend.engine_manager import EngineManager
from backend.security import AlreadyPairedError, DeviceSecurity
from backend.tests.test_desktop import desktop, request, wait_for


def identity_at(directory):
    security = DeviceSecurity(directory)
    security.initialize()
    return security, security.identity()


def pair_request(identity, name="Same name"):
    return {
        "name": name,
        "expected_fingerprint": identity["fingerprint"],
        "certificate_pem": identity["certificate_pem"],
        "ca_pem": identity["ca_pem"],
    }


class SecurityTests(unittest.TestCase):
    def test_import_validates_certificate_chain_fingerprint_and_duplicate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            security, own = identity_at(root / "local")
            _, remote = identity_at(root / "remote")
            _, other = identity_at(root / "other")

            with self.assertRaisesRegex(ValueError, "local identity"):
                security.add_peer(**pair_request(own))
            with self.assertRaisesRegex(ValueError, "fingerprint mismatch"):
                security.add_peer(
                    **(pair_request(remote) | {"expected_fingerprint": "0" * 64})
                )
            with self.assertRaisesRegex(ValueError, "Invalid pairing certificates"):
                security.add_peer(
                    **(pair_request(remote) | {"ca_pem": other["ca_pem"]})
                )

            certificate = x509.load_pem_x509_certificate(
                remote["certificate_pem"].encode()
            )
            der = bytearray(certificate.public_bytes(serialization.Encoding.DER))
            der[-1] ^= 1
            modified = x509.load_der_x509_certificate(bytes(der)).public_bytes(
                serialization.Encoding.PEM
            )
            with self.assertRaisesRegex(ValueError, "Invalid pairing certificates"):
                security.add_peer(
                    **(pair_request(remote) | {"certificate_pem": modified.decode()})
                )
            with self.assertRaisesRegex(ValueError, "Invalid pairing certificates"):
                security.add_peer(
                    **(
                        pair_request(remote)
                        | {"ca_pem": remote["ca_pem"] + other["ca_pem"]}
                    )
                )
            self.assertEqual(security.list_peers(), [])

            security.add_peer(**pair_request(remote))
            security.add_peer(**pair_request(other))
            with self.assertRaises(AlreadyPairedError):
                security.add_peer(**pair_request(remote, name="Replacement"))
            restarted = DeviceSecurity(root / "local")
            restarted.initialize()
            self.assertEqual(restarted.identity(), own)
            self.assertEqual(
                {peer["fingerprint"]: peer["name"] for peer in restarted.list_peers()},
                {remote["fingerprint"]: "Same name", other["fingerprint"]: "Same name"},
            )
            restarted.remove_peer(remote["fingerprint"])
            with self.assertRaisesRegex(ValueError, "not paired"):
                DeviceSecurity(root / "local").client_environment(remote["fingerprint"])


class DiscoveryTests(unittest.IsolatedAsyncioTestCase):
    async def test_observations_retain_addresses_without_creating_trust(self):
        with tempfile.TemporaryDirectory() as directory:
            security, _ = identity_at(Path(directory))
            manager = EngineManager(None, {}, security)
            manager.jobs["discovery"] = {"kind": "discover"}
            for address in ("192.168.1.1:7878", "192.168.1.2:7878", "192.168.1.1:7878"):
                await manager.handle_event(
                    "discovery",
                    {
                        "event": "device_found",
                        "name": "Unverified",
                        "peer_id": "a" * 64,
                        "address": address,
                        "receiver_available": True,
                    },
                )
            devices = manager.get_devices()
            self.assertEqual(
                [device["address"] for device in devices],
                ["192.168.1.1:7878", "192.168.1.2:7878"],
            )
            self.assertTrue(all(device["last_seen"] for device in devices))
            self.assertEqual(security.list_peers(), [])
            self.assertEqual(manager.trust_revision, 0)


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class PairingTransferTests(unittest.TestCase):
    def test_tls_rejects_unpaired_and_revoked_peers_and_wrong_discovery_identity(self):
        with socket.socket() as probe:
            try:
                probe.bind(("127.0.0.1", 7878))
            except OSError:
                self.skipTest("The receiver port is already in use")

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            incoming = root / "incoming"
            sender_profile = root / "sender"
            receiver_profile = root / "receiver"
            source = root / "check.txt"
            source.write_bytes(b"ONYX trust changes")
            _, claimed = identity_at(root / "claimed")

            with desktop(sender_profile) as (_, sender_token, sender_events):
                sender_port = sender_events.get(timeout=15)["port"]

                def sender(path, body=None, **options):
                    return request(sender_port, sender_token, path, body, **options)

                def send(peer_id):
                    return sender(
                        "transfers/send",
                        {
                            "address": "127.0.0.1:7878",
                            "peer_id": peer_id,
                            "files": [str(source)],
                        },
                    )

                def wait_job(job_id, status):
                    return wait_for(
                        lambda: any(
                            job["id"] == job_id and job["status"] == status
                            for job in sender("state")[1]["jobs"]
                        )
                    )

                own = sender("identity")[1]
                self.assertEqual(
                    set(own), {"name", "fingerprint", "certificate_pem", "ca_pem"}
                )
                self.assertNotIn("PRIVATE KEY", own["certificate_pem"] + own["ca_pem"])
                with desktop(receiver_profile) as (_, receiver_token, receiver_events):
                    receiver_port = receiver_events.get(timeout=15)["port"]

                    def receiver(path, body=None, **options):
                        return request(
                            receiver_port, receiver_token, path, body, **options
                        )

                    remote = receiver("identity")[1]
                    fingerprint = remote["fingerprint"]
                    self.assertEqual(send(fingerprint)[0], 400)
                    self.assertEqual(
                        receiver(
                            "settings",
                            {
                                "device_name": "Receiver",
                                "receive_directory": str(incoming),
                                "max_outgoing_sessions": 4,
                            },
                            method="PUT",
                        )[0],
                        200,
                    )

                    self.assertEqual(sender("peers", pair_request(remote))[0], 200)
                    self.assertEqual(sender("peers", pair_request(claimed))[0], 200)
                    self.assertEqual(sender("peers", pair_request(remote))[0], 409)

                    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as discovery:
                        try:
                            discovery.bind(("127.0.0.1", 7879))
                        except OSError:
                            self.skipTest("The discovery port is already in use")
                        discovery.settimeout(5)
                        code, job = sender("devices/discover", method="POST")
                        self.assertEqual(code, 202)
                        query, address = discovery.recvfrom(1024)
                        self.assertEqual(query, b"ONX4_DISCOVER")
                        announcement = (
                            f"ONX4_DEVICE|Claimed|7878|{claimed['fingerprint']}"
                        )
                        discovery.sendto(announcement.encode(), address)
                        wait_job(job["job_id"], "completed")
                    advertised = next(
                        item
                        for item in sender("devices")[1]
                        if item["peer_id"] == claimed["fingerprint"]
                    )
                    self.assertEqual(advertised["address"], "127.0.0.1:7878")
                    self.assertEqual(receiver("server/start", method="POST")[0], 202)
                    wait_for(
                        lambda: any(
                            job["ready"] for job in receiver("state")[1]["jobs"]
                        )
                    )
                    self.assertEqual(receiver("peers", pair_request(own))[0], 409)
                    status, job = send(fingerprint)
                    self.assertEqual(status, 202)
                    wait_job(job["job_id"], "failed")
                    self.assertEqual(receiver("requests")[1], [])
                    self.assertEqual(receiver("server/stop", method="POST")[0], 200)
                    self.assertEqual(receiver("peers", pair_request(own))[0], 200)
                    self.assertEqual(receiver("state")[1]["trust_revision"], 1)
                    self.assertEqual(receiver("server/start", method="POST")[0], 202)
                    wait_for(
                        lambda: any(
                            job["ready"] for job in receiver("state")[1]["jobs"]
                        )
                    )

                    # A discovered address can advertise a locally paired fingerprint,
                    # but the listener at that address still must prove that identity.
                    status, job = send(advertised["peer_id"])
                    self.assertEqual(status, 202)
                    wait_job(job["job_id"], "failed")
                    self.assertEqual(receiver("requests")[1], [])

                    status, job = send(fingerprint)
                    self.assertEqual(status, 202)
                    pending = wait_for(lambda: receiver("requests")[1])[0]
                    self.assertEqual(
                        receiver(f"peers/{own['fingerprint']}", method="DELETE")[0], 409
                    )
                    self.assertEqual(receiver("server/stop", method="POST")[0], 409)
                    self.assertEqual(
                        receiver(
                            f"requests/{pending['id']}/decision", {"accept": True}
                        )[0],
                        200,
                    )
                    wait_job(job["job_id"], "completed")
                    digest = hashlib.sha256(source.read_bytes()).digest()
                    self.assertEqual(
                        hashlib.sha256((incoming / source.name).read_bytes()).digest(),
                        digest,
                    )
                    wait_for(lambda: receiver("server/stop", method="POST")[0] == 200)
                    self.assertEqual(
                        receiver(f"peers/{own['fingerprint']}", method="DELETE")[0], 200
                    )
                    self.assertEqual(receiver("state")[1]["trust_revision"], 2)

                with desktop(receiver_profile) as (_, token, events):
                    port = events.get(timeout=15)["port"]

                    def receiver(path, body=None, **options):
                        return request(port, token, path, body, **options)

                    self.assertEqual(
                        receiver("identity")[1]["fingerprint"], fingerprint
                    )
                    self.assertEqual(receiver("peers")[1], [])
                    self.assertEqual(receiver("history")[1]["total"], 1)
                    self.assertEqual(receiver("server/start", method="POST")[0], 202)
                    wait_for(
                        lambda: any(
                            job["ready"] for job in receiver("state")[1]["jobs"]
                        )
                    )
                    status, job = send(fingerprint)
                    self.assertEqual(status, 202)
                    wait_job(job["job_id"], "failed")
                    self.assertEqual(receiver("requests")[1], [])
                    self.assertEqual(receiver("history")[1]["total"], 1)

                self.assertEqual(
                    sender(f"peers/{fingerprint}", method="DELETE")[0], 200
                )
                self.assertEqual(send(fingerprint)[0], 400)
