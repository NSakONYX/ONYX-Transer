import asyncio
import copy
import logging
import sqlite3
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

logger = logging.getLogger(__name__)
OPERATION_LIMIT = 24
UNFINISHED = ("queued", "paused", "active")
RETRYABLE = ("failed", "interrupted", "cancelled")


class Operations:
    """Group the transfers that send one selection to several devices.

    Every part is an ordinary transfer with its own approval, progress and result. An
    operation only remembers which transfers belong together.
    """

    def __init__(self, manager):
        self.manager = manager
        self.operations = {}
        self.writing = asyncio.Lock()

    async def load(self):
        try:
            saved = await asyncio.to_thread(self.manager.database.load_operations)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read transfers to several devices")
            return
        self.operations = {operation["id"]: operation for operation in saved}

    async def review(self):
        """Correct what was still running when the application closed."""
        queued = {task["id"] for task in self.manager.queue.tasks}
        for operation in self.operations.values():
            lost = [
                (task_id, part) for task_id, part in operation["parts"].items()
                if task_id not in queued and (
                    part["status"] in ("queued", "active")
                    or part["status"] == "paused" and not part["resume_keys"]
                )
            ]
            for task_id, part in lost:
                part.update(status="interrupted", error="Application closed during transfer")
                await self.recall(task_id, part)
            if lost:
                await self.save(operation)

    async def recall(self, task_id, part):
        """Read from the history what a transfer had reached before a crash."""
        try:
            attempts = await asyncio.to_thread(self.manager.database.attempts, task_id)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read the history of an interrupted transfer")
            return
        sent = {item["filename"] for item in attempts if item["status"] == "completed"}
        part["sent"] = sorted(sent.union(part["sent"]))
        part["resume_keys"] = sorted({
            item["resume_key"] for item in attempts
            if item["status"] in ("interrupted", "paused") and item["resume_key"]
        }.union(part["resume_keys"]))
        if not self.unsent(part, []):
            part.update(status="completed", error=None)

    def create(self, tasks, recipients):
        paths = {path for task in tasks for path in task["paths"]}
        operation = {
            "id": uuid4().hex,
            "created_at": datetime.now(UTC).isoformat(),
            "label": self.manager.queue.label(sorted(paths)),
            "items": len(paths),
            "recipients": recipients,
            "update": any(task["mode"] == "update" for task in tasks),
            "parts": {},
        }
        self.operations[operation["id"]] = operation
        for task in tasks:
            task["operation_id"] = operation["id"]
            self.add_part(task)
        return operation

    async def limit(self):
        finished = [
            operation for operation in self.operations.values()
            if not any(part["status"] in UNFINISHED for part in operation["parts"].values())
        ]
        for operation in finished[:max(len(self.operations) - OPERATION_LIMIT, 0)]:
            await self.remove(operation["id"])

    def add_part(self, task):
        operation = self.operations.get(task.get("operation_id"))
        if operation is None:
            return
        operation["parts"][task["id"]] = {
            "peer_id": task["peer_id"],
            "kind": task["kind"],
            "mode": task["mode"],
            "filename": task["filename"],
            "paths": list(task["paths"]),
            "sent": [],
            "skipped": [],
            "exclusions": task["exclusions"],
            "resume_keys": [task["resume_key"]] if task["kind"] == "resume" else [],
            "status": task["state"],
            "error": None,
        }

    def split(self, task_id, rest):
        """Give the files that a paused session has not started a part of their own."""
        self.take_files(task_id, rest)
        self.add_part(rest)

    def resume(self, task):
        """Continue what earlier transfers of the same operation have left."""
        operation = self.operations.get(task["operation_id"])
        if operation is None:
            return
        for task_id, part in list(operation["parts"].items()):
            if task["resume_key"] in part["resume_keys"] and part["status"] != "active":
                self.take_files(task_id, task)
        self.add_part(task)

    def take_files(self, task_id, task):
        """Another transfer sends these files. The part keeps its others."""
        operation = self.operations.get(task["operation_id"])
        part = operation["parts"].get(task_id) if operation else None
        if part is None:
            return
        names = {Path(path).name for path in task["paths"]}
        paths = [path for path in part["paths"] if Path(path).name not in names]
        if not paths:
            del operation["parts"][task_id]
            return
        part = operation["parts"][task_id] = part | {
            "paths": paths,
            "filename": self.manager.queue.label(paths),
            "resume_keys": [key for key in part["resume_keys"] if key != task["resume_key"]],
        }
        if part["status"] != "active" and not self.unsent(part, []):
            part.update(status="completed", error=None)

    def files_skipped(self, task, names):
        """A receiver did not want some of the files, so they are not sent again."""
        operation = self.operations.get(task["operation_id"]) if task else None
        part = operation["parts"].get(task["id"]) if operation else None
        if part is not None:
            part["skipped"] = sorted({*part.get("skipped", ()), *names})

    async def record(self, task_id, operation_id, **changes):
        operation = self.operations.get(operation_id)
        part = operation["parts"].get(task_id) if operation else None
        if part is not None:
            part.update(changes)
            await self.save(operation)

    async def cancelled(self, resume_key):
        """A paused transfer was discarded."""
        for operation in self.operations.values():
            changed = [
                part for part in operation["parts"].values()
                if resume_key in part["resume_keys"] and part["status"] == "paused"
            ]
            for part in changed:
                part["status"] = "cancelled"
            if changed:
                await self.save(operation)

    async def save(self, operation):
        self.manager.notify()
        # An older state must not replace a newer one when several parts end together.
        async with self.writing:
            if self.operations.get(operation["id"]) is not operation:
                return
            try:
                await asyncio.to_thread(
                    self.manager.database.save_operation, copy.deepcopy(operation)
                )
            except (sqlite3.Error, OSError):
                logger.exception("Failed to save a transfer to several devices")

    def find(self, operation_id):
        operation = self.operations.get(operation_id)
        if operation is None:
            raise LookupError("This transfer is no longer listed")
        return operation

    async def remove(self, operation_id):
        operation = self.find(operation_id)
        if any(part["status"] in UNFINISHED for part in operation["parts"].values()):
            raise RuntimeError("Some transfers have not finished yet.")
        async with self.writing:
            try:
                await asyncio.to_thread(self.manager.database.delete_operation, operation_id)
            except (sqlite3.Error, OSError):
                logger.exception("Failed to delete a finished transfer to several devices")
            self.operations.pop(operation_id, None)
        self.manager.notify()

    def complete(self, task, sent):
        operation = self.operations.get(task["operation_id"])
        part = operation["parts"].get(task["id"]) if operation else None
        return part is None or not self.unsent(part, sent)

    @staticmethod
    def unsent(part, resumed):
        """Return the paths of a part that have to be sent from the beginning."""
        done = {*part["sent"], *part.get("skipped", ()), *resumed}
        return [path for path in part["paths"] if Path(path).name not in done]

    def snapshot(self):
        shown = ("peer_id", "kind", "mode", "filename", "status", "error")
        return [
            {
                "id": operation["id"],
                "created_at": operation["created_at"],
                "label": operation["label"],
                "items": operation["items"],
                "recipients": list(operation["recipients"]),
                "update": operation["update"],
                "parts": [
                    {"id": task_id, "skipped": len(part.get("skipped", ()))}
                    | {field: part[field] for field in shown}
                    for task_id, part in operation["parts"].items()
                ],
            }
            for operation in self.operations.values()
        ]
