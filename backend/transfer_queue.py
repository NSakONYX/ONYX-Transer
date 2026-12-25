import asyncio
import logging
import sqlite3
from datetime import UTC, datetime, timedelta
from pathlib import Path
from uuid import uuid4

from .config import validate_address

logger = logging.getLogger(__name__)
QUEUE_LIMIT = 256
STORAGE_RETRY_SECONDS = 5
# A device can disappear moments before its next transfer starts.
CONNECTION_ATTEMPTS = 3
# A receiver without a free slot is asked again after this time.
BUSY_DELAY = timedelta(seconds=15)
SAVED_FIELDS = (
    "id",
    "state",
    "kind",
    "address",
    "peer_id",
    "peer_name",
    "paths",
    "resume_key",
    "filename",
    "file_count",
    "created_at",
)
SHOWN_FIELDS = (*(field for field in SAVED_FIELDS if field != "paths"), "waiting")


class TransferQueue:
    """Start outgoing transfers in their order, as far as the session limit allows.

    A task leaves the queue before its engine starts and never returns on its own once
    a connection was made. Its outcome would otherwise be ambiguous. Changes to `tasks`
    need the manager's lock.
    """

    def __init__(self, manager):
        self.manager = manager
        # Queued tasks in their order. Paused ones wait until the user resumes them.
        self.tasks = []
        # Tasks of the current engine processes by job ID.
        self.running = {}
        # Tasks that an engine process has left for later.
        self.returned = []
        # Devices that refused a connection must announce themselves after this time.
        self.holds = {}
        self.changed = asyncio.Event()
        self.worker = None

    async def start(self):
        for task in await asyncio.to_thread(self.manager.database.load_queue):
            self.tasks.append(task | {"waiting": None})
        self.worker = asyncio.create_task(self.run())

    async def close(self):
        """Keep what the last engine processes have left. They must have ended."""
        self.wake()
        if self.worker is not None:
            await self.worker
        try:
            await self.take_returned()
        except (sqlite3.Error, OSError):
            logger.exception("Failed to save the transfer queue")

    def wake(self):
        self.changed.set()

    async def run(self):
        while not self.manager.closing:
            self.changed.clear()
            delay = None
            try:
                async with self.manager.lock:
                    if not self.manager.closing:
                        await self.advance()
            except (sqlite3.Error, OSError):
                logger.exception("Failed to save the transfer queue")
                delay = STORAGE_RETRY_SECONDS
            try:
                async with asyncio.timeout(delay):
                    await self.changed.wait()
            except TimeoutError:
                pass

    async def advance(self):
        """Start every task that can start now, and note what the others wait for."""
        await self.take_returned()
        before = [task["waiting"] for task in self.tasks]
        for task in [task for task in self.tasks if task["state"] == "queued"]:
            address = self.find_address(task)
            if address is None:
                task["waiting"] = "device"
                continue
            if self.manager.available_sessions() < 1:
                task["waiting"] = "session"
                continue
            # After a crash the user decides whether to send it again.
            await self.save([other for other in self.tasks if other is not task])
            try:
                await self.launch(task | {"address": address, "waited": True})
            except (OSError, RuntimeError, ValueError) as error:
                logger.warning("Unable to start a queued transfer", exc_info=True)
                self.manager.record_unstarted(task, str(error))
        if before != [task["waiting"] for task in self.tasks]:
            self.manager.notify()

    async def take_returned(self):
        """A task that could not reach its device keeps its place at the front."""
        if returned := list(self.returned):
            await self.save(returned + self.tasks)
            del self.returned[:len(returned)]

    async def save(self, tasks):
        await asyncio.to_thread(self.manager.database.save_queue, [
            {field: task[field] for field in SAVED_FIELDS} for task in tasks
        ])
        self.tasks = tasks
        self.manager.notify()

    def find_address(self, task):
        """Return the current address of a device, or nothing while it is away."""
        addresses = []
        for device in self.manager.get_devices():
            if (
                device["peer_id"] == task["peer_id"]
                and device["receiver_available"]
                and device["last_seen"] > self.holds.get(task["peer_id"], "")
            ):
                try:
                    addresses.append(validate_address(device["address"]))
                except ValueError:
                    continue
        if task["address"] in addresses:
            return task["address"]
        if addresses:
            return addresses[0]
        # Without automatic discovery nothing announces that the device is back.
        return None if self.manager.settings["automatic_discovery"] else task["address"]

    @staticmethod
    def new_task(kind, address, peer, paths, **details):
        names = sorted(Path(path).name for path in paths)
        label = names[0] if len(names) == 1 else f"{names[0]} and {len(names) - 1} more"
        return {
            "id": uuid4().hex,
            "state": "queued",
            "kind": kind,
            "address": address,
            "peer_id": peer["fingerprint"],
            "peer_name": peer.get("name"),
            "paths": paths,
            "resume_key": None,
            "filename": label,
            "file_count": len(paths) if len(paths) > 1 else None,
            "created_at": datetime.now(UTC).isoformat(),
            "waiting": None,
        } | details

    async def add(self, tasks):
        """Start new tasks at once where possible, and queue the others.

        A task that starts at once reports its failure to the caller, like the whole
        selection. Nothing of it stays in the queue then.
        """
        if self.manager.closing:
            raise RuntimeError("Engine manager is shutting down")
        # Nobody may overtake tasks that only wait for a free session.
        overtaking = any(
            task["state"] == "queued" and task["waiting"] != "device" for task in self.tasks
        )
        free = 0 if overtaking else max(self.manager.available_sessions(), 0)
        later = tasks[free:]
        if len(self.tasks) + len(later) > QUEUE_LIMIT:
            raise RuntimeError("The transfer queue is full.")
        started = []
        try:
            for task in tasks[:free]:
                started.append(await self.launch(task))
            if later:
                for task in later:
                    task["waiting"] = "session"
                await self.save(self.tasks + later)
        except Exception:
            # Do not send only a part of the selection.
            await asyncio.gather(*(self.manager.stop_job(job_id) for job_id in started))
            raise
        self.wake()
        return [task["id"] for task in tasks]

    async def launch(self, task):
        command = {
            "files": ["client", task["address"], *task["paths"]],
            "folder": ["client-folder", task["address"], *task["paths"]],
            "resume": ["resume", task["address"], task["resume_key"]],
        }[task["kind"]]
        self.running[task["id"]] = task | {"sent": set()}
        try:
            return await self.manager._start_job(
                "send", command, task["peer_id"], task=task
            )
        except BaseException:
            del self.running[task["id"]]
            raise

    def file_sent(self, job_id, filename):
        if job_id in self.running:
            self.running[job_id]["sent"].add(filename)

    def session_paused(self, job_id, transfer):
        """Keep the files that a paused session has not started."""
        task = self.running.get(job_id)
        if task is None or task["kind"] != "files":
            return
        started = task["sent"] | ({transfer["filename"]} if transfer else set())
        paths = [path for path in task["paths"] if Path(path).name not in started]
        if paths:
            peer = {"fingerprint": task["peer_id"], "name": task["peer_name"]}
            self.returned.append(self.new_task(
                "files", task["address"], peer, paths, state="paused",
                resume_key=transfer["resume_key"] if transfer else None,
            ))

    def finished(self, job):
        """Return whether the task of a finished job waits for its device again."""
        self.wake()
        task = self.running.pop(job["id"], None)
        reason = job.get("unreachable")
        if (
            task is None
            or reason is None
            or not task.get("waited")
            or job["stop_requested"]
            or job.get("cancelled")
            or not self.manager.settings["automatic_discovery"]
        ):
            return False
        until = datetime.now(UTC)
        attempts = task.get("attempts", 0)
        if reason == "busy":
            until += BUSY_DELAY
        else:
            attempts += 1
        # The other tasks for this device would only fail as well.
        self.holds[task["peer_id"]] = until.isoformat()
        if attempts >= CONNECTION_ATTEMPTS:
            return False
        self.returned.append(task | {"attempts": attempts, "waiting": "device"})
        return True

    def find(self, task_id):
        task = next((task for task in self.tasks if task["id"] == task_id), None)
        if task is None:
            raise LookupError("The transfer is no longer in the queue")
        return task

    def resumes(self, key):
        return any(task["kind"] == "resume" and task["resume_key"] == key for task in self.tasks)

    def rest_of(self, key):
        """The unsent files that were paused together with a transfer."""
        return [
            task for task in self.tasks
            if task["state"] == "paused" and task["resume_key"] == key
        ]

    async def release(self, tasks):
        """Put paused tasks at the end of the queue."""
        released = [task | {"state": "queued", "waiting": None} for task in tasks]
        await self.save([task for task in self.tasks if task not in tasks] + released)
        self.wake()

    async def remove(self, tasks):
        await self.save([task for task in self.tasks if task not in tasks])
        self.wake()

    def snapshot(self):
        items = []
        position = 0
        for task in self.returned + self.tasks:
            queued = task["state"] == "queued"
            position += queued
            items.append(
                {field: task[field] for field in SHOWN_FIELDS}
                | {"position": position if queued else None}
            )
        return items
