import asyncio
import logging
from collections import deque
from datetime import UTC, datetime
from pathlib import Path

from .config import DATA_DIRECTORY
from .directories import prepare_device_directory, space_on_volume

logger = logging.getLogger(__name__)
# The volume must keep this much free space after an automatically accepted transfer.
SPACE_MARGIN = 256 * 1024 * 1024
# The engine answers a changed directory at once. The user decides if it does not.
RELOCATION_SECONDS = 5
# A network folder can be unreachable. Other actions must not wait for it.
STORAGE_SECONDS = 4
FOLDER_UNAVAILABLE = (
    "The folder chosen for this device is not available, so the usual one is shown."
)


class Incoming:
    """Apply what the user has chosen for a device to its incoming requests.

    The directory of a device replaces the usual one before the request is shown. With
    Auto-Accept, a request can then be answered without the user. Everything that needs a
    decision stays with the user: resumed transfers, Smart Folder Updates, taken names,
    and whatever exceeds the limits. The engine validates accepted data as always.
    """

    def __init__(self, manager):
        self.manager = manager
        self.tasks = set()
        # Accepted requests whose sessions still need space, by request ID.
        self.reserved = {}
        self.accepted = deque(maxlen=16)

    def arrived(self, request, previous):
        """Return the status of a new or repeated request."""
        if previous is not None:
            request["notice"] = previous["notice"]
            request["relocated"] = previous["relocated"]
            if previous["status"] == "preparing":
                self.prepare(request["id"])
            return previous["status"]
        profile = self.manager.profiles.get(request["peer_id"])
        if request["resuming"] or not (
            profile["auto_accept"] or profile["receive_directory"]
            or self.organize(profile) != "none"
        ):
            return "pending"
        self.prepare(request["id"])
        return "preparing"

    def organize(self, profile):
        """Return the kind of subfolders for the files of a device."""
        chosen = profile["organize"]
        if chosen == "off":
            return "none"
        return self.manager.settings["organize"] if chosen == "none" else chosen

    def prepare(self, key):
        task = asyncio.get_running_loop().create_task(self.run(key))
        self.tasks.add(task)
        task.add_done_callback(self.tasks.discard)

    async def run(self, key):
        async with self.manager.lock:
            request = self.manager.pending_requests.get(key)
            if request is None or request["status"] != "preparing" or self.manager.closing:
                return
            try:
                waiting = await self.apply(request)
            except Exception:
                logger.exception("Unable to apply the rules of a device")
                waiting = False
            if not waiting and request["status"] == "preparing":
                request["status"] = "pending"
            self.manager.notify()

    async def apply(self, request):
        """Return whether the engine has to repeat the request first."""
        manager = self.manager
        profile = manager.profiles.get(request["peer_id"])
        process = manager.processes.get(request["job_id"])
        if process is None:
            return False
        organize = self.organize(profile)
        own_folder = profile["receive_directory"] or organize != "none"
        if own_folder and not request["relocated"]:
            request["relocated"] = True
            try:
                async with asyncio.timeout(STORAGE_SECONDS):
                    directory, by_type = await asyncio.to_thread(
                        prepare_device_directory,
                        profile["receive_directory"] or manager.settings["receive_directory"],
                        organize,
                        manager.profiles.label(request["peer_id"]),
                        request["peer_id"],
                    )
            except (ValueError, OSError):
                request["notice"] = FOLDER_UNAVAILABLE
                return False
            if not self.preparing(request):
                return False
            if by_type and request["file_count"] is not None:
                # Folders keep their files together.
                directory, by_type = str(Path(directory) / "Folders"), False
            if directory != request["receive_directory"] or by_type:
                await manager.bridge.relocate(
                    process, request["request_id"], directory, by_type
                )
                asyncio.get_running_loop().call_later(
                    RELOCATION_SECONDS, self.release, request["id"]
                )
                return True
        if not profile["auto_accept"]:
            return False
        reason = await self.objection(request, profile)
        if reason is not None:
            request["notice"] = f"Auto-Accept did not apply. {reason}"
            return False
        session = manager.sessions.get(request["session_id"])
        if not self.preparing(request) or session is None or session["cancel_requested"]:
            return False
        # The session can already end while the answer is written.
        request["status"] = "responded"
        self.reserve(request, automatic=True)
        session["context"]["auto_accepted"] = True
        try:
            await manager.bridge.send_decision(process, request["request_id"], True)
        except (OSError, RuntimeError):
            self.withdraw(request)
            session["context"]["auto_accepted"] = False
            request["status"] = "preparing"
            raise
        self.accepted.append({
            "id": request["id"],
            "peer_id": request["peer_id"],
            "filename": request["filename"],
            "total_bytes": request["total_bytes"],
            "receive_directory": request["receive_directory"],
            "accepted_at": datetime.now(UTC).isoformat(),
        })
        return False

    def preparing(self, request):
        """Whether a request was neither closed nor left to the user in the meantime."""
        return (
            self.manager.pending_requests.get(request["id"]) is request
            and request["status"] == "preparing"
        )

    def release(self, key):
        """Leave a request to the user that the engine has not repeated in time."""
        request = self.manager.pending_requests.get(key)
        if request is not None and request["status"] == "preparing":
            request["status"] = "pending"
            self.manager.notify()

    async def objection(self, request, profile):
        """Return why a request needs the user, or nothing if it can be accepted."""
        manager = self.manager
        if request["notice"]:
            return request["notice"]
        if request["resuming"]:
            return "A resumed transfer needs your approval."
        if request["update"]:
            return "A Smart Folder Update needs your approval."
        job = manager.jobs[request["job_id"]]
        if not manager.settings["incoming_transfers"] or job["stop_requested"]:
            return "Incoming transfers are turned off."
        try:
            peer = await asyncio.to_thread(manager.security.get_peer, request["peer_id"])
        except (ValueError, OSError):
            return "The device is not paired."
        if peer.get("pairing_unconfirmed"):
            return "The pairing of this device is not confirmed."
        if request["taken_names"]:
            return "A file with the same name already exists."
        running = sum(
            item["total_bytes"] for item in self.reserved.values()
            if item["automatic"] and item["peer_id"] == request["peer_id"]
        )
        if running + request["total_bytes"] > profile["auto_accept_limit"]:
            return (
                "Together with the active transfers it exceeds the size limit." if running
                else "It is larger than the size limit."
            )
        try:
            async with asyncio.timeout(STORAGE_SECONDS):
                volume, free = await asyncio.to_thread(
                    space_on_volume, request["receive_directory"]
                )
                needed = await asyncio.to_thread(self.outstanding, volume)
        except OSError:
            return "The receive folder is not available."
        if free - needed < request["total_bytes"] + SPACE_MARGIN:
            return "There is not enough free disk space."
        return None

    def reserve(self, request, automatic=False, files=None):
        total = request["total_bytes"] if files is None else sum(
            request["files"][number]["bytes"] for number in files
        )
        self.reserved[request["id"]] = {
            "session_id": request["session_id"],
            "peer_id": request["peer_id"],
            "total_bytes": total,
            "directory": request["receive_directory"],
            "automatic": automatic,
        }

    def withdraw(self, request):
        self.reserved.pop(request["id"], None)

    def finished(self, session_id):
        # Older versions ask separately for each file of a session.
        for key in [key for key, item in self.reserved.items() if item["session_id"] == session_id]:
            del self.reserved[key]

    def outstanding(self, volume):
        """Return the bytes that accepted transfers will still write to a volume."""
        received = {}
        for transfer in self.manager.transfer_manager.get_transfers():
            session_id = transfer["session_id"]
            received[session_id] = received.get(session_id, 0) + transfer["transferred_bytes"]
        expected = {}
        for item in list(self.reserved.values()):
            try:
                same = space_on_volume(item["directory"])[0] == volume
            except OSError:
                same = True
            if same:
                session_id = item["session_id"]
                expected[session_id] = expected.get(session_id, 0) + item["total_bytes"]
        return sum(
            max(total - received.get(session_id, 0), 0) for session_id, total in expected.items()
        )

    async def folder_versions(self, request):
        """Return folders that a Smart Folder Update could be based on."""
        rows = await asyncio.to_thread(
            self.manager.database.received_folders, request["peer_id"], request["filename"]
        )

        def existing():
            versions = {}
            for row in rows:
                path = Path(row["location"]) / row["filename"]
                if path.is_dir():
                    versions.setdefault(str(path), {
                        "path": str(path),
                        "total_bytes": row["total_bytes"],
                        "file_count": row["file_count"],
                        "received_at": row["finished_at"],
                    })
            return list(versions.values())[:8]

        return await asyncio.to_thread(existing)

    async def close(self):
        await asyncio.gather(*self.tasks, return_exceptions=True)


def prepare_base(value):
    """Check a folder that the user has chosen as the base of a Smart Folder Update."""
    directory = Path(value)
    if not directory.is_absolute() or not directory.is_dir():
        raise ValueError("Choose an existing folder.")
    directory = directory.resolve()
    # The profile holds the keys and the trusted peers.
    if directory.is_relative_to(DATA_DIRECTORY) or DATA_DIRECTORY.is_relative_to(directory):
        raise ValueError("Choose a folder outside the ONYX Transfer profile.")
    return str(directory)
