"""Compare received files with the SHA-256 digests of their transfer.

Only digests that were saved with the transfer count. Hashing the present files alone
could not tell whether they are still the ones that were received.
"""

import asyncio
import logging
import sqlite3
from copy import deepcopy
from datetime import UTC, datetime
from pathlib import Path

from .engine_tasks import EngineTask

logger = logging.getLogger(__name__)
NO_DIGEST = (
    "The checksums from this transfer were not saved, so the files cannot be compared with "
    "the original ones."
)
NO_LOCATION = "The place of these files was not recorded."


class Integrity:
    def __init__(self, manager):
        self.manager = manager
        self.directory = manager.resume_directory.parent / "integrity"
        self.check = None
        self.task = None
        self.lock = asyncio.Lock()

    def environment(self):
        return {"ONYX_INTEGRITY_DIRECTORY": str(self.directory)}

    def record(self, key):
        return self.directory / f"{key}.digests"

    async def clean(self):
        """Delete the digests of transfers that are no longer in the history."""
        def clean():
            if not self.directory.is_dir():
                return
            keys = self.manager.database.received_keys()
            for path in self.directory.glob("r-*.digests"):
                if path.stem not in keys:
                    path.unlink(missing_ok=True)

        try:
            await asyncio.to_thread(clean)
        except (sqlite3.Error, OSError):
            logger.warning("Could not clean up saved digests", exc_info=True)

    async def forget(self, key):
        if key:
            try:
                await asyncio.to_thread(self.record(key).unlink, missing_ok=True)
            except OSError:
                logger.warning("Could not delete saved digests", exc_info=True)

    async def start(self, transfer_id):
        async with self.lock:
            await self.begin(transfer_id)

    async def begin(self, transfer_id):
        manager = self.manager
        if manager.closing:
            raise RuntimeError("ONYX Transfer is closing.")
        if self.task is not None:
            raise RuntimeError("Another check is still running.")
        entry = await asyncio.to_thread(manager.database.get_transfer, transfer_id)
        if (
            entry is None or entry["direction"] != "receive" or entry["status"] != "completed"
        ):
            raise LookupError("Only received files can be checked.")
        self.check = check = {
            "transfer_id": transfer_id,
            "filename": entry["filename"],
            "active": True,
            "done_bytes": 0,
            "total_bytes": entry["total_bytes"],
            "report": None,
            "error": None,
        }
        is_folder = entry["file_count"] is not None
        if entry["location"] is None:
            await self.finish(check, unable(NO_LOCATION))
            return
        path = str(Path(entry["location"]) / entry["filename"])
        if is_folder:
            key = entry["resume_key"]
            known = key and await asyncio.to_thread(self.record(key).is_file)
            arguments = ["integrity", "folder", path, key]
        else:
            known = entry["sha256"]
            arguments = ["integrity", "file", path, str(entry["total_bytes"]), known]
        if not known:
            await self.finish(check, unable(NO_DIGEST))
            return

        async def handle(event):
            if event.get("event") == "integrity_progress":
                check.update(done_bytes=event["done_bytes"], total_bytes=event["total_bytes"])
            elif event.get("event") == "integrity_result":
                check["report"] = event["report"]
            manager.notify()

        self.task = task = EngineTask(manager.bridge, arguments, self.environment(), handle)

        def finished(_):
            self.task = None
            if check["report"] is None:
                check["error"] = "The check was cancelled." if task.cancelled else (
                    task.error or "The check ended unexpectedly."
                )
                check["active"] = False
                manager.notify()
            else:
                manager.background(self.finish(check, check["report"]))

        task.task.add_done_callback(finished)
        manager.notify()

    async def finish(self, check, report):
        check.update(active=False, report=report, done_bytes=check["total_bytes"])
        saved = {
            key: report.get(key)
            for key in ("outcome", "reason", "matching", "modified", "missing", "unreadable", "extra")
        } | {"checked_at": datetime.now(UTC).isoformat()}
        try:
            await asyncio.to_thread(
                self.manager.database.save_integrity, check["transfer_id"], saved
            )
            self.manager.history_revision += 1
        except (sqlite3.Error, OSError):
            logger.exception("Failed to save the result of a check")
        self.manager.notify()

    async def cancel(self):
        if self.task is not None:
            await self.task.cancel()

    def dismiss(self):
        if self.task is None:
            self.check = None
            self.manager.notify()

    def snapshot(self):
        return deepcopy(self.check)


def unable(reason):
    return {
        "outcome": "unable", "reason": reason, "matching": 0, "modified": 0, "missing": 0,
        "unreadable": 0, "extra": None, "checked_bytes": 0,
        "modified_names": [], "missing_names": [], "extra_names": [],
    }
