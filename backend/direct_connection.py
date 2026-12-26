"""Find a device by an address that the user enters, without automatic discovery.

An address never establishes trust. The device proves its identity in the TLS handshake,
and only a certificate from an earlier pairing makes it a trusted device. An unknown
device goes through the same pairing as a discovered one.
"""

import asyncio
import hashlib
import ipaddress
import logging
import secrets
import socket
import ssl

from .config import lan_ipv4
from .pairing_protocol import PairingFailure, identify, validate_name

logger = logging.getLogger(__name__)
RECEIVER_PORT = 7878
RESPONDER_PORT = 7879
CONNECT_SECONDS = 5
# How long an unknown device can be paired after it was found.
OFFER_SECONDS = 10 * 60
# Announcements expire after 16 seconds.
PROBE_INTERVAL = 6
FOLDER_UPDATES = "onyx-folder-update/1"
FOLDERS = "onyx-folders/1"
# The receiver answers with the newest protocol that both sides know.
PROTOCOLS = [FOLDER_UPDATES, FOLDERS, "onyx-files/2", "onyx-files/1", "onyx-receipts/1"]
INVALID_ADDRESS = "Enter a local IPv4 address, for example 192.168.1.20."
UNAVAILABLE = (
    "No ONYX Transfer device answers at this address. Check that the app is open there, "
    "that it allows incoming transfers, and that a firewall does not block it."
)
NOT_ONYX = "Another program answers at this address, not ONYX Transfer."
OLDER = (
    "The device runs ONYX Transfer but does not identify itself. Turn on incoming "
    "transfers there, or update ONYX Transfer on that device."
)


def parse_address(value):
    """Return the host and the receiver port of an address from the user."""
    host, separator, port = value.strip().partition(":")
    try:
        host = lan_ipv4(host.strip())
    except ValueError as error:
        raise ValueError(
            "Only addresses in a local network are allowed."
            if is_ipv4(host.strip()) else INVALID_ADDRESS
        ) from error
    if not separator:
        return host, RECEIVER_PORT
    if not port.isascii() or not port.isdigit() or not 1 <= int(port) <= 65535:
        raise ValueError("Enter a port between 1 and 65535, or only the address.")
    return host, int(port)


def is_ipv4(host):
    try:
        ipaddress.IPv4Address(host)
    except ValueError:
        return False
    return True


async def read_identity(host, port):
    """Return the fingerprint of the receiver at an address and its newest protocol.

    The certificate is not checked against any authority here. The handshake proves that
    the device holds the private key, and the caller compares the fingerprint.
    """
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.set_alpn_protocols(PROTOCOLS)
    async with asyncio.timeout(CONNECT_SECONDS):
        _, writer = await asyncio.open_connection(
            host, port, ssl=context, server_hostname="onyx.invalid"
        )
        try:
            tls = writer.get_extra_info("ssl_object")
            certificate = tls.getpeercert(binary_form=True)
            return hashlib.sha256(certificate).hexdigest(), tls.selected_alpn_protocol()
        finally:
            # The receiver expects a client certificate and closes the connection.
            writer.transport.abort()


class Responder(asyncio.DatagramProtocol):
    """Collect answers to a request that also finds devices of older versions."""

    REQUEST = b"ONX4_DISCOVER"

    def __init__(self, found):
        self.found = found

    def datagram_received(self, data, source):
        try:
            prefix, name, port, peer_id = data.decode("ascii").split("|")
            host = lan_ipv4(source[0])
            if (
                prefix == "ONX4_DEVICE" and validate_name(name)
                and len(peer_id) == 64 and int(peer_id, 16) >= 0 and 1 <= int(port) <= 65535
            ):
                self.found(host, int(port), name, peer_id.lower())
        except ValueError:
            return

    def error_received(self, error):
        # Windows reports a closed remote port here.
        logger.debug("Unable to ask a device for its status: %s", error)


