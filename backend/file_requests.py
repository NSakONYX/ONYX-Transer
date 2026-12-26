"""Ask a paired device for files, and answer when another one asks.

A request only carries a text. It cannot name files of the other device, and nothing is
sent before the person there has chosen something. The files then arrive as an ordinary
transfer with the usual approval.
"""

import asyncio
import json
import logging
import sqlite3
from copy import deepcopy
from datetime import UTC, datetime, timedelta
from uuid import uuid4

from .engine_tasks import EngineTask

logger = logging.getLogger(__name__)
VALID_SECONDS = 24 * 60 * 60
MAX_OPEN = 5
# A closed request stays known, so that nobody can deliver it a second time.
KEPT = timedelta(days=2)
MAX_KEPT = 200
OPEN = ("sending", "waiting", "pending")
ANSWERS = {
    "refused": "The other device did not take the request.",
    "too_many": "The other device has too many open requests from this one. Try again later.",
    "unavailable": "ONYX Transfer did not answer on the other device.",
    "unsupported": (
        "The other device cannot receive requests. Update ONYX Transfer there."
    ),
}


class FileRequests:
    def __init__(self, manager):
        self.manager = manager
        # By direction and ID, because another device chooses its own IDs.
        self.requests = {}
        self.timer = None
        self.tasks = set()

    async def load(self):
        try:
            saved = await asyncio.to_thread(self.manager.database.load_file_requests)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read file requests")
            return
        known = self.manager.profiles.names
        for request in saved:
            if request["peer_id"] not in known:
                continue
            if request["status"] == "sending":
                request.update(
                    status="failed", error="ONYX Transfer closed before the request was sent."
                )
            self.requests[request["direction"], request["id"]] = request
        await self.review()

    async def save(self):
        """Save all requests, and forget the ones that nobody can repeat any more."""
        limit = datetime.now(UTC) - KEPT
        old = len(self.requests) - MAX_KEPT
        # One device must not displace the open requests of another one.
        self.requests = {
            key: request for number, (key, request) in enumerate(self.requests.items())
            if request["status"] in OPEN
            or number >= old and datetime.fromisoformat(request["expires_at"]) > limit
        }
        self.manager.notify()
        try:
            await asyncio.to_thread(
                self.manager.database.save_file_requests, deepcopy(list(self.requests.values()))
            )
        except (sqlite3.Error, OSError):
            logger.exception("Failed to save file requests")

    async def review(self):
        """Close expired requests and wake up again for the next one."""
        if self.timer is not None:
            self.timer.cancel()
            self.timer = None
        now = datetime.now(UTC)
        pending = []
        for request in self.requests.values():
            if request["status"] not in ("waiting", "pending"):
                continue
            left = (datetime.fromisoformat(request["expires_at"]) - now).total_seconds()
            if left <= 0:
                request["status"] = "expired"
            else:
                pending.append(left)
        await self.save()
        if pending and not self.manager.closing:
            loop = asyncio.get_running_loop()
            self.timer = loop.call_later(
                min(pending) + 1, lambda: self.manager.background(self.review())
            )

    def find(self, direction, request_id, *states):
        request = self.requests.get((direction, request_id))
        if request is None or request["status"] not in states:
            raise LookupError("This request is no longer open.")
        return request

    def new(self, request_id, direction, peer_id, text, seconds):
        now = datetime.now(UTC)
        request = {
            "id": request_id,
            "direction": direction,
            "peer_id": peer_id,
            "text": text,
            "created_at": now.isoformat(),
            "expires_at": (now + timedelta(seconds=seconds)).isoformat(),
            "status": "sending" if direction == "outgoing" else "pending",
            "error": None,
            "hidden": False,
        }
        self.requests[direction, request_id] = request
        return request

    async def create(self, peer_id, text):
        manager = self.manager
        async with manager.lock:
            if manager.closing:
                raise RuntimeError("ONYX Transfer is closing.")
            peer = await asyncio.to_thread(manager.security.get_peer, peer_id)
            if peer.get("pairing_unconfirmed"):
                raise RuntimeError("Confirm the pairing of this device first.")
            if not manager.settings["incoming_transfers"]:
                raise RuntimeError("Turn on incoming transfers first, so that files can arrive.")
            active = [
                request for request in self.requests.values()
                if request["direction"] == "outgoing" and request["peer_id"] == peer_id
                and request["status"] in OPEN
            ]
            if len(active) >= MAX_OPEN:
                raise RuntimeError(
                    f"There are already {MAX_OPEN} open requests to this device."
                )
            if manager.known_address(peer_id) is None:
                raise ValueError(
                    "No address is known for this device. Use Connect by IP in Devices first."
                )
            request = self.new(uuid4().hex, "outgoing", peer_id, text, VALID_SECONDS)
            await self.save()
        self.follow(self.deliver(request))
        return request["id"]

    def follow(self, operation):
        task = asyncio.get_running_loop().create_task(operation)
        self.tasks.add(task)
        task.add_done_callback(self.tasks.discard)

    async def deliver(self, request):
        status, error = await self.send(request, {
            "kind": "request", "id": request["id"], "text": request["text"],
            "valid_seconds": VALID_SECONDS,
        })
        if request["status"] != "sending":
            # It was cancelled in the meantime.
            if status == "delivered" and request["status"] == "cancelled":
                await self.send(request, {"kind": "cancel", "id": request["id"]})
            return
        if status == "delivered":
            request["status"] = "waiting"
        else:
            request.update(status="failed", error=ANSWERS.get(status) or error)
        await self.review()

    async def send(self, request, message):
        """Return what the other device answered, or an error."""
        manager = self.manager
        peer_id = request["peer_id"]
        address = manager.known_address(peer_id)
        if address is None:
            return None, "No address is known for this device."
        answer = {}

        async def handle(event):
            if event.get("event") == "file_request_answer":
                answer["status"] = event["status"]

        try:
            environment = await asyncio.to_thread(manager.link_environment, peer_id)
        except (ValueError, OSError) as error:
            return None, str(error)
        task = EngineTask(
            manager.bridge, ["file-request", address, json.dumps(message)], environment, handle
        )
        await task.task
        return answer.get("status"), task.error or "The request could not be delivered."

    async def cancel(self, request_id):
        """Take back a request of this device."""
        request = self.find("outgoing", request_id, "sending", "waiting")
        delivered = request["status"] == "waiting"
        request["status"] = "cancelled"
        await self.save()
        if delivered:
            self.follow(self.send(request, {"kind": "cancel", "id": request_id}))

    async def decline(self, request_id):
        request = self.find("incoming", request_id, "pending")
        request["status"] = "declined"
        await self.save()
        self.follow(self.send(request, {"kind": "decline", "id": request_id}))

    async def fulfil(self, request_id, send):
        """Send what the user has chosen for a request."""
        request = self.find("incoming", request_id, "pending")
        if datetime.fromisoformat(request["expires_at"]) <= datetime.now(UTC):
            raise LookupError("This request is no longer open.")
        # A second click must not send the files twice.
        request["status"] = "accepted"
        try:
            result = await send(request["peer_id"])
        except BaseException:
            request["status"] = "pending"
            raise
        await self.save()
        self.follow(self.send(request, {"kind": "accept", "id": request_id}))
        return result

    async def dismiss(self, direction, request_id):
        request = self.requests.get((direction, request_id))
        if request is None or request["status"] in OPEN:
            raise LookupError("This request cannot be removed.")
        request["hidden"] = True
        await self.save()

    async def received(self, job_id, event):
        """Decide about a message of another device, which waits only for a moment."""
        manager = self.manager
        process = manager.processes.get(job_id)
        if process is None:
            return
        accept, busy = await self.apply(event["peer_id"], event["message"])
        try:
            await manager.bridge.send_decision(process, event["request_id"], accept, busy=busy)
        except (OSError, RuntimeError):
            logger.warning("Unable to answer a file request", exc_info=True)

    async def apply(self, peer_id, message):
        """Return whether a message was taken, and whether there were too many."""
        request_id = message["id"]
        if message["kind"] == "request":
            try:
                peer = await asyncio.to_thread(self.manager.security.get_peer, peer_id)
            except (ValueError, OSError):
                return False, False
            if peer.get("pairing_unconfirmed") or ("incoming", request_id) in self.requests:
                return False, False
            active = sum(
                request["direction"] == "incoming" and request["peer_id"] == peer_id
                and request["status"] == "pending" for request in self.requests.values()
            )
            if active >= MAX_OPEN:
                return False, True
            seconds = min(message["valid_seconds"], VALID_SECONDS)
            self.new(request_id, "incoming", peer_id, message["text"], seconds)
            await self.review()
            return True, False
        direction, before, after = {
            "cancel": ("incoming", ("pending",), "withdrawn"),
            "decline": ("outgoing", ("sending", "waiting"), "declined"),
            "accept": ("outgoing", ("sending", "waiting"), "accepted"),
        }[message["kind"]]
        request = self.requests.get((direction, request_id))
        # Only the device that is part of a request can change it.
        if request is None or request["peer_id"] != peer_id or request["status"] not in before:
            return False, False
        request["status"] = after
        await self.review()
        return True, False

    async def forget(self, peer_id):
        self.requests = {
            key: request for key, request in self.requests.items()
            if request["peer_id"] != peer_id
        }
        await self.save()

    async def close(self):
        if self.timer is not None:
            self.timer.cancel()
        if self.tasks:
            _, late = await asyncio.wait(self.tasks, timeout=3)
            for task in late:
                task.cancel()
            await asyncio.gather(*late, return_exceptions=True)

    def snapshot(self):
        return [
            {key: value for key, value in request.items() if key != "hidden"}
            for request in self.requests.values() if not request["hidden"]
        ]
