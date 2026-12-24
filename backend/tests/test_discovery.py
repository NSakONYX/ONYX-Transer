import socket
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from websockets.sync.client import connect

from backend.config import ENGINE_PATH
from backend.discovery import DEVICE_EXPIRATION, Discovery
from backend.tests.test_desktop import desktop, read_state, request, wait_for


class DiscoveryCacheTests(unittest.TestCase):
    def test_duplicates_refresh_individual_addresses_and_expire(self):
        notify = Mock()
        discovery = Discovery(None, None, notify)
        observation = {
            "peer_id": "a" * 64,
            "name": "Neighbor",
            "address": "192.168.10.2:7878",
            "receiver_available": False,
        }
        with patch("backend.discovery.time.monotonic", return_value=100) as clock:
            discovery.observe(observation)
            discovery.observe(observation | {"address": "10.0.0.2:7878"})
            clock.return_value += DEVICE_EXPIRATION / 2
            discovery.observe(observation | {"receiver_available": True})
            devices = discovery.devices()
            self.assertEqual(len(devices), 2)
            self.assertTrue(devices[0]["receiver_available"])
            discovery.publish(clock.return_value)

            clock.return_value = 100 + DEVICE_EXPIRATION
            discovery.publish(clock.return_value)
            self.assertEqual(
                [device["address"] for device in discovery.devices()],
                [observation["address"]],
            )

            clock.return_value += DEVICE_EXPIRATION
            discovery.publish(clock.return_value)
            self.assertEqual(discovery.devices(), [])
            self.assertEqual(notify.call_count, 3)


def wait_state(websocket, predicate, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            state = read_state(websocket)
        except TimeoutError:
            continue
        if predicate(state):
            return state
    raise AssertionError("Expected discovery state was not received")


def observations(state, fingerprint):
    return [device for device in state["devices"] if device["peer_id"] == fingerprint]


@unittest.skipUnless(ENGINE_PATH.is_file(), "Build the Rust transfer engine first")
class BackgroundDiscoveryTests(unittest.TestCase):
    def test_two_profiles_discover_without_receivers_and_expire_on_shutdown(self):
        with tempfile.TemporaryDirectory(prefix="onyx-discovery-") as directory:
            first = Path(directory) / "first"
            second = Path(directory) / "second"
            with desktop(first) as (first_process, first_token, first_events):
                first_port = first_events.get(timeout=15)["port"]

                def first_api(path, body=None, method=None):
                    return request(first_port, first_token, path, body, method=method)

                first_id = first_api("identity")[1]["fingerprint"]
                settings = first_api("settings")[1]["settings"]
                self.assertTrue(settings["automatic_discovery"])

                with desktop(second) as (second_process, second_token, second_events):
                    second_port = second_events.get(timeout=15)["port"]

                    def second_api(path, body=None, method=None):
                        return request(
                            second_port, second_token, path, body, method=method
                        )

                    second_identity = second_api("identity")[1]
                    second_id = second_identity["fingerprint"]
                    self.assertNotEqual(first_id, second_id)

                    with connect(
                        f"ws://127.0.0.1:{first_port}/ws",
                        subprotocols=["onyx", first_token],
                        proxy=None,
                    ) as websocket:
                        state = wait_state(
                            websocket, lambda state: observations(state, second_id)
                        )
                        reports = observations(state, second_id)
                        self.assertEqual(
                            len(reports), len({report["address"] for report in reports})
                        )
                        self.assertTrue(
                            all(not report["receiver_available"] for report in reports)
                        )
                        self.assertFalse(observations(state, first_id))
                        self.assertEqual(state["jobs"], [])
                        self.assertEqual(first_api("peers")[1], [])

                        reverse = wait_for(
                            lambda: observations(second_api("state")[1], first_id)
                        )
                        self.assertTrue(
                            all(not report["receiver_available"] for report in reverse)
                        )
                        self.assertEqual(second_api("state")[1]["jobs"], [])
                        self.assertEqual(
                            first_api(
                                "peers",
                                {
                                    "name": "Saved neighbor",
                                    "expected_fingerprint": second_id,
                                    "certificate_pem": second_identity[
                                        "certificate_pem"
                                    ],
                                    "ca_pem": second_identity["ca_pem"],
                                },
                            )[0],
                            200,
                        )

                        self.assertEqual(
                            second_api("server/start", method="POST")[0], 202
                        )
                        wait_state(
                            websocket,
                            lambda state: any(
                                report["receiver_available"]
                                for report in observations(state, second_id)
                            ),
                        )
                        self.assertEqual(
                            second_api("server/stop", method="POST")[0], 200
                        )
                        wait_state(
                            websocket,
                            lambda state: (
                                observations(state, second_id)
                                and all(
                                    not report["receiver_available"]
                                    for report in observations(state, second_id)
                                )
                            ),
                        )

                        second_process.stdin.close()
                        self.assertEqual(second_process.wait(timeout=10), 0)
                        wait_state(
                            websocket,
                            lambda state: not observations(state, second_id),
                            timeout=22,
                        )
                        self.assertEqual(
                            first_api("peers")[1],
                            [{"name": "Saved neighbor", "fingerprint": second_id}],
                        )

                self.assertEqual(
                    first_api(
                        "settings",
                        settings | {"automatic_discovery": False},
                        "PUT",
                    )[0],
                    200,
                )
                self.assertEqual(
                    first_api("desktop/shutdown", {"force": False})[0], 200
                )
                self.assertEqual(first_process.wait(timeout=10), 0)

            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
                probe.bind(("0.0.0.0", 7880))

            with (
                desktop(first) as (_, first_token, first_events),
                desktop(second) as (_, second_token, second_events),
            ):
                first_port = first_events.get(timeout=15)["port"]
                second_port = second_events.get(timeout=15)["port"]
                self.assertFalse(
                    first_api("settings")[1]["settings"]["automatic_discovery"]
                )
                self.assertEqual(first_api("devices")[1], [])
                self.assertEqual(first_api("devices/discover", method="POST")[0], 202)
                wait_for(lambda: observations(first_api("state")[1], second_id))
                self.assertFalse(
                    observations(
                        request(second_port, second_token, "state")[1],
                        first_id,
                    )
                )
