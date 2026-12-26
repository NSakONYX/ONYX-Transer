import asyncio
import logging
import secrets
from collections import deque
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta
from pathlib import Path

from .config import lan_ipv4
from .pairing_protocol import (
    MAX_FRAME,
    Channel,
    PairingFailure,
    answer_identify,
    attempt_context,
    client_attempt,
    hello,
    server_attempt,
    sign_proof,
    transcript,
    validate_hello,
    verify_proof,
)

PAIRING_PORT = 7881
SESSION_SECONDS = 120
HANDSHAKE_SECONDS = 5
MAX_ATTEMPTS = 3
MAX_INCOMING = 4
SOURCE_REQUESTS = 3
GLOBAL_REQUESTS = 16
RATE_WINDOW = 60
logger = logging.getLogger(__name__)


@dataclass(slots=True)
class Session:
    role: str
    deadline: float
    expires_at: str
    id: str = field(default_factory=lambda: secrets.token_hex(16))
    phase: str = "connecting"
    name: str = ""
    fingerprint: str = ""
    remaining: int = MAX_ATTEMPTS
    incorrect: bool = False
    visible: bool = False
    committed: bool = False
    staged: Path | None = None
    channel: Channel | None = None
    decision: asyncio.Future | None = None
    cancelled: asyncio.Event = field(default_factory=asyncio.Event)
    code: str | None = field(default=None, repr=False)

    def public(self):
        return {
            "id": self.id,
            "role": self.role,
            "phase": self.phase,
            "name": self.name,
            "fingerprint": self.fingerprint,
            "expires_at": self.expires_at,
            "remaining": self.remaining,
            "incorrect": self.incorrect,
        }


class RequestLimit:
    def __init__(self):
        self.admitted = deque()

    def allow(self, source, now):
        while self.admitted and now - self.admitted[0][0] >= RATE_WINDOW:
            self.admitted.popleft()
        if (
            len(self.admitted) >= GLOBAL_REQUESTS
            or sum(ip == source for _, ip in self.admitted) >= SOURCE_REQUESTS
        ):
            return False
        self.admitted.append((now, source))
        return True


