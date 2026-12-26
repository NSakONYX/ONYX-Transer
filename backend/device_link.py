"""ONYX Link: check the connection to a paired device and how fast this computer is.

The engine does all measurements. A speed test needs the consent of the other device, and
this module answers when another device asks for one. Results stay on this computer.
"""

import asyncio
import logging
import sqlite3
from copy import deepcopy
from datetime import UTC, datetime, timedelta

from .engine_tasks import EngineTask

logger = logging.getLogger(__name__)
ASK_SECONDS = 45
TRANSFER_ACTIVE = "A transfer is active. Run the speed test when it has finished."
LOCAL_TEST_ACTIVE = "The test of this computer is still running. Run the speed test after it."


def now():
    return datetime.now(UTC).isoformat()


class DeviceLink:
    def __init__(self, manager):
        self.manager = manager
        # The last result of every device by fingerprint.
        self.results = {}
        # The check that is running: its device, engine task and latest report.
        self.current = None
        self.local = None
        self.local_task = None
        # Devices that wait for an answer, by engine job and request.
        self.requests = {}
        # Speed tests that other devices run with this one.
        self.serving = {}

    async def load(self):
        try:
            self.results = await asyncio.to_thread(self.manager.database.load_link_results)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read connection checks")

    def transferring(self):
        """Whether files are on their way in either direction."""
        manager = self.manager
        return bool(manager.sessions) or any(
            manager.jobs[job_id]["kind"] == "send" for job_id in manager.processes
        )

    async def start(self, peer_id, test):
        manager = self.manager
        async with manager.lock:
            if manager.closing:
                raise RuntimeError("ONYX Transfer is closing.")
            await asyncio.to_thread(manager.security.get_peer, peer_id)
            if self.current is not None:
                raise RuntimeError("Another connection check is still running.")
            if test and self.transferring():
                raise RuntimeError(TRANSFER_ACTIVE)
            if test and self.local_task is not None:
                raise RuntimeError(LOCAL_TEST_ACTIVE)
            address = manager.known_address(peer_id)
            if address is None:
                raise ValueError(
                    "No address is known for this device. Use Connect by IP in Devices first."
                )
            environment = await asyncio.to_thread(manager.link_environment, peer_id)
            current = {
                "peer_id": peer_id,
                "test": test,
                "started_at": now(),
                "report": None,
            }
            self.current = current

            async def handle(event):
                if event.get("event") == "link_report":
                    current["report"] = event["report"]
                    manager.notify()

            task = EngineTask(
                manager.bridge, ["link", address, "test" if test else "check"], environment, handle
            )
            current["task"] = task
        manager.notify()
        task.task.add_done_callback(lambda _: self.finish(current))

    def finish(self, current):
        task = current["task"]
        report = current["report"] or {"stage": "finished", "address": None}
        if report["stage"] != "finished" or not report.get("remote") and not report.get("problem"):
            code = "cancelled" if task.cancelled else "connection"
            message = "The check was cancelled." if task.cancelled else (
                task.error or "The check ended unexpectedly."
            )
            report = report | {"stage": "finished", "problem": {"code": code, "message": message}}
        self.current = None
        peer_id = current["peer_id"]
        if peer_id in self.manager.profiles.names:
            previous = self.results.get(peer_id, {})
            result = {
                "peer_id": peer_id,
                "checked_at": now(),
                "report": report,
                # A failed or shorter check does not replace the last speeds.
                "speed": previous.get("speed"),
                "last_contact": previous.get("last_contact"),
            }
            if report.get("remote"):
                result["last_contact"] = result["checked_at"]
            if report.get("download"):
                result["speed"] = {
                    "tested_at": result["checked_at"],
                    "latency": report["latency"],
                    "upload": report["upload"],
                    "download": report["download"],
                }
            self.results[peer_id] = result
            if not self.manager.closing:
                self.manager.background(self.save(result))
        self.manager.notify()

    async def save(self, result):
        try:
            await asyncio.to_thread(self.manager.database.save_link_result, deepcopy(result))
        except (sqlite3.Error, OSError):
            logger.exception("Failed to save a connection check")

    async def cancel(self, peer_id=None):
        current = self.current
        if current is not None and peer_id in (None, current["peer_id"]):
            await current["task"].cancel()

    async def start_local(self):
        """Measure the storage of the receive folder and the hashing speed."""
        manager = self.manager
        async with manager.lock:
            if manager.closing:
                raise RuntimeError("ONYX Transfer is closing.")
            if self.local_task is not None:
                raise RuntimeError("Another test of this computer is still running.")
            if self.transferring() or self.current is not None and self.current["test"]:
                raise RuntimeError("Something else is active. Run the test when it has finished.")
            self.local = local = {
                "active": True, "report": None, "error": None, "finished_at": None
            }

            async def handle(event):
                if event.get("event") == "local_test":
                    local["report"] = event["report"]
                    manager.notify()

            task = EngineTask(
                manager.bridge, ["local-test", manager.settings["receive_directory"]], None, handle
            )
            self.local_task = task

        def finish(_):
            self.local_task = None
            finished = (local["report"] or {}).get("stage") == "finished"
            local.update(active=False, finished_at=now())
            if not finished:
                local["error"] = "The test was cancelled." if task.cancelled else (
                    task.error or "The test ended unexpectedly."
                )
            manager.notify()

        task.task.add_done_callback(finish)
        manager.notify()

    async def cancel_local(self):
        if self.local_task is not None:
            await self.local_task.cancel()

    async def requested(self, job_id, event):
        """Another device asks for a speed test."""
        manager = self.manager
        process = manager.processes.get(job_id)
        if process is None:
            return
        peer_id = event["peer_id"]
        permission = manager.profiles.get(peer_id)["link_tests"]
        try:
            peer = await asyncio.to_thread(manager.security.get_peer, peer_id)
            unconfirmed = bool(peer.get("pairing_unconfirmed"))
        except (ValueError, OSError):
            unconfirmed = True
        if unconfirmed or permission == "never":
            await self.answer(process, event["request_id"], False)
        elif self.transferring() or self.current is not None or self.local_task is not None:
            await self.answer(process, event["request_id"], False, busy=True)
        elif permission == "always":
            await self.answer(process, event["request_id"], True)
        else:
            key = f"{job_id}:{event['request_id']}"
            self.requests[key] = {
                "id": key,
                "peer_id": peer_id,
                "seconds": event["seconds"],
                "max_bytes": event["max_bytes"],
                "expires_at": (
                    datetime.now(UTC) + timedelta(seconds=ASK_SECONDS)
                ).isoformat(),
            }
        manager.notify()

    async def answer(self, process, request_id, accept, busy=False):
        try:
            await self.manager.bridge.send_decision(process, request_id, accept, busy=busy)
        except (OSError, RuntimeError):
            logger.warning("Unable to answer a connection test", exc_info=True)

    async def decide(self, key, accept):
        request = self.requests.pop(key, None)
        job_id, _, request_id = key.partition(":")
        process = self.manager.processes.get(job_id)
        if request is None or process is None:
            raise LookupError("The other device no longer waits for an answer.")
        self.manager.notify()
        busy = accept and self.transferring()
        await self.manager.bridge.send_decision(
            process, int(request_id), accept and not busy, busy=busy
        )
        if busy:
            raise RuntimeError(TRANSFER_ACTIVE)

    def closed(self, key):
        self.requests.pop(key, None)

    def served(self, job_id, event):
        key = f"{job_id}:{event['session_id']}"
        if event["active"]:
            self.serving[key] = {"id": key, "peer_id": event["peer_id"]}
        else:
            self.serving.pop(key, None)

    async def stop_serving(self):
        for key in list(self.serving):
            job_id, _, session_id = key.partition(":")
            if process := self.manager.processes.get(job_id):
                await self.manager.bridge.cancel_session(process, int(session_id))

    def job_ended(self, job_id):
        for entries in (self.requests, self.serving):
            for key in [key for key in entries if key.startswith(f"{job_id}:")]:
                del entries[key]

    async def forget(self, peer_id):
        """Results must not outlive the trust in a device."""
        await self.cancel(peer_id)
        self.results.pop(peer_id, None)

    async def close(self):
        await self.cancel()
        await self.cancel_local()

    def snapshot(self):
        current = self.current
        return {
            "current": current and {
                key: deepcopy(current[key]) for key in ("peer_id", "test", "started_at", "report")
            },
            "results": deepcopy(list(self.results.values())),
            "requests": deepcopy(list(self.requests.values())),
            "serving": deepcopy(list(self.serving.values())),
            "local": deepcopy(self.local),
        }
