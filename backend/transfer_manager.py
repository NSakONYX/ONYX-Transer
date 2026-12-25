from collections import deque
from datetime import UTC, datetime

RECENT_TRANSFER_LIMIT = 64


class TransferManager:
    def __init__(self):
        self.transfers = {}
        self.completed = deque()

    def handle_event(self, job_id, event, peer_id=None):
        event_type = event.get("event")

        if event_type not in (
            "transfer_awaiting_receiver",
            "transfer_started",
            "transfer_progress",
            "transfer_completed",
            "transfer_failed",
            "transfer_interrupted",
            "transfer_cancelled",
            "transfer_paused",
        ):
            return None

        info = event["transfer"]

        transfer_id = f"{job_id}:{info['id']}"

        if transfer_id not in self.transfers:
            self._continue_paused(info)
            self.transfers[transfer_id] = {
                "id": transfer_id,
                "job_id": job_id,
                "engine_id": info["id"],
                "session_id": (
                    f"{job_id}:{info['session_id']}" if "session_id" in info else None
                ),
                "filename": info["filename"],
                "direction": info["direction"],
                "peer": info["peer"],
                "peer_id": info.get("peer_id") or peer_id,
                "resume_key": info.get("resume_key"),
                "peer_name": None,
                "total_bytes": info["total_bytes"],
                # Only folders have these counts.
                "file_count": info.get("file_count"),
                "files_done": 0 if "file_count" in info else None,
                "transferred_bytes": 0,
                "percentage": 0.0,
                "speed_bps": 0.0,
                "eta_seconds": None,
                "status": "active",
                "awaiting_receiver": event_type == "transfer_awaiting_receiver",
                "sha256": None,
                # The directory of a received file or folder.
                "location": None,
                "error": None,
                "started_at": datetime.now(UTC).isoformat(),
                "finished_at": None,
            }

        transfer = self.transfers[transfer_id]
        if transfer["status"] != "active":
            return None

        if event.get("files_done") is not None:
            transfer["files_done"] = event["files_done"]

        match event_type:
            case "transfer_started":
                transfer["awaiting_receiver"] = False
                offset = event.get("offset", 0)
                transfer["transferred_bytes"] = offset
                size = transfer["total_bytes"]
                transfer["percentage"] = offset * 100.0 / size if size else 100.0

            case "transfer_progress":
                transfer["percentage"] = event["percentage"]

                transfer["transferred_bytes"] = event["transferred_bytes"]

                transfer["speed_bps"] = event["speed_bps"]
                transfer["eta_seconds"] = event["eta_seconds"]

            case "transfer_completed":
                transfer["awaiting_receiver"] = False
                transfer["status"] = "completed"
                transfer["percentage"] = 100.0
                transfer["files_done"] = transfer["file_count"]
                # A received folder can get another name if its own was taken.
                transfer["filename"] = info["filename"]

                transfer["transferred_bytes"] = transfer["total_bytes"]

                transfer["eta_seconds"] = 0.0
                transfer["sha256"] = event["sha256"]
                transfer["location"] = event.get("location")

                transfer["finished_at"] = datetime.now(UTC).isoformat()

            case "transfer_failed" | "transfer_interrupted" | "transfer_cancelled":
                transfer["awaiting_receiver"] = False
                transfer["status"] = event_type.removeprefix("transfer_")
                transfer["error"] = event.get("message")

                transfer["finished_at"] = datetime.now(UTC).isoformat()

            case "transfer_paused":
                transfer["awaiting_receiver"] = False
                transfer["status"] = "paused"
                transfer["speed_bps"] = 0.0
                transfer["eta_seconds"] = None
                transfer["finished_at"] = datetime.now(UTC).isoformat()

        return transfer.copy()

    def _continue_paused(self, info):
        """A paused transfer continues as a new one with the same key."""
        key = info.get("resume_key")
        for paused in self.paused():
            if key and paused["resume_key"] == key and paused["direction"] == info["direction"]:
                del self.transfers[paused["id"]]

    def paused(self):
        return [item for item in self.transfers.values() if item["status"] == "paused"]

    def restore_paused(self, row, peer_id):
        """Show a transfer again that was paused before a restart."""
        self.transfers.setdefault(row["id"], row | {
            "session_id": None,
            "peer_id": peer_id,
            "awaiting_receiver": False,
        })

    def end_pause(self, transfer_id, status, error):
        transfer = self.transfers.get(transfer_id)
        if transfer is not None and transfer["status"] == "paused":
            transfer["status"] = status
            transfer["error"] = error
            self.mark_persisted(transfer_id)

    def withdraw(self, session_id):
        """Remove the files that a paused session has announced but not started."""
        unstarted = [
            transfer["id"] for transfer in self.transfers.values()
            if transfer["session_id"] == session_id and transfer["status"] == "active"
        ]
        for transfer_id in unstarted:
            del self.transfers[transfer_id]
        return unstarted

    def finish_job(self, job_id, message):
        updated_transfers = []

        for transfer in self.transfers.values():
            if transfer["job_id"] == job_id and transfer["status"] == "active":
                transfer["status"] = "interrupted"
                transfer["awaiting_receiver"] = False
                transfer["error"] = message

                transfer["finished_at"] = datetime.now(UTC).isoformat()

                updated_transfers.append(transfer.copy())

        return updated_transfers

    def mark_persisted(self, transfer_id):
        transfer = self.transfers[transfer_id]
        if transfer["status"] == "completed" and transfer["resume_key"]:
            for previous_id in list(self.completed):
                previous = self.transfers[previous_id]
                if (
                    previous["status"] == "interrupted"
                    and previous["resume_key"] == transfer["resume_key"]
                    and previous["direction"] == transfer["direction"]
                    and previous["total_bytes"] == transfer["total_bytes"]
                ):
                    self.completed.remove(previous_id)
                    del self.transfers[previous_id]
        # Keep visible terminal transfers in completion order for the live feed.
        self.transfers[transfer_id] = self.transfers.pop(transfer_id)
        if transfer["status"] == "paused":
            # It stays visible until it continues or its saved data is gone.
            return
        self.completed.append(transfer_id)
        if len(self.completed) > RECENT_TRANSFER_LIMIT:
            del self.transfers[self.completed.popleft()]

    def get_transfers(self):
        return [transfer.copy() for transfer in self.transfers.values()]