class DirectConnection:
    def __init__(self, manager, port=RECEIVER_PORT):
        self.manager = manager
        self.port = port
        self.result = None
        self.task = None
        # Unknown devices that can be paired, by fingerprint.
        self.offers = {}
        # Paired devices that answered at an address since the app has started.
        self.verified = {}
        self.monitor_task = None
        self.transport = None

    def start(self, address, expected=None):
        if self.manager.closing:
            raise RuntimeError("ONYX Transfer is closing.")
        if self.task is not None and not self.task.done():
            raise RuntimeError("A connection attempt is already in progress.")
        host, port = parse_address(address)
        self.result = {
            "id": secrets.token_hex(16),
            "address": host if port == RECEIVER_PORT else f"{host}:{port}",
            "status": "connecting",
            "message": None,
            "fingerprint": None,
            "name": None,
            # The complete address for a pairing request.
            "endpoint": f"{host}:{port}",
            # The paired device that was expected at this address.
            "expected": expected,
        }
        self.task = asyncio.get_running_loop().create_task(self.run(self.result, host, port))
        self.manager.notify()
        return self.result["id"]

    def cancel(self):
        if self.task is not None and not self.task.done():
            self.task.cancel()

    def dismiss(self):
        self.cancel()
        self.result = None
        self.manager.notify()

    async def run(self, result, host, port):
        try:
            outcome = await self.find(result, host, port)
        except asyncio.CancelledError:
            outcome = {"status": "cancelled"}
        except Exception:
            logger.exception("Unable to connect to a device by its address")
            outcome = {"status": "unavailable", "message": UNAVAILABLE}
        result.update(outcome)
        self.manager.notify()

    async def find(self, result, host, port):
        name = None
        receiving = True
        try:
            fingerprint, protocol = await read_identity(host, port)
        except ssl.SSLError:
            return {"status": "unavailable", "message": NOT_ONYX}
        except (OSError, EOFError, TimeoutError):
            receiving = False
            # The receiver can be turned off while the device still accepts pairing.
            try:
                async with asyncio.timeout(CONNECT_SECONDS):
                    identity = await identify(
                        self.manager.security, host, self.manager.pairing.port
                    )
            except PairingFailure as error:
                if error.status == "busy":
                    return {
                        "status": "unavailable",
                        "message": "The device is busy. Wait a minute and try again.",
                    }
                return {"status": "older", "message": OLDER}
            except (OSError, EOFError, TimeoutError):
                return {"status": "unavailable", "message": UNAVAILABLE}
            fingerprint, name = identity["fingerprint"], identity["name"]
            protocol = None

        security = self.manager.security
        if fingerprint == (await asyncio.to_thread(security.identity))["fingerprint"]:
            return {"status": "self", "message": "This is the address of this computer."}
        profiles = self.manager.profiles
        address = f"{host}:{port}"
        found = {"fingerprint": fingerprint, "name": profiles.names.get(fingerprint, name)}
        expected = result["expected"] or next(
            (peer for peer, profile in profiles.profiles.items() if profile["address"] == address),
            None,
        )
        result["expected"] = expected if expected != fingerprint else None

        if fingerprint in profiles.names:
            profiles.seen(
                fingerprint, address, protocol == FOLDER_UPDATES if protocol else None
            )
            self.observe(fingerprint, address, receiving)
            if receiving:
                self.verified[fingerprint] = address
                self.manager.queue.wake()
            return found | {
                "status": "paired",
                "message": None if receiving else (
                    "The device is paired but does not allow incoming transfers now."
                ),
            }

        self.offers[fingerprint] = (
            asyncio.get_running_loop().time() + OFFER_SECONDS,
            {"name": name or host, "address": address, "peer_id": fingerprint},
        )
        if expected is not None:
            return found | {
                "status": "mismatch",
                "message": (
                    f"Another device answers at the last address of "
                    f"{profiles.label(expected)}. It is not the device that you paired."
                ),
            }
        return found | {"status": "unknown"}

    def observe(self, fingerprint, address, receiving=True):
        discovery = self.manager.discovery
        discovery.observe({
            "name": self.manager.profiles.names[fingerprint],
            "address": address,
            "peer_id": fingerprint,
            "receiver_available": receiving,
            # Unknown. A complete announcement of the device takes precedence.
            "pairing_available": None,
        })

    def offer(self, fingerprint, address):
        """Return an unknown device that was found at this address."""
        expires, device = self.offers.get(fingerprint, (0, None))
        if device is None or device["address"] != address:
            return None
        return device if expires > asyncio.get_running_loop().time() else None

    def start_monitor(self):
        self.monitor_task = asyncio.create_task(self.monitor())

    async def monitor(self):
        """Keep paired devices visible that multicast announcements do not reach."""
        while True:
            if self.manager.settings["automatic_discovery"]:
                await self.probe()
            await asyncio.sleep(PROBE_INTERVAL)

    async def probe(self):
        """Ask paired devices at their last addresses whether they can receive."""
        announced = {
            device["peer_id"] for device in self.manager.get_devices()
            if device["pairing_available"] is not None
        }
        addresses = [
            profile["address"] for fingerprint, profile in self.manager.profiles.profiles.items()
            if profile["address"] and fingerprint not in announced
        ]
        if not addresses:
            return
        try:
            if self.transport is None or self.transport.is_closing():
                self.transport, _ = await asyncio.get_running_loop().create_datagram_endpoint(
                    lambda: Responder(self.answered), local_addr=("0.0.0.0", 0),
                    family=socket.AF_INET,
                )
            for address in addresses:
                self.transport.sendto(
                    Responder.REQUEST, (address.rpartition(":")[0], RESPONDER_PORT)
                )
        except OSError as error:
            logger.debug("Unable to ask devices for their status: %s", error)

    def answered(self, host, port, _name, fingerprint):
        # As in an announcement, the identity is only checked when a transfer connects.
        address = f"{host}:{port}"
        if self.manager.profiles.get(fingerprint)["address"] == address:
            self.observe(fingerprint, address)

    async def close(self):
        tasks = [task for task in (self.task, self.monitor_task) if task is not None]
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        if self.transport is not None:
            self.transport.close()

    def snapshot(self):
        return dict(self.result) if self.result else None