class Pairing:
    def __init__(self, manager, host="0.0.0.0", port=PAIRING_PORT):
        self.manager = manager
        self.host = host
        self.port = port
        self.server = None
        self.listener_error = None
        self.limit = RequestLimit()
        self.active = {}
        self.tasks = set()
        self.results = deque(maxlen=8)

    @property
    def available(self):
        return self.server is not None

    async def configure(self):
        if self.manager.settings.get("incoming_pairing", True):
            if self.server is None:
                try:
                    self.server = await asyncio.start_server(
                        self.incoming, self.host, self.port, limit=MAX_FRAME, backlog=8
                    )
                except OSError:
                    self.listener_error = (
                        f"Could not listen for LAN pairing requests on TCP {self.port}."
                    )
                else:
                    self.listener_error = None
            return
        self.stop_listening()
        for session in self.active.values():
            if session.role == "receiver" and session.phase != "finalizing":
                session.cancelled.set()

    def stop_listening(self):
        if self.server is not None:
            self.server.close()
            self.server = None
        self.listener_error = None

    async def close(self):
        self.stop_listening()
        for session in self.active.values():
            session.cancelled.set()
        await asyncio.gather(*self.tasks, return_exceptions=True)

    async def invitation(self):
        """Return what the QR code of this device contains.

        It holds the public identity and the local addresses, and nothing that is secret. A
        device that scans it still needs the consent and the one-time code.
        """
        if not self.available:
            raise RuntimeError(
                self.listener_error or "Pairing requests are turned off in the settings."
            )
        name = self.manager.settings["device_name"]
        identity = await asyncio.to_thread(self.manager.security.identity)
        event = next(
            event for event in await self.manager.bridge.run(
                ["invitation"],
                {"ONYX_DEVICE_NAME": name, "ONYX_IDENTITY_ID": identity["fingerprint"]},
                HANDSHAKE_SECONDS, "Could not read the network addresses.",
            ) if event["event"] == "invitation"
        )
        if event["code"] is None:
            raise RuntimeError("Connect this computer to a local network first.")
        return {"code": event["code"], "name": name, "addresses": event["addresses"]}

    def new_session(self, role):
        return Session(
            role,
            asyncio.get_running_loop().time() + SESSION_SECONDS,
            (datetime.now(UTC) + timedelta(seconds=SESSION_SECONDS)).isoformat(),
        )

    def incoming(self, reader, writer):
        if not self.available or self.manager.closing:
            writer.close()
            return
        try:
            source = lan_ipv4(writer.get_extra_info("peername")[0])
        except ValueError:
            writer.close()
            return
        if (
            not self.limit.allow(source, asyncio.get_running_loop().time())
            or sum(session.role == "receiver" for session in self.active.values())
            >= MAX_INCOMING
        ):
            channel = Channel(reader, writer, "receiver")
            channel.write("busy")
            writer.close()
            return
        session = self.new_session("receiver")
        session.channel = Channel(reader, writer, "receiver")
        self.launch(session, self.receive(session))

    def start(self, fingerprint, address):
        if self.manager.closing or any(
            session.role == "initiator" for session in self.active.values()
        ):
            raise RuntimeError("An outgoing pairing request is already in progress.")
        device = next(
            (
                device
                for device in self.manager.get_devices()
                if device["peer_id"] == fingerprint
                and device["address"] == address
                and device.get("pairing_available")
            ),
            # The user can also have found the device by its address.
            self.manager.direct.offer(fingerprint, address),
        )
        if device is None:
            raise ValueError("This device is no longer available for LAN pairing.")
        host = lan_ipv4(address.rsplit(":", 1)[0])
        self.require_unpaired(fingerprint)
        session = self.new_session("initiator")
        session.fingerprint = fingerprint
        session.name = device["name"]
        session.visible = True
        self.launch(session, self.initiate(session, host))

    def require_unpaired(self, fingerprint):
        if any(session.fingerprint == fingerprint for session in self.active.values()):
            raise RuntimeError(
                "A pairing request for this device is already in progress."
            )
        self.manager.security.new_peer_path(fingerprint)

    def launch(self, session, operation):
        self.active[session.id] = session
        task = asyncio.create_task(self.run(session, operation))
        self.tasks.add(task)
        task.add_done_callback(self.finished)
        self.manager.notify()

    def finished(self, task):
        self.tasks.discard(task)
        if not task.cancelled() and task.exception() is not None:
            logger.error("Unexpected failure in the LAN pairing service")

    async def run(self, session, operation):
        exchange = asyncio.create_task(operation)
        cancellation = asyncio.create_task(session.cancelled.wait())
        status = "verification_failed"
        remote = False
        try:
            async with asyncio.timeout_at(session.deadline):
                await asyncio.wait(
                    (exchange, cancellation), return_when=asyncio.FIRST_COMPLETED
                )
                if exchange.done():
                    await exchange
                    status = "success"
                else:
                    raise PairingFailure("cancelled")
        except PairingFailure as error:
            status, remote = error.status, error.remote
        except TimeoutError:
            status = "expired"
        except (OSError, EOFError):
            status = "connection_failed"
        finally:
            exchange.cancel()
            cancellation.cancel()
            await asyncio.gather(exchange, cancellation, return_exceptions=True)
            session.code = None
            channel = session.channel
            if channel is not None:
                if status not in ("success", "incorrect_code") and not remote:
                    try:
                        channel.write(status)
                    except OSError:
                        pass
                channel.writer.close()
                channel.key = None
            if session.staged is not None:
                try:
                    await asyncio.to_thread(session.staged.unlink, missing_ok=True)
                except OSError:
                    # The next profile start also sweeps incomplete staging files.
                    pass
            del self.active[session.id]
            if session.visible and not self.manager.closing:
                session.phase = (
                    "unconfirmed"
                    if session.committed and status != "success"
                    else status
                )
                self.results.append(session.public())
            self.manager.notify()

    def phase(self, session, value):
        session.phase = value
        self.manager.notify()

    async def choose(self, session, phase):
        session.decision = asyncio.get_running_loop().create_future()
        self.phase(session, phase)
        disconnect = asyncio.create_task(session.channel.receive())
        try:
            await asyncio.wait(
                (session.decision, disconnect), return_when=asyncio.FIRST_COMPLETED
            )
            if disconnect.done():
                await disconnect
            return session.decision.result()
        finally:
            disconnect.cancel()
            await asyncio.gather(disconnect, return_exceptions=True)
            session.decision = None

    def act(self, session_id, action, code):
        session = self.active.get(session_id)
        if session is None or not session.visible:
            raise ValueError("This pairing session is no longer active.")
        if asyncio.get_running_loop().time() >= session.deadline:
            raise ValueError("This pairing session has expired.")
        if action == "cancel" and session.phase != "finalizing":
            session.cancelled.set()
            return
        if (
            session.decision is None
            or session.decision.done()
            or session.cancelled.is_set()
            or action
            not in {
                "request": ("accept", "decline"),
                "code": ("submit",) if session.role == "initiator" else (),
                "confirm": ("confirm", "decline"),
            }.get(session.phase, ())
        ):
            raise RuntimeError("This pairing action is unavailable.")
        session.decision.set_result(code if action == "submit" else action)

    def get_code(self, session_id):
        session = self.active.get(session_id)
        if (
            session is None
            or session.role != "receiver"
            or session.phase != "code"
            or session.code is None
            or session.cancelled.is_set()
            or asyncio.get_running_loop().time() >= session.deadline
        ):
            raise ValueError("This pairing code is no longer available.")
        return session.code

    def snapshot(self):
        return {
            "sessions": [
                session.public() for session in self.active.values() if session.visible
            ],
            "results": list(self.results),
            "listener_error": self.listener_error,
        }

    def local_identity(self):
        return self.manager.security.identity() | {
            "name": self.manager.settings["device_name"]
        }

    async def initiate(self, session, host):
        security = self.manager.security
        try:
            async with asyncio.timeout(HANDSHAKE_SECONDS):
                reader, writer = await asyncio.open_connection(
                    host, self.port, limit=MAX_FRAME
                )
                channel = session.channel = Channel(reader, writer, "initiator")
                local = await asyncio.to_thread(self.local_identity)
                offer = hello(local, session.id, session.fingerprint)
                await channel.send("hello", **offer)
                message = await channel.receive("hello")
                reply = await asyncio.to_thread(
                    validate_hello,
                    security,
                    message,
                    local["fingerprint"],
                    session.fingerprint,
                )
                peer = reply["identity"]
                binding = transcript(offer, reply)
                proof = await asyncio.to_thread(
                    sign_proof, security, "initiator", binding
                )
                await channel.send("proof", signature=proof)
                message = await channel.receive("proof")
                await asyncio.to_thread(
                    verify_proof,
                    security,
                    peer,
                    "receiver",
                    binding,
                    message.get("signature"),
                )
        except TimeoutError as error:
            raise PairingFailure("connection_failed") from error
        session.name = peer["name"]
        self.phase(session, "waiting")
        await channel.receive("accepted")
        for attempt in range(1, MAX_ATTEMPTS + 1):
            code = await self.choose(session, "code")
            self.phase(session, "verifying")
            try:
                if await client_attempt(
                    self.manager.bridge,
                    channel,
                    code,
                    attempt_context(binding, attempt),
                ):
                    break
            finally:
                del code
            session.incorrect = True
            session.remaining -= 1
        else:
            raise PairingFailure("incorrect_code")
        session.incorrect = False
        if await self.choose(session, "confirm") != "confirm":
            raise PairingFailure("rejected")
        self.phase(session, "waiting_confirmation")
        await channel.send("confirmed")
        await channel.receive("prepared")
        await self.finalize(session, peer)

    async def receive(self, session):
        channel = session.channel
        security = self.manager.security
        async with asyncio.timeout(HANDSHAKE_SECONDS):
            local = await asyncio.to_thread(self.local_identity)
            message = await channel.receive("hello", "identify")
            if message["type"] == "identify":
                await answer_identify(security, channel, local, message)
                return
            offer = await asyncio.to_thread(
                validate_hello, security, message, local["fingerprint"]
            )
            peer = offer["identity"]
            reply = hello(local, session.id, peer["fingerprint"])
            binding = transcript(offer, reply)
            await channel.send("hello", **reply)
            message = await channel.receive("proof")
            await asyncio.to_thread(
                verify_proof,
                security,
                peer,
                "initiator",
                binding,
                message.get("signature"),
            )
            try:
                self.require_unpaired(peer["fingerprint"])
            except ValueError as error:
                raise PairingFailure("rejected") from error
            except RuntimeError as error:
                raise PairingFailure("busy") from error
            session.fingerprint = peer["fingerprint"]
            proof = await asyncio.to_thread(sign_proof, security, "receiver", binding)
            await channel.send("proof", signature=proof)
        session.name = peer["name"]
        session.visible = True
        if await self.choose(session, "request") != "accept":
            raise PairingFailure("rejected")
        session.code = f"{secrets.randbelow(100_000_000):08d}"
        self.phase(session, "code")
        await channel.send("accepted")
        for attempt in range(1, MAX_ATTEMPTS + 1):
            message = await channel.receive("ke1")
            if await server_attempt(
                self.manager.bridge,
                channel,
                session.code,
                attempt_context(binding, attempt),
                message,
            ):
                break
            session.incorrect = True
            session.remaining -= 1
            self.manager.notify()
        else:
            raise PairingFailure("incorrect_code")
        session.code = None
        session.incorrect = False
        self.phase(session, "waiting_confirmation")
        await channel.receive("confirmed")
        if await self.choose(session, "confirm") != "confirm":
            raise PairingFailure("rejected")
        await self.finalize(session, peer)

    async def finalize(self, session, peer):
        self.phase(session, "finalizing")
        channel = session.channel
        await self.change_trust(session, "stage", peer)
        await channel.send("prepared")
        if session.role == "initiator":
            await channel.receive("committed")
            await self.change_trust(session, "activate")
            await channel.send("committed")
            await channel.receive("finished")
            await self.change_trust(session, "confirm")
            return

        await channel.receive("prepared")
        await self.change_trust(session, "activate")
        await channel.send("committed")
        try:
            await channel.receive("committed")
        except PairingFailure as error:
            if error.remote and error.status == "storage_failed":
                await self.change_trust(session, "rollback")
            raise
        await channel.send("finished")
        await self.change_trust(session, "confirm")

    async def change_trust(self, session, action, peer=None):
        manager = self.manager
        async with manager.lock:
            if manager.closing or session.cancelled.is_set():
                raise PairingFailure("cancelled")
            if asyncio.get_running_loop().time() >= session.deadline:
                raise PairingFailure("expired")

            async def write():
                security = manager.security
                if action == "stage":
                    # Recheck certificate validity at the point of user approval.
                    validated = await asyncio.to_thread(
                        security.validate_peer,
                        peer["name"],
                        peer["fingerprint"],
                        peer["certificate_pem"],
                        peer["ca_pem"],
                    )
                    session.staged = await asyncio.to_thread(
                        security.stage_peer, validated, session.id
                    )
                    return
                if action == "activate":
                    await asyncio.to_thread(
                        security.activate_peer, session.staged, session.fingerprint
                    )
                    session.staged = None
                    session.committed = True
                    await manager.profiles.paired(session.fingerprint, session.name)
                elif action == "confirm":
                    await asyncio.to_thread(security.confirm_peer, session.fingerprint)
                else:
                    await asyncio.to_thread(security.remove_peer, session.fingerprint)
                    await manager.profiles.forget(session.fingerprint)
                    session.committed = False
                manager.trust_revision += 1
                manager.notify()

            try:
                await manager._finish_operation(write())
            except (OSError, ValueError) as error:
                raise PairingFailure("storage_failed") from error

    def committing(self, fingerprint):
        return any(
            session.fingerprint == fingerprint and session.phase == "finalizing"
            for session in self.active.values()
        )
