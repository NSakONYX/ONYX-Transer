import asyncio
import json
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
# A device that only a direct connection reaches does not announce its return.
DIRECT_DELAY = timedelta(seconds=20)
RANKS = {"high": 0, "normal": 1, "low": 2}
# A transfer moves up one priority each time that this many others have overtaken it.
OVERTAKEN_LIMIT = 4
# These tasks do not wait for a free session, so others may start before them.
AWAY = ("device", "busy", "connection")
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
    "mode",
    "operation_id",
    "priority",
    "overtaken",
    "exclusions",
)
SHOWN_FIELDS = (
    *(field for field in SAVED_FIELDS if field not in ("paths", "overtaken", "exclusions")),
    "waiting"
)
# Fields that tasks from older versions do not have.
NEW_TASK = {
    "mode": None, "operation_id": None, "priority": "normal", "overtaken": 0, "exclusions": None,
}


def level(task):
    """The priority with which a task starts. Smaller numbers come first."""
    return max(RANKS[task["priority"]] - task["overtaken"] // OVERTAKEN_LIMIT, 0)


class TransferQueue:
    """Start outgoing transfers in their order, as far as the session limit allows.

    A higher priority starts first and the order of adding counts within a priority. A
    priority never stops a running transfer.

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
        self.hold_reasons = {}
        # When a device without announcements can be tried again.
        self.retry_at = None
        self.changed = asyncio.Event()
        self.worker = None

    async def start(self):
        for task in await asyncio.to_thread(self.manager.database.load_queue):
            self.tasks.append(NEW_TASK | task | {"waiting": None})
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
                if self.retry_at is not None:
                    delay = max((self.retry_at - datetime.now(UTC)).total_seconds(), 1)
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
        self.retry_at = None
        before = [task["waiting"] for task in self.tasks]
        others_wait = False
        for task in self.line():
            address, reason = self.locate(task)
            if address is None:
                task["waiting"] = reason
                continue
            if self.manager.available_sessions() < 1:
                task["waiting"] = "earlier" if others_wait else "session"
                others_wait = True
                continue
            self.overtake(task)
            # After a crash the user decides whether to send it again.
            await self.save([other for other in self.tasks if other is not task])
            try:
                await self.launch(task | {"address": address, "waited": True})
            except (OSError, RuntimeError, ValueError) as error:
                logger.warning("Unable to start a queued transfer", exc_info=True)
                await self.manager.record_unstarted(task, start_error(error))
        if before != [task["waiting"] for task in self.tasks]:
            self.manager.notify()

    def ordered(self):
        """All tasks in the order in which they start."""
        return sorted(self.returned + self.tasks, key=level)

    def line(self):
        return [task for task in sorted(self.tasks, key=level) if task["state"] == "queued"]

    def overtake(self, task):
        """Note which waiting tasks were added earlier but start later."""
        for other in self.tasks:
            if other is task:
                return
            if other["state"] == "queued" and other["waiting"] in ("session", "earlier"):
                other["overtaken"] += 1

    async def take_returned(self):
        """A task that could not reach its device keeps its place at the front."""
        # More engine processes can end while the queue is saved.
        while returned := list(self.returned):
            await self.save(returned + self.tasks)
            del self.returned[:len(returned)]

    async def save(self, tasks):
        await asyncio.to_thread(self.manager.database.save_queue, [
            {field: task[field] for field in SAVED_FIELDS} for task in tasks
        ])
        self.tasks = tasks
        self.manager.notify()

    def locate(self, task):
        """Return the current address of a device, or why it cannot be reached now."""
        peer_id = task["peer_id"]
        hold = self.holds.get(peer_id, "")
        reason = "device"
        addresses = []
        for device in self.manager.get_devices():
            if device["peer_id"] != peer_id or not device["receiver_available"]:
                continue
            if device["last_seen"] <= hold:
                reason = self.hold_reasons.get(peer_id, reason)
                continue
            try:
                addresses.append(validate_address(device["address"]))
            except ValueError:
                continue
        if task["address"] in addresses:
            return task["address"], None
        if addresses:
            return addresses[0], None
        known = task["address"] or self.manager.profiles.get(peer_id)["address"]
        if not self.manager.settings["automatic_discovery"]:
            # Nothing announces that the device is back.
            return known, None if known else reason
        if direct := self.manager.direct.verified.get(peer_id):
            retry_at = datetime.fromisoformat(hold) + DIRECT_DELAY if hold else None
            if retry_at is None or retry_at <= datetime.now(UTC):
                return direct, None
            self.retry_at = min(retry_at, self.retry_at or retry_at)
            reason = self.hold_reasons.get(peer_id, "connection")
        return None, reason

    @staticmethod
    def label(paths):
        names = sorted(Path(path).name for path in paths)
        return names[0] if len(names) == 1 else f"{names[0]} and {len(names) - 1} more"

    @classmethod
    def new_task(cls, kind, address, peer, paths, **details):
        return NEW_TASK | {
            "id": uuid4().hex,
            "state": "queued",
            "kind": kind,
            "address": address,
            "peer_id": peer["fingerprint"],
            "peer_name": peer.get("name"),
            "paths": paths,
            "resume_key": None,
            "filename": cls.label(paths),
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
            task["state"] == "queued" and task["waiting"] not in AWAY for task in self.tasks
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

    async def enqueue(self, tasks):
        """Queue tasks and start the first ones now, if their devices are available.

        Unlike `add`, a task that cannot start does not stop the others.
        """
        if self.manager.closing:
            raise RuntimeError("Engine manager is shutting down")
        if len(self.tasks) + len(tasks) > QUEUE_LIMIT:
            raise RuntimeError("The transfer queue is full.")
        await self.save(self.tasks + tasks)
        try:
            await self.advance()
        except (sqlite3.Error, OSError):
            # The tasks are saved, so they were accepted. The worker tries again.
            logger.exception("Failed to save the transfer queue")
            self.wake()
        return [task["id"] for task in tasks]

    async def launch(self, task):
        folder = "client-folder-update" if task["mode"] == "update" else "client-folder"
        command = {
            "files": ["client", task["address"], *task["paths"]],
            "folder": [folder, task["address"], *task["paths"]],
            "resume": ["resume", task["address"], task["resume_key"]],
        }[task["kind"]]
        if task["kind"] == "folder" and task["exclusions"]:
            command.append(json.dumps(task["exclusions"]))
        self.running[task["id"]] = task | {
            "sent": set(),
            # Files that the receiver did not want.
            "skipped": set(),
            "queued_seconds": max(
                (datetime.now(UTC) - datetime.fromisoformat(task["created_at"])).total_seconds(), 0
            ),
        }
        try:
            job_id = await self.manager._start_job(
                "send", command, task["peer_id"], task=task
            )
        except BaseException:
            del self.running[task["id"]]
            raise
        await self.manager.operations.record(
            task["id"], task["operation_id"], status="active", error=None
        )
        return job_id

    def file_sent(self, job_id, filename):
        if job_id in self.running:
            self.running[job_id]["sent"].add(filename)

    def files_skipped(self, job_id, names):
        """The receiver has accepted only a part of the files."""
        if job_id in self.running:
            self.running[job_id]["skipped"].update(names)

    def session_paused(self, job_id, transfer):
        """Keep the files that a paused session has not started."""
        task = self.running.get(job_id)
        if task is None or task["kind"] != "files":
            return None
        started = task["sent"] | task["skipped"] | (
            {transfer["filename"]} if transfer else set()
        )
        paths = [path for path in task["paths"] if Path(path).name not in started]
        if paths:
            peer = {"fingerprint": task["peer_id"], "name": task["peer_name"]}
            rest = self.new_task(
                "files", task["address"], peer, paths, state="paused",
                resume_key=transfer["resume_key"] if transfer else None,
                operation_id=task["operation_id"], priority=task["priority"],
            )
            self.returned.append(rest)
            return rest
        return None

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
            or job.get("cancel_requested")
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
        self.hold_reasons[task["peer_id"]] = "busy" if reason == "busy" else "connection"
        if attempts >= CONNECTION_ATTEMPTS:
            return False
        self.returned.append(
            task | {"attempts": attempts, "waiting": self.hold_reasons[task["peer_id"]]}
        )
        return True

    def find(self, task_id):
        task = next((task for task in self.tasks if task["id"] == task_id), None)
        if task is None:
            raise LookupError("The transfer is no longer in the queue")
        return task

    def resumes(self, key):
        return any(
            task["kind"] == "resume" and task["resume_key"] == key
            for task in self.returned + self.tasks
        )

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

    async def prioritize(self, task_id, priority):
        task = self.find(task_id)
        changed = task | {"priority": priority, "overtaken": 0}
        await self.save([changed if other is task else other for other in self.tasks])
        self.wake()

    async def move(self, task_id, direction):
        """Swap a task with its neighbour, or put it before all others of its priority."""
        task = self.find(task_id)
        line = [other for other in self.line() if level(other) == level(task)]
        if task not in line:
            raise RuntimeError("Only a waiting transfer can be moved.")
        place = line.index(task)
        target = {"up": place - 1, "down": place + 1, "first": 0}[direction]
        if not 0 <= target < len(line) or target == place:
            raise RuntimeError("The transfer is already in this place.")
        line.insert(target, line.pop(place))
        # The tasks of other priorities keep their places in the list.
        moved = iter(line)
        ids = {other["id"] for other in line}
        await self.save([next(moved) if other["id"] in ids else other for other in self.tasks])
        self.wake()

    def snapshot(self):
        items = []
        position = 0
        levels = [level(task) for task in self.line()]
        for task in self.ordered():
            queued = task["state"] == "queued"
            position += queued
            index = position - 1
            items.append(
                {field: task[field] for field in SHOWN_FIELDS} | {
                    "position": position if queued else None,
                    "can_move_up": (
                        queued and 0 < index < len(levels) and levels[index - 1] == levels[index]
                    ),
                    "can_move_down": (
                        queued and index + 1 < len(levels) and levels[index + 1] == levels[index]
                    ),
                }
            )
        return items


def start_error(error):
    if getattr(error, "winerror", None) == 206:
        return (
            "The combined file paths are too long for one Windows session. "
            "Send in smaller batches."
        )
    return str(error)
