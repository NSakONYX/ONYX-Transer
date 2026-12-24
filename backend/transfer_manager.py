from datetime import UTC, datetime


class TransferManager:
    def __init__(self):
        self.transfers = {}

    def handle_event(self, job_id, event):
        event_type = event.get("event")

        if event_type not in (
            "transfer_awaiting_receiver",
            "transfer_started",
            "transfer_progress",
            "transfer_completed",
            "transfer_failed",
        ):
            return None

        info = event["transfer"]

        transfer_id = f"{job_id}:{info['id']}"

        if transfer_id not in self.transfers:
            self.transfers[transfer_id] = {
                "id": transfer_id,
                "job_id": job_id,
                "engine_id": info["id"],
                "filename": info["filename"],
                "direction": info["direction"],
                "peer": info["peer"],
                "peer_id": info.get("peer_id"),
                "total_bytes": info["total_bytes"],
                "transferred_bytes": 0,
                "percentage": 0.0,
                "speed_bps": 0.0,
                "eta_seconds": None,
                "status": "active",
                "awaiting_receiver": event_type == "transfer_awaiting_receiver",
                "sha256": None,
                "error": None,
                "started_at": datetime.now(UTC).isoformat(),
                "finished_at": None,
            }

        transfer = self.transfers[transfer_id]

        match event_type:
            case "transfer_started":
                transfer["awaiting_receiver"] = False

            case "transfer_progress":
                transfer["percentage"] = event["percentage"]

                transfer["transferred_bytes"] = event["transferred_bytes"]

                transfer["speed_bps"] = event["speed_bps"]
                transfer["eta_seconds"] = event["eta_seconds"]

            case "transfer_completed":
                transfer["status"] = "completed"
                transfer["percentage"] = 100.0

                transfer["transferred_bytes"] = transfer["total_bytes"]

                transfer["eta_seconds"] = 0.0
                transfer["sha256"] = event["sha256"]

                transfer["finished_at"] = datetime.now(UTC).isoformat()

            case "transfer_failed":
                transfer["awaiting_receiver"] = False
                transfer["status"] = "failed"
                transfer["error"] = event["message"]

                transfer["finished_at"] = datetime.now(UTC).isoformat()

        return transfer.copy()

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

    def get_transfers(self):
        return [transfer.copy() for transfer in self.transfers.values()]
