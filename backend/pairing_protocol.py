import asyncio
import hashlib
import hmac
import json
import re
import secrets
from contextlib import asynccontextmanager

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

VERSION = 1
DOMAIN = b"ONYX-LAN-Pairing/1"
MAX_FRAME = 8192
KE1_SIZE, KE2_SIZE, KE3_SIZE = 96, 320, 64
ERRORS = {
    "busy",
    "rejected",
    "expired",
    "cancelled",
    "verification_failed",
    "storage_failed",
    "connection_failed",
}


class PairingFailure(Exception):
    def __init__(self, status, *, remote=False):
        super().__init__(status)
        self.status = status
        self.remote = remote


def canonical(value):
    return json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=True
    ).encode()


def from_hex(value, size):
    if (
        not isinstance(value, str)
        or re.fullmatch(rf"[0-9a-f]{{{size * 2}}}", value) is None
    ):
        raise PairingFailure("verification_failed")
    return bytes.fromhex(value)


def validate_name(name):
    return isinstance(name, str) and re.fullmatch(r"[a-zA-Z0-9._-]{1,64}", name) is not None


def validate_hello(security, message, target, expected_peer=None):
    if type(message.get("version")) is not int or message["version"] != VERSION:
        raise PairingFailure("verification_failed")
    if message.get("target") != target:
        raise PairingFailure("verification_failed")
    nonce = from_hex(message.get("nonce"), 16).hex()
    identity = message.get("identity")
    if not isinstance(identity, dict):
        raise PairingFailure("verification_failed")
    name = identity.get("name")
    if not validate_name(name):
        raise PairingFailure("verification_failed")
    fingerprint = from_hex(identity.get("fingerprint"), 32).hex()
    if expected_peer is not None and not secrets.compare_digest(
        fingerprint, expected_peer
    ):
        raise PairingFailure("verification_failed")
    certificate, ca = identity.get("certificate_pem"), identity.get("ca_pem")
    if not isinstance(certificate, str) or not isinstance(ca, str):
        raise PairingFailure("verification_failed")
    try:
        peer = security.validate_peer(name, fingerprint, certificate, ca)
    except ValueError as error:
        raise PairingFailure("verification_failed") from error
    return hello(peer, nonce, target)


def hello(identity, nonce, target):
    return {"version": VERSION, "identity": identity, "nonce": nonce, "target": target}


def transcript(initiator, receiver):
    return hashlib.sha256(DOMAIN + canonical([initiator, receiver])).digest()


def attempt_context(binding, attempt):
    return hashlib.sha256(
        DOMAIN + b"\x00pake\x00" + binding + bytes([attempt])
    ).digest()


def proof_input(role, binding):
    return (
        DOMAIN + b"\x00certificate proof\x00" + role.encode("ascii") + b"\x00" + binding
    )


def sign_proof(security, role, binding):
    key = serialization.load_pem_private_key(
        security.key_path.read_bytes(), password=None
    )
    return key.sign(proof_input(role, binding), ec.ECDSA(hashes.SHA256())).hex()


def verify_proof(security, identity, role, binding, signature):
    if (
        not isinstance(signature, str)
        or re.fullmatch(r"[a-f0-9]{16,144}", signature) is None
    ):
        raise PairingFailure("verification_failed")
    key = security.load_certificate(identity["certificate_pem"]).public_key()
    if not isinstance(key, ec.EllipticCurvePublicKey) or not isinstance(
        key.curve, ec.SECP256R1
    ):
        raise PairingFailure("verification_failed")
    try:
        key.verify(
            bytes.fromhex(signature),
            proof_input(role, binding),
            ec.ECDSA(hashes.SHA256()),
        )
    except (ValueError, InvalidSignature) as error:
        raise PairingFailure("verification_failed") from error


class Channel:
    def __init__(self, reader, writer, role):
        self.reader = reader
        self.writer = writer
        self.role = role
        self.remote_role = "receiver" if role == "initiator" else "initiator"
        self.key = None
        self.context = None

    def authenticate(self, key, context):
        self.key = key
        self.context = context

    def tag(self, role, message):
        return hmac.digest(
            self.key,
            DOMAIN + b"\x00control\x00" + self.context + canonical([role, message]),
            "sha256",
        ).hex()

    def write(self, kind, **fields):
        message = {"type": kind, **fields}
        if self.key is not None:
            message["mac"] = self.tag(self.role, message)
        self.writer.write(canonical(message) + b"\n")

    async def send(self, kind, **fields):
        self.write(kind, **fields)
        await self.writer.drain()

    async def receive(self, *expected):
        try:
            line = await self.reader.readuntil(b"\n")
            if len(line) > MAX_FRAME:
                raise ValueError("Oversized pairing frame")
            message = json.loads(line.decode("ascii"))
        except (ValueError, RecursionError, asyncio.LimitOverrunError) as error:
            raise PairingFailure("verification_failed") from error
        if not isinstance(message, dict) or not isinstance(message.get("type"), str):
            raise PairingFailure("verification_failed")
        if self.key is not None:
            tag = from_hex(message.pop("mac", None), 32).hex()
            if not secrets.compare_digest(tag, self.tag(self.remote_role, message)):
                raise PairingFailure("verification_failed")
        kind = message["type"]
        if kind in ERRORS:
            raise PairingFailure(kind, remote=True)
        if kind not in expected:
            raise PairingFailure("verification_failed")
        return message


