import asyncio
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
                part for task_id, part in operation["parts"].items()
                if task_id not in queued and (
                    part["status"] in ("queued", "active")
                    or part["status"] == "paused" and not part["resume_keys"]
                )
            ]
            for part in lost:
                part.update(status="interrupted", error="Application closed during transfer")
            if lost:
                await self.save(operation)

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

    def add_part(self, task, replaces=()):
        """Add a transfer, which can continue earlier ones of the same operation."""
        operation = self.operations.get(task.get("operation_id"))
        if operation is None:
            return
        for task_id in replaces:
            operation["parts"].pop(task_id, None)
        operation["parts"][task["id"]] = {
            "peer_id": task["peer_id"],
            "kind": task["kind"],
            "mode": task["mode"],
            "filename": task["filename"],
            "paths": list(task["paths"]),
            "sent": [],
            "resume_keys": [task["resume_key"]] if task["resume_key"] else [],
            "status": task["state"],
            "error": None,
        }

    def holding(self, operation_id, resume_key):
        """Return the parts whose saved data a resumed transfer continues."""
        operation = self.operations.get(operation_id)
        return [
            task_id for task_id, part in operation["parts"].items()
            if resume_key in part["resume_keys"] and part["status"] != "active"
        ] if operation else []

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
        try:
            await asyncio.to_thread(self.manager.database.save_operation, operation)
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
        try:
            await asyncio.to_thread(self.manager.database.delete_operation, operation_id)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to delete a finished transfer to several devices")
        del self.operations[operation_id]
        self.manager.notify()

    @staticmethod
    def unsent(part, resumed):
        """Return the paths of a part that have to be sent from the beginning."""
        done = {*part["sent"], *resumed}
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
                    {"id": task_id} | {field: part[field] for field in shown}
                    for task_id, part in operation["parts"].items()
                ],
            }
            for operation in self.operations.values()
        ]