def identity_binding(nonce, identity):
    return hashlib.sha256(
        DOMAIN + b"\x00identify\x00" + canonical([nonce, identity])
    ).digest()


async def answer_identify(security, channel, identity, message):
    """Tell a device that knows only this address who this one is.

    The answer is public, like an announcement, but signed for this request. It starts no
    pairing and establishes no trust.
    """
    nonce = from_hex(message.get("nonce"), 16).hex()
    proof = await asyncio.to_thread(
        sign_proof, security, "identify", identity_binding(nonce, identity)
    )
    await channel.send("identity", identity=identity, signature=proof)


async def identify(security, host, port):
    """Ask the pairing service at an address for the verified identity of its device.

    Older versions answer with an error, because they need to know the identity first.
    """
    reader, writer = await asyncio.open_connection(host, port, limit=MAX_FRAME)
    try:
        channel = Channel(reader, writer, "initiator")
        nonce = secrets.token_hex(16)
        await channel.send("identify", version=VERSION, nonce=nonce)
        message = await channel.receive("identity")
        identity = message.get("identity")
        if not isinstance(identity, dict) or not validate_name(identity.get("name")):
            raise PairingFailure("verification_failed")
        fingerprint = from_hex(identity.get("fingerprint"), 32).hex()
        try:
            certificate = security.load_certificate(identity.get("certificate_pem") or "")
        except (AttributeError, ValueError) as error:
            raise PairingFailure("verification_failed") from error
        if security.fingerprint(certificate) != fingerprint:
            raise PairingFailure("verification_failed")
        await asyncio.to_thread(
            verify_proof, security, identity, "identify",
            identity_binding(nonce, identity), message.get("signature"),
        )
        return identity
    finally:
        writer.close()


@asynccontextmanager
async def pake_worker(bridge, role, code, context):
    # A private pipe carries the code and session key. Neither enters argv,
    # the process environment, normal engine event handling, or the LAN.
    launch = asyncio.create_task(bridge.start(["pair-pake", role]))
    process = None
    try:
        try:
            process = await asyncio.shield(launch)
        except asyncio.CancelledError:
            process = await launch
            raise
        process.stdin.write(code.encode("ascii") + context)
        await process.stdin.drain()
        del code
        yield process
    finally:
        if process is not None:
            process.stdin.close()
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
            await process.wait()


async def write_worker(process, message):
    process.stdin.write(len(message).to_bytes(2, "big") + message)
    await process.stdin.drain()


async def read_worker(process, size, *, allow_failure=False):
    length = int.from_bytes(await process.stdout.readexactly(2), "big")
    if length == 0 and allow_failure:
        return None
    if length != size:
        raise PairingFailure("verification_failed")
    return await process.stdout.readexactly(length)


async def client_attempt(bridge, channel, code, context):
    async with pake_worker(bridge, "client", code, context) as process:
        ke1 = await read_worker(process, KE1_SIZE)
        await channel.send("ke1", data=ke1.hex())
        response = await channel.receive("ke2")
        await write_worker(process, from_hex(response.get("data"), KE2_SIZE))
        ke3 = await read_worker(process, KE3_SIZE, allow_failure=True)
        if ke3 is None:
            await channel.send("retry")
            await channel.receive("incorrect")
            return False
        key = await read_worker(process, 64)
        await channel.send("ke3", data=ke3.hex())
        channel.authenticate(key, context)
        await channel.receive("verified")
        return True


async def server_attempt(bridge, channel, code, context, request):
    ke1 = from_hex(request.get("data"), KE1_SIZE)
    async with pake_worker(bridge, "server", code, context) as process:
        await write_worker(process, ke1)
        ke2 = await read_worker(process, KE2_SIZE)
        await channel.send("ke2", data=ke2.hex())
        response = await channel.receive("ke3", "retry")
        if response["type"] == "retry":
            await channel.send("incorrect")
            return False
        await write_worker(process, from_hex(response.get("data"), KE3_SIZE))
        key = await read_worker(process, 64, allow_failure=True)
        if key is None:
            # A client that supplied a KE3 but failed confirmation must
            # reconnect for a new session and a new code.
            raise PairingFailure("verification_failed")
        channel.authenticate(key, context)
        await channel.send("verified")
        return True
