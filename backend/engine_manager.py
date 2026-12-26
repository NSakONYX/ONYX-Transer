import asyncio
import logging
import sqlite3
from collections import deque
from copy import deepcopy
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

from .config import DATA_DIRECTORY, validate_address
from .device_link import DeviceLink
from .device_profiles import DeviceProfiles
from .direct_connection import DirectConnection
from .discovery import Discovery
from .engine_bridge import EngineBridge
from .file_requests import FileRequests
from .incoming import Incoming
from .integrity import Integrity
from .operations import RETRYABLE, UNFINISHED, Operations
from .pairing import Pairing
from .presets import Presets
from .receiver import Receiver
from .transfer_manager import TransferManager, source_details
from .transfer_queue import TransferQueue

logger = logging.getLogger(__name__)
RECENT_JOB_LIMIT = 32
MIB = 1024 * 1024


class EngineManager:
    def __init__(self, database, settings, security):
        self.database = database
        self.settings = settings
        self.security = security

        self.pending_requests = {}
        self.request_results = deque(maxlen=8)
        # Sets of which the receiver has accepted only a part.
        self.selections = deque(maxlen=16)
        self.sessions = {}
        self.cancelled_sessions = deque(maxlen=64)
        self.resume_directory = (database.path.parent if database else DATA_DIRECTORY) / "resume"
        self.resume_entries = {}
        self.resume_error = None
        self.resume_scan_lock = asyncio.Lock()
        self.cleaning = None
        self.clean_requested = False

        self.bridge = EngineBridge()
        self.transfer_manager = TransferManager()

        self.jobs = {}
        self.discovery = Discovery(self.bridge, self.security, self.devices_changed)
        self.pairing = Pairing(self)
        self.receiver = Receiver(self)
        self.queue = TransferQueue(self)
        self.profiles = DeviceProfiles(self)
        self.direct = DirectConnection(self)
        self.operations = Operations(self)
        self.incoming = Incoming(self)
        self.link = DeviceLink(self)
        self.file_requests = FileRequests(self)
        self.integrity = Integrity(self)
        self.presets = Presets(self)
        self.background_tasks = set()
        self.trust_revision = 0
        self.history_revision = 0

        self.processes = {}
        self.tasks = {}

        self.subscribers = set()

        self.lock = asyncio.Lock()
        self.server_stop_lock = asyncio.Lock()
        self.server_stop_responses = {}
        self.closing = False

    async def start(self):
        """Load what the last run has left, and start the background services."""
        await self.profiles.load()
        await self.operations.load()
        await self.presets.load()
        await self.link.load()
        await self.file_requests.load()
        await self.pairing.configure()
        self.receiver.start()
        await self.queue.start()
        await self.operations.review()
        self.discovery.start(self.discovery_configuration)
        self.direct.start_monitor()
        self.background(self.integrity.clean())

    def background(self, operation):
        """Run something that nobody waits for."""
        task = asyncio.get_running_loop().create_task(operation)
        self.background_tasks.add(task)
        task.add_done_callback(self.background_tasks.discard)

    async def start_job(self, kind, arguments, peer_id=None):
        async with self.lock:
            return await self._start_job(kind, arguments, peer_id)

    async def _start_job(self, kind, arguments, peer_id=None, task=None):
        if self.closing:
            raise RuntimeError("Engine manager is shutting down")

        active_jobs = [self.jobs[job_id] for job_id in self.processes]

        if kind in ("server", "discover") and any(
            job["kind"] == kind for job in active_jobs
        ):
            raise RuntimeError(f"{kind} process already running")

        job_id = task["id"] if task is not None else uuid4().hex

        environment = await asyncio.to_thread(self._job_environment, kind, peer_id)
        process = await self.bridge.start(arguments, environment)

        self.jobs[job_id] = {
            "id": job_id,
            "kind": kind,
            "status": "starting",
            "ready": False,
            "pid": process.pid,
            "exit_code": None,
            "error": None,
            "stop_requested": False,
            "started_at": datetime.now(UTC).isoformat(),
            "finished_at": None,
        }

        if kind == "server":
            self.jobs[job_id]["effective_settings"] = self.receiver_settings()
        elif kind == "send":
            self.jobs[job_id].update(
                address=arguments[1],
                peer_id=peer_id,
                filename=task["filename"] if len(task["paths"]) == 1 else None,
                operation_id=task["operation_id"],
                priority=task["priority"],
                mode=task["mode"],
            )
            if task["resume_key"] is not None:
                self.jobs[job_id]["resume_key"] = task["resume_key"]

        self.processes[job_id] = process

        self.tasks[job_id] = asyncio.create_task(self.watch_process(job_id, process))

        self.notify()

        return job_id

    def available_sessions(self):
        active = sum(self.jobs[job_id]["kind"] == "send" for job_id in self.processes)
        return self.settings["max_outgoing_sessions"] - active

    async def record_unstarted(self, task, error):
        """Show why a queued transfer could not even start."""
        now = datetime.now(UTC).isoformat()
        self.jobs[task["id"]] = {
            "id": task["id"],
            "kind": "send",
            "status": "failed",
            "ready": False,
            "pid": None,
            "exit_code": None,
            "error": error,
            "stop_requested": False,
            "started_at": now,
            "finished_at": now,
            "address": task["address"],
            "peer_id": task["peer_id"],
            "filename": task["filename"],
            "operation_id": task["operation_id"],
            "priority": task["priority"],
            "mode": task["mode"],
        }
        self.prune_jobs()
        await self.operations.record(
            task["id"], task["operation_id"], status="failed", error=error
        )
        self.notify()

    def bandwidth_limit(self, setting):
        """Return a limit from the settings in bytes per second."""
        limit = self.settings[setting]
        return None if limit is None else limit * MIB

    def _job_environment(self, kind, peer_id):
        if kind == "discover":
            return {"ONYX_IDENTITY_ID": self.security.identity()["fingerprint"]}

        environment = {
            "ONYX_DEVICE_NAME": self.settings["device_name"],
            "ONYX_RECEIVE_DIRECTORY": self.settings["receive_directory"],
            "ONYX_RESUME_DIRECTORY": str(self.resume_directory),
            **self.security.base_environment(),
        }

        if kind == "server":
            environment.update(self.security.server_environment())
            environment.update(self.integrity.environment())
            # The opposite direction of a speed test.
            environment["ONYX_SEND_LIMIT"] = str(self.bandwidth_limit("send_limit") or 0)
        elif kind == "link":
            environment.update(self.security.client_environment(peer_id))
            environment["ONYX_RECEIVE_LIMIT"] = str(self.bandwidth_limit("receive_limit") or 0)
        elif kind == "send":
            environment.update(self.security.client_environment(peer_id))

        limit = self.bandwidth_limit("receive_limit" if kind == "server" else "send_limit")
        environment["ONYX_BANDWIDTH_LIMIT"] = str(limit or 0)

        return environment

    def link_environment(self, peer_id):
        """Return what the engine needs for a session without files."""
        return self._job_environment("link", peer_id)

    async def watch_process(self, job_id, process):
        job = self.jobs[job_id]

        if not job["stop_requested"]:
            job["status"] = "running"

        self.notify()

        try:
            async for event in self.bridge.read_events(process):
                await self.handle_event(job_id, event)

        except Exception as error:
            logger.exception("Engine process monitoring failed")

            job["error"] = str(error)

            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass

            # Drain the pipe so process.wait() can finish if reading had paused.
            if process.stdout is not None:
                try:
                    while await process.stdout.read(65536):
                        pass
                except OSError:
                    logger.exception("Failed to drain engine stdout")

        finally:
            exit_code = await process.wait()

            job["exit_code"] = exit_code

            job["finished_at"] = datetime.now(UTC).isoformat()

            if job["stop_requested"]:
                job["status"] = "stopped"

            elif job.get("cancelled"):
                job["status"] = "cancelled"

            elif job.get("paused"):
                job["status"] = "paused"

            elif exit_code != 0 or job["error"]:
                job["status"] = "failed"

                if not job["error"]:
                    job["error"] = f"Engine exited with code {exit_code}"

            else:
                job["status"] = "completed"

            job["ready"] = False

            updated_transfers = self.transfer_manager.finish_job(
                job_id, job["error"] or "Process ended before transfer completed"
            )

            for transfer in updated_transfers:
                await self.persist_transfer(job_id, transfer)

            expired_requests = [
                key
                for key, request in self.pending_requests.items()
                if request["job_id"] == job_id
            ]

            for key in expired_requests:
                self.close_request(key, "interrupted")
            self.link.job_ended(job_id)

            for key, session in list(self.sessions.items()):
                if session["job_id"] == job_id:
                    del self.sessions[key]
                    self.incoming.finished(key)

            self.processes.pop(job_id, None)
            if job["kind"] == "send":
                task = self.queue.running.get(job_id)
                waiting = self.queue.finished(job)
                if waiting:
                    # Nothing was sent. The task is in the queue again.
                    del self.jobs[job_id]
                if task is not None and task["operation_id"] is not None:
                    await self.record_part(task, job, waiting)
            self.prune_jobs()

            if job["kind"] == "server":
                if job["stop_requested"]:
                    self.receiver.wake()
                else:
                    self.receiver.failed(
                        job["error"] or "The receiver stopped unexpectedly."
                    )

            self.notify()
            try:
                if job["kind"] in ("send", "server") and not self.closing:
                    await self.refresh_resume_entries()
            finally:
                self.tasks.pop(job_id, None)

    async def record_part(self, task, job, waiting):
        """Note the result of a transfer that belongs to an operation."""
        status, error = {
            "completed": ("completed", None),
            "cancelled": ("cancelled", None),
            "paused": ("paused", None),
            "stopped": ("cancelled" if job.get("cancel_requested") else "interrupted", None),
        }.get(job["status"], ("failed", job["error"]))
        keys = [
            transfer["resume_key"] for transfer in self.transfer_manager.get_transfers()
            if transfer["job_id"] == job["id"] and transfer["resume_key"]
            and transfer["status"] in ("paused", "interrupted")
        ]
        sent = sorted(task["sent"])
        if status == "paused" and not keys:
            # The session was paused between two files. The others have their own part.
            status = "completed" if self.operations.complete(task, sent) else "interrupted"
        if task["kind"] == "resume" and status != "completed" and task["resume_key"] not in keys:
            # The device was not even reached. The saved data can still be used.
            keys.append(task["resume_key"])
        await self.operations.record(
            task["id"], task["operation_id"],
            status="queued" if waiting else status, error=None if waiting else error,
            sent=sent, resume_keys=keys,
        )

    async def transfer_context(self, job, event):
        """Return what a new transfer entry gets from its task or session."""
        info = event.get("transfer")
        if info is None or f"{job['id']}:{info['id']}" in self.transfer_manager.transfers:
            return None
        if job["kind"] == "send":
            task = self.queue.running.get(job["id"])
            if task is None:
                return None
            paths = [path for path in task["paths"] if Path(path).name == info["filename"]]
            session = self.sessions.get(f"{job['id']}:{info.get('session_id')}")
            return {
                "operation_id": task["operation_id"],
                "mode": task["mode"],
                "exclusions": task["exclusions"],
                "queued_seconds": task["queued_seconds"],
            } | (session["context"] if session else {}) | (await asyncio.to_thread(source_details, paths[0]) if paths else {})
        session = self.sessions.get(f"{job['id']}:{info.get('session_id')}")
        return session["context"].copy() if session else None

    async def handle_event(self, job_id, event):
        event_type = event.get("event")

        job = self.jobs.get(job_id)
        if job is None or job.get("finished_at") is not None:
            return

        match event_type:
            case "server_started":
                # Incoming transfers can be turned off during startup.
                if not job["stop_requested"]:
                    job["ready"] = True
                    self.receiver.listening()

            case "server_stop_result":
                accepted = event["accepted"]
                if accepted:
                    job["stop_requested"] = True
                    job["status"] = "stopping"
                    job["ready"] = False

                response = self.server_stop_responses.get(event["request_id"])
                if response is not None and not response.done():
                    response.set_result(accepted)

            case "device_found":
                self.discovery.observe(event)
                return

            case "session_started":
                engine_id = event["session_id"]
                session_key = f"{job_id}:{engine_id}"
                self.sessions[session_key] = {
                    "id": session_key,
                    "job_id": job_id,
                    "engine_id": engine_id,
                    "direction": event["direction"],
                    "file_count": event["file_count"],
                    "peer": event["peer"],
                    "cancel_requested": False,
                    "pause_requested": False,
                    # Only the sender can resume a transfer, so only it can pause one.
                    "can_pause": False,
                    "awaiting_receiver": False,
                    "context": {},
                }

            case "session_awaiting_receiver":
                session = self.sessions.get(f"{job_id}:{event['session_id']}")
                if session is not None:
                    session["awaiting_receiver"] = event["awaiting"]

            case "files_selected":
                session = self.sessions.get(f"{job_id}:{event['session_id']}")
                if session is not None:
                    self.files_selected(job, session, event)

            case "link_request":
                # Reading the trust store must not delay other events.
                self.background(self.link.requested(job_id, event))
                return

            case "link_serving":
                self.link.served(job_id, event)

            case "file_request":
                self.background(self.file_requests.received(job_id, event))
                return

            case "transfer_started" if job["kind"] == "send":
                session = self.sessions.get(f"{job_id}:{event['transfer'].get('session_id')}")
                if session is not None:
                    session["can_pause"] = True

            case "transfer_completed" if job["kind"] == "send":
                self.queue.file_sent(job_id, event["transfer"]["filename"])

            case "transfer_paused":
                session = self.sessions.get(f"{job_id}:{event['transfer'].get('session_id')}")
                if session is not None:
                    session["paused_transfer"] = event["transfer"]

            case "transfer_cancelled":
                session_key = f"{job_id}:{event['transfer']['session_id']}"
                session = self.sessions.get(session_key)
                if session is not None:
                    session["cancelled_transfer"] = event["transfer"]
                return

            case "session_finished":
                engine_id = event["session_id"]
                session_key = f"{job_id}:{engine_id}"
                session = self.sessions.pop(session_key, None)
                self.incoming.finished(session_key)
                if session is not None and event["cancelled"]:
                    self.cancelled_sessions.append(session_key)
                    if job["kind"] == "send":
                        job["cancelled"] = True
                    info = session.get("cancelled_transfer")
                    if info is None:
                        # The session ended outside a file, for example between
                        # two verified files. Give it its own history entry.
                        direction = session["direction"]
                        info = {
                            "id": engine_id,
                            "session_id": engine_id,
                            "filename": job.get("filename") or (
                                "Outgoing session" if direction == "send" else "Incoming session"
                            ),
                            "direction": direction,
                            "peer": session["peer"],
                            "total_bytes": 0,
                        }
                    event = {"event": "transfer_cancelled", "transfer": info}

                elif session is not None and event["paused"]:
                    await self.withdraw_unstarted(session_key)
                    if job["kind"] == "send":
                        job["paused"] = True
                        rest = self.queue.session_paused(job_id, session.get("paused_transfer"))
                        if rest is not None:
                            self.operations.split(job_id, rest)

            case "incoming_request":
                request_key = f"{job_id}:{event['request_id']}"
                # The engine repeats a request after its location has changed.
                previous = self.pending_requests.get(request_key)

                request = {
                    "id": request_key,
                    "job_id": job_id,
                    "request_id": event["request_id"],
                    "session_id": f"{job_id}:{event['session_id']}",
                    "peer_id": event["peer_id"],
                    "filename": event["filename"],
                    "total_bytes": event["total_bytes"],
                    "resuming": event["resuming"],
                    "receive_directory": event["receive_directory"],
                    "files": event.get("files"),
                    # Whether the user can accept some of the files.
                    "selectable": event.get("selectable", False),
                    "taken_names": event["taken_names"],
                    # Every file goes to the subfolder for its type.
                    "subfolders": event.get("subfolders", []),
                    "file_count": None,
                    "saved_name": None,
                    # A Smart Folder Update lets the user choose an earlier version.
                    "update": False,
                    **event.get("folder", {}),
                    "notice": None,
                    "relocated": False,
                }
                self.pending_requests[request_key] = request
                request["status"] = self.incoming.arrived(request, previous)
                session = self.sessions.get(request["session_id"])
                if session is not None:
                    session["peer_id"] = event["peer_id"]
                    session["context"] = {
                        "offered_name": (
                            event["filename"] if request["file_count"] is not None else None
                        ),
                        "mode": "update" if request["update"] else None,
                    }

            case "request_closed":
                request_key = f"{job_id}:{event['request_id']}"

                self.close_request(request_key, event["decision"])
                self.link.closed(request_key)

            case "error":
                if event["context"] in ("connect", "busy"):
                    # Nothing was offered to the receiver.
                    job["unreachable"] = event["context"]

                # The receiver also reports errors of individual connections.
                if job["kind"] != "server" or event["context"] == "engine":
                    job["error"] = event["message"]

                else:
                    job["last_error"] = event["message"]

        context = await self.transfer_context(job, event)
        transfer = self.transfer_manager.handle_event(
            job_id, event, job.get("peer_id"), context
        )
        if transfer is not None:
            if transfer["peer_id"] and transfer["peer_name"] is None:
                await self.record_peer_name(transfer)
            await self.persist_transfer(job_id, transfer)

        self.notify()
        if event_type == "session_finished" and job["kind"] == "server":
            await self.refresh_resume_entries()

    def files_selected(self, job, session, event):
        """Remember that the receiver of several files has accepted only some of them."""
        counts = {
            key: event[key]
            for key in ("offered_files", "offered_bytes", "accepted_files", "accepted_bytes")
        }
        session["context"]["selection"] = counts
        session["file_count"] = event["accepted_files"]
        skipped = [file["name"] for file in event["skipped"]]
        if job["kind"] == "send":
            self.queue.files_skipped(job["id"], skipped)
            self.operations.files_skipped(self.queue.running.get(job["id"]), skipped)
        self.selections.append(counts | {
            "id": session["id"],
            "direction": session["direction"],
            "peer_id": job.get("peer_id") or session.get("peer_id"),
            "skipped": skipped,
            "selected_at": datetime.now(UTC).isoformat(),
        })

    def close_request(self, request_key, decision):
        request = self.pending_requests.pop(request_key, None)
        if request is not None and decision in (
            "rejected", "expired", "interrupted", "cancelled"
        ):
            self.request_results.append(
                {
                    "id": request_key,
                    "filename": request["filename"],
                    "decision": decision,
                }
            )

    def prune_jobs(self):
        finished = [
            job for job in self.jobs.values() if job["id"] not in self.processes
        ]
        if len(finished) <= RECENT_JOB_LIMIT:
            return

        # The receiver and discovery controls use the latest job of each kind.
        latest_controls = {
            job["kind"]: job["id"]
            for job in finished
            if job["kind"] in ("server", "discover")
        }
        keep = set(latest_controls.values())
        ordered = sorted(finished, key=lambda job: job["finished_at"])
        for job in reversed(ordered):
            if job["id"] in keep:
                continue
            if len(keep) < RECENT_JOB_LIMIT:
                keep.add(job["id"])
            else:
                del self.jobs[job["id"]]

    async def record_peer_name(self, transfer):
        live = self.transfer_manager.transfers[transfer["id"]]
        try:
            peer = await asyncio.to_thread(self.security.get_peer, transfer["peer_id"])
            transfer["peer_name"] = live["peer_name"] = peer["name"]
        except (ValueError, OSError, KeyError, TypeError):
            # Keep the recorded network address when a trusted name is unavailable.
            logger.warning("Could not read the transfer's peer name", exc_info=True)

    async def persist_transfer(self, job_id, transfer):
        transfer_id = transfer["id"]
        terminal = transfer["status"] != "active"
        while True:
            try:
                saved = await asyncio.to_thread(self.database.save_transfer, transfer)
            except (sqlite3.Error, OSError) as error:
                if self.jobs[job_id].get("storage_error") != str(error):
                    logger.exception("Failed to persist transfer history")
                self.jobs[job_id]["storage_error"] = str(error)
                if not terminal or self.closing:
                    return
                self.notify()
                # Backpressure bounds unwritten terminal events per engine process.
                await asyncio.sleep(1)
            else:
                self.jobs[job_id].pop("storage_error", None)
                if not saved:
                    # SQLite already has the final record for this late event.
                    del self.transfer_manager.transfers[transfer_id]
                elif terminal:
                    self.transfer_manager.mark_persisted(transfer_id)
                    self.history_revision += 1
                return

    async def withdraw_unstarted(self, session_key):
        for transfer_id in self.transfer_manager.withdraw(session_key):
            try:
                await asyncio.to_thread(self.database.withdraw_transfer, transfer_id)
            except (sqlite3.Error, OSError):
                # The next start of the application marks it as interrupted.
                logger.exception("Failed to update transfer history")

    async def get_history(self, limit=50, offset=0, **filters):
        aliases = self.profiles.with_alias(filters.get("search", ""))
        return await asyncio.to_thread(
            self.database.get_history, limit, offset, aliases=aliases, **filters
        )

    def read_history(self, **filters):
        aliases = self.profiles.with_alias(filters.get("search", ""))
        return self.database.read_history(aliases=aliases, **filters)

    async def history_source(self, transfer_id):
        """Return whether a sent file or folder can be sent again."""
        entry = await asyncio.to_thread(self.database.get_transfer, transfer_id)
        if entry is None or entry["direction"] != "send":
            raise LookupError("This transfer is no longer in the history")

        def check():
            is_folder = entry["file_count"] is not None
            result = {
                "path": entry["source"], "is_folder": is_folder,
                "available": False, "changed": None,
            }
            if entry["source"] is None:
                return result
            path = Path(entry["source"])
            try:
                status = path.stat()
            except OSError:
                return result
            if is_folder:
                # Only a new scan could tell what has changed inside.
                return result | {"available": path.is_dir()}
            changed = status.st_size != entry["total_bytes"]
            if not changed and entry["source_modified"] is not None:
                changed = abs(status.st_mtime - entry["source_modified"]) > 0.001
            return result | {"available": path.is_file(), "changed": changed}

        return await asyncio.to_thread(check) | {
            "peer_id": entry["peer_id"], "total_bytes": entry["total_bytes"],
            "mode": entry["mode"], "exclusions": entry["exclusions"],
        }

    async def delete_history_entry(self, transfer_id):
        """Delete an entry of the history, but never the file that it describes."""
        entry = await asyncio.to_thread(self.database.get_transfer, transfer_id)
        if entry is None:
            raise LookupError("This transfer is no longer in the history")
        if entry["resume_key"] in self.resume_entries:
            raise RuntimeError("Discard the saved data of this transfer first.")
        if not await asyncio.to_thread(self.database.delete_transfer, transfer_id):
            raise RuntimeError("This transfer has not finished yet.")
        if entry["direction"] == "receive" and entry["file_count"] is not None:
            await self.integrity.forget(entry["resume_key"])
        self.history_revision += 1
        self.notify()

    async def update_settings(self, settings):
        async with self.lock:

            async def commit():
                merged = self.settings | settings
                await asyncio.to_thread(self.database.update_settings, merged)
                receiver_changed = (
                    merged["incoming_transfers"] != self.settings["incoming_transfers"]
                )
                limit_changed = merged["send_limit"] != self.settings["send_limit"]
                self.settings = merged
                if limit_changed:
                    await self.limit_active_sends()
                self.queue.wake()
                if receiver_changed:
                    self.receiver.reset()
                else:
                    self.receiver.wake()
                await self.pairing.configure()
                self.notify()
                return {"settings": deepcopy(self.settings)}

            return await self._finish_operation(commit())

    @staticmethod
    async def _finish_operation(operation):
        task = asyncio.create_task(operation)
        try:
            return await asyncio.shield(task)
        except asyncio.CancelledError:
            await task
            raise

    def server_job(self):
        return next(
            (
                self.jobs[job_id]
                for job_id in self.processes
                if self.jobs[job_id]["kind"] == "server"
            ),
            None,
        )

    async def limit_active_sends(self):
        async def configure(process):
            try:
                async with asyncio.timeout(5):
                    await self.bridge.configure(
                        process,
                        self.settings["device_name"],
                        self.settings["receive_directory"],
                        self.bandwidth_limit("send_limit"),
                    )
            except ConnectionError:
                logger.info("The engine finished before it received the new limit")
            except OSError:
                logger.warning("Unable to limit an active transfer", exc_info=True)

        await asyncio.gather(*(
            configure(process) for job_id, process in self.processes.items()
            if self.jobs[job_id]["kind"] == "send"
        ))

    def receiver_settings(self):
        return {
            "device_name": self.settings["device_name"],
            "receive_directory": self.settings["receive_directory"],
            "bandwidth_limit": self.bandwidth_limit("receive_limit"),
            # Zero stands for no limit.
            "opposite_limit": self.bandwidth_limit("send_limit") or 0,
        }

    async def configure_receiver(self, job):
        settings = self.receiver_settings()
        async with asyncio.timeout(5):
            await self.bridge.configure(self.processes[job["id"]], **settings)
        # Sessions that have already started keep their own directory.
        job["effective_settings"] = settings

    async def start_receiver(self):
        self.receiver.starting()
        try:
            return await self._start_job("server", ["server"])
        except Exception as error:
            self.receiver.failed(str(error))
            self.notify()
            raise

    async def drain_receiver(self, job):
        async with asyncio.timeout(5):
            await self.bridge.send_stop(self.processes[job["id"]], uuid4().hex, drain=True)
        # The engine exits by itself once its active transfers have finished.
        job["stop_requested"] = True
        job["status"] = "stopping"
        job["ready"] = False
        self.notify()

    async def restart_server(self):
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            if not self.settings["incoming_transfers"]:
                raise RuntimeError("Incoming transfers are turned off.")
            if self.server_job() is not None:
                raise RuntimeError("The receiver is already running.")

            async def restart():
                self.receiver.reset()
                return await self.start_receiver()

            return await self._finish_operation(restart())

    async def discover(self):
        return await self.start_job("discover", ["discover"])

    def discovery_configuration(self):
        if self.closing or not self.settings["automatic_discovery"]:
            return None
        job = self.server_job()
        receiver_available = job is not None and job["ready"]
        return self.settings["device_name"], receiver_available, self.pairing.available

    def new_tasks(
        self, address, files, folders, peer, *, folder_mode=None, exclusions=None, **details
    ):
        """Send the files in one session and every folder in its own."""
        new_task = self.queue.new_task
        tasks = [new_task("files", address, peer, files, **details)] if files else []
        return tasks + [
            new_task(
                "folder", address, peer, [folder], mode=folder_mode, exclusions=exclusions,
                **details,
            )
            for folder in folders
        ]

    async def send_files(
        self, address, files, folders, peer_id, *, priority=None, update=False, exclusions=None
    ):
        """Send to a device at a certain address. Sessions above the limit wait."""
        async with self.lock:
            peer = await asyncio.to_thread(self.security.get_peer, peer_id)
            tasks = self.new_tasks(
                address, files, folders, peer,
                priority=priority or self.profiles.get(peer_id)["priority"],
                folder_mode="update" if update else None, exclusions=exclusions,
            )
            return await self._finish_operation(self.queue.add(tasks))

    def known_address(self, peer_id):
        """Return where a device is now or was last, or nothing."""
        devices = [device for device in self.get_devices() if device["peer_id"] == peer_id]
        devices.sort(key=lambda device: not device["receiver_available"])
        for address in (
            *(device["address"] for device in devices), self.profiles.get(peer_id)["address"]
        ):
            try:
                return validate_address(address)
            except (AttributeError, ValueError):
                continue
        return None

    async def send(
        self, recipients, files, folders, *, priority=None, update=False, exclusions=None
    ):
        """Send one selection to every recipient. They do not depend on each other.

        A device that is away keeps its transfers in the queue. Returns the job IDs and
        the ID of the operation that groups them if there are several recipients.
        """
        async with self.lock:
            tasks = []
            for peer_id in recipients:
                peer = await asyncio.to_thread(self.security.get_peer, peer_id)
                address = self.known_address(peer_id)
                if address is None and not self.settings["automatic_discovery"]:
                    raise ValueError(
                        f"No address is known for {self.profiles.label(peer_id)}. "
                        "Use Connect by IP in Devices first."
                    )
                tasks += self.new_tasks(
                    address, files, folders, peer,
                    priority=priority or self.profiles.get(peer_id)["priority"],
                    folder_mode="update" if update else None, exclusions=exclusions,
                )

            async def start():
                if len(recipients) < 2:
                    return await self.queue.enqueue(tasks), None
                operation = self.operations.create(tasks, recipients)
                try:
                    await self.operations.save(operation)
                    job_ids = await self.queue.enqueue(tasks)
                except BaseException:
                    for part in operation["parts"].values():
                        part["status"] = "failed"
                    await self.operations.remove(operation["id"])
                    raise
                await self.operations.limit()
                return job_ids, operation["id"]

            return await self._finish_operation(start())

    def clean_partial_folders(self):
        """Delete discarded and expired folders in the background.

        A large folder takes longer than the user interface waits for an answer.
        """
        self.clean_requested = True
        if not self.closing and (self.cleaning is None or self.cleaning.done()):
            self.cleaning = asyncio.create_task(self._clean_partial_folders())

    async def _clean_partial_folders(self):
        while self.clean_requested:
            self.clean_requested = False
            try:
                await self.bridge.storage(["resume-clean"], self.resume_directory, timeout=None)
            except (OSError, RuntimeError):
                logger.warning("Could not clean up partial folders", exc_info=True)

    async def refresh_resume_entries(self):
        async with self.resume_scan_lock:
            paused = self.transfer_manager.paused()
            try:
                events = await self.bridge.storage(["resume-list"], self.resume_directory)
                entries = {
                    event["metadata"]["key"]: {
                        **event["metadata"], "source_available": event["source_available"]
                    }
                    for event in events if event["event"] == "resume_entry"
                }
                outgoing = [key for key, entry in entries.items() if entry["address"] is not None]
                if outgoing:
                    completed = sorted(await asyncio.to_thread(
                        self.database.completed_outgoing_keys, outgoing
                    ))
                    for key in completed:
                        entries.pop(key)
                    # Keep each storage command below the Windows command-line limit.
                    for start in range(0, len(completed), 128):
                        try:
                            await self.bridge.storage(
                                ["resume-discard", *completed[start:start + 128]], self.resume_directory
                            )
                        except (OSError, RuntimeError):
                            logger.warning("Could not clean up completed transfers", exc_info=True)
            except (OSError, RuntimeError, sqlite3.Error) as error:
                self.resume_error = str(error)
            else:
                self.resume_entries = entries
                self.resume_error = None
                await self.review_paused(paused)
            self.notify()

    def resume_saved(self, key):
        """Whether a transfer can still be resumed. The list omits transfers in use."""
        return key in self.resume_entries or any(
            (self.resume_directory / f"{key}{suffix}").exists()
            for suffix in (".json", ".acknowledged")
        )

    async def review_paused(self, transfers):
        """Correct paused transfers whose data has expired in the meantime."""
        for transfer in transfers:
            if not self.resume_saved(transfer["resume_key"]):
                await self.end_pause(
                    transfer["id"], "interrupted", "The saved data is no longer available."
                )

    async def end_pause(self, transfer_id, status, error=None):
        try:
            await asyncio.to_thread(self.database.end_pause, transfer_id, status, error)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to update transfer history")
            return
        self.transfer_manager.end_pause(transfer_id, status, error)
        self.history_revision += 1

    async def restore_paused(self):
        """Show the transfers again that were paused when the application closed."""
        if self.resume_error:
            return
        try:
            rows = await asyncio.to_thread(self.database.paused_transfers)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read paused transfers")
            return
        for row in rows:
            entry = self.resume_entries.get(row["resume_key"])
            if entry is not None:
                self.transfer_manager.restore_paused(row, entry["peer_id"])
            else:
                await self.review_paused([row])

    def resume_busy(self, key):
        return self.queue.resumes(key) or any(
            self.jobs[job_id].get("resume_key") == key for job_id in self.processes
        )

    async def resume_transfer(self, key):
        async with self.lock:
            return await self._resume_transfer(key)

    async def _resume_transfer(self, key):
        await self.queue.take_returned()
        if self.resume_busy(key):
            raise RuntimeError("The transfer is already being resumed or in the queue")
        await self.refresh_resume_entries()
        if self.resume_error:
            raise OSError(self.resume_error)
        entry = self.resume_entries.get(key)
        if entry is None or entry["address"] is None:
            raise LookupError("No outgoing partial transfer is available")
        source = Path(entry["location"])
        is_folder = entry.get("folder") is not None
        if not entry.get("awaiting_receipt") and not await asyncio.to_thread(
            source.is_dir if is_folder else source.is_file
        ):
            kind = "folder" if is_folder else "file"
            raise ValueError(f"Source {kind} is missing or unavailable")
        peer_id = entry["peer_id"]
        address = validate_address(entry["address"])
        for device in self.get_devices():
            if device["peer_id"] != peer_id or not device["receiver_available"]:
                continue
            try:
                address = validate_address(device["address"])
            except ValueError:
                continue
            break
        peer = await asyncio.to_thread(self.security.get_peer, peer_id)
        previous = await asyncio.to_thread(self.database.last_attempt, key) or {}
        operation_id = previous.get("operation_id")
        if operation_id not in self.operations.operations:
            operation_id = None
        task = self.queue.new_task(
            "resume", address, peer, [entry["location"]],
            resume_key=key,
            filename=entry["filename"],
            file_count=(entry.get("folder") or {}).get("files"),
            mode=previous.get("mode"),
            operation_id=operation_id,
            priority=self.profiles.get(peer_id)["priority"],
        )

        async def resume():
            operation = self.operations.operations.get(operation_id)
            parts = dict(operation["parts"]) if operation else None
            self.operations.resume(task)
            try:
                job_id, = await self.queue.add([task])
            except BaseException:
                if operation:
                    operation["parts"] = parts
                raise
            if operation:
                # A task that waits in the queue has not been recorded yet.
                await self.operations.save(operation)
            if rest := self.queue.rest_of(key):
                await self.queue.release(rest)
                await self.mark_parts(rest, "queued")
            return job_id

        return await self._finish_operation(resume())

    async def mark_parts(self, tasks, status, error=None):
        for task in tasks:
            await self.operations.record(
                task["id"], task["operation_id"], status=status, error=error
            )

    async def resume_queued(self, task_id):
        async with self.lock:
            await self.queue.take_returned()
            task = self.queue.find(task_id)
            if self.closing or task["state"] != "paused":
                raise RuntimeError("The transfer is already in the queue")

            async def release():
                await self.queue.release([task])
                await self.mark_parts([task], "queued")

            await self._finish_operation(release())

    async def _remove_queued(self, tasks):
        await self.queue.remove(tasks)
        await self.mark_parts(tasks, "cancelled")

    async def remove_queued(self, task_id):
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            await self.queue.take_returned()
            await self._finish_operation(self._remove_queued([self.queue.find(task_id)]))

    async def clear_queue(self):
        """Cancel everything that waits to start. Paused transfers stay."""
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            await self.queue.take_returned()
            waiting = [task for task in self.queue.tasks if task["state"] == "queued"]
            await self._finish_operation(self._remove_queued(waiting))
            return len(waiting)

    async def prioritize_queued(self, task_id, priority):
        async with self.lock:
            await self.queue.take_returned()
            await self._finish_operation(self.queue.prioritize(task_id, priority))

    async def move_queued(self, task_id, direction):
        async with self.lock:
            await self.queue.take_returned()
            await self._finish_operation(self.queue.move(task_id, direction))

    async def cancel_operation(self, operation_id):
        """Cancel every unfinished transfer of an operation."""
        async with self.lock:
            await self.queue.take_returned()
            parts = self.operations.find(operation_id)["parts"]
            unfinished = {
                task_id: part for task_id, part in parts.items() if part["status"] in UNFINISHED
            }
            queued = [task for task in self.queue.tasks if task["id"] in unfinished]
            running = [task_id for task_id in unfinished if task_id in self.processes]
            for job_id in running:
                # From now on, no transfer returns to the queue.
                self.jobs[job_id]["cancel_requested"] = True
            if queued:
                await self._finish_operation(self._remove_queued(queued))
            keys = [
                key for part in unfinished.values() if part["status"] == "paused"
                for key in part["resume_keys"]
            ]
            sessions = {
                job_id: [
                    key for key, session in self.sessions.items() if session["job_id"] == job_id
                ]
                for job_id in running
            }

        async def cancel(job_id, session_keys):
            if not session_keys:
                # The engine is still connecting.
                await self.stop_job(job_id)
            for key in session_keys:
                try:
                    await self.cancel_session(key)
                except (ValueError, RuntimeError):
                    # It has just finished.
                    continue

        # One slow device must not delay the others.
        await asyncio.gather(*(cancel(*session) for session in sessions.items()))
        for key in keys:
            try:
                await self.discard_transfer(key)
            except LookupError:
                await self.operations.cancelled(key)

    async def retry_operation(self, operation_id, peer_id):
        """Send again to one device what it has not received.

        Saved data is resumed, which also settles a transfer whose confirmation was lost.
        """
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            operation = self.operations.find(operation_id)
            parts = {
                task_id: part for task_id, part in operation["parts"].items()
                if part["peer_id"] == peer_id and part["status"] in RETRYABLE
            }
            if not parts:
                raise RuntimeError("There is nothing to send to this device again.")
            await self.refresh_resume_entries()
            peer = await asyncio.to_thread(self.security.get_peer, peer_id)
            planned = []
            for task_id, part in parts.items():
                keys = [key for key in part["resume_keys"] if key in self.resume_entries]
                resumed = [self.resume_entries[key]["filename"] for key in keys]
                paths = self.operations.unsent(part, resumed)
                for path in paths:
                    if not await asyncio.to_thread(Path(path).exists):
                        raise ValueError(f"{Path(path).name} is no longer available")
                folders = [
                    path for path in paths if await asyncio.to_thread(Path(path).is_dir)
                ]
                tasks = self.new_tasks(
                    self.known_address(peer_id),
                    [path for path in paths if path not in folders], folders, peer,
                    priority=self.profiles.get(peer_id)["priority"],
                    operation_id=operation_id, folder_mode=part["mode"],
                    exclusions=part.get("exclusions"),
                )
                planned.append((task_id, keys, tasks))

            async def start(task_id, keys, tasks):
                for key in keys:
                    await self._resume_transfer(key)
                for task in tasks:
                    self.operations.take_files(task_id, task)
                    self.operations.add_part(task)
                await self.operations.save(operation)
                try:
                    if tasks:
                        await self.queue.enqueue(tasks)
                except Exception as error:
                    # The parts can be sent again later, for example when the queue has space.
                    await self.mark_parts(tasks, "failed", error=str(error))
                    raise

            # Nothing starts before all sources were found.
            for plan in planned:
                await self._finish_operation(start(*plan))

    async def remove_operation(self, operation_id):
        async with self.lock:
            await self._finish_operation(self.operations.remove(operation_id))

    async def discard_transfer(self, key):
        async with self.lock:
            if self.closing or self.resume_busy(key):
                raise RuntimeError("The partial transfer is in use")

            async def discard():
                await self.queue.take_returned()
                await self.refresh_resume_entries()
                if self.resume_error:
                    raise OSError(self.resume_error)
                if key not in self.resume_entries:
                    raise LookupError("Partial transfer is no longer available")
                paused = [
                    transfer["id"] for transfer in self.transfer_manager.paused()
                    if transfer["resume_key"] == key
                ]
                try:
                    await self.bridge.storage(["resume-discard", key], self.resume_directory)
                    for transfer_id in paused:
                        await self.end_pause(transfer_id, "cancelled")
                    if rest := self.queue.rest_of(key):
                        await self._remove_queued(rest)
                    await self.operations.cancelled(key)
                finally:
                    await self.refresh_resume_entries()
                    self.clean_partial_folders()

            await self._finish_operation(discard())

    async def stop_job(self, job_id):
        process = self.processes.get(job_id)
        task = self.tasks.get(job_id)

        if process is None or task is None:
            return

        job = self.jobs[job_id]

        if job["finished_at"] is None:
            job["stop_requested"] = True
            job["status"] = "stopping"
            self.notify()
            if process.stdin is not None:
                process.stdin.close()

        try:
            await asyncio.wait_for(asyncio.shield(task), timeout=5)

        except TimeoutError:
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass

            await asyncio.shield(task)

    async def _stop_server(self):
        async with self.server_stop_lock:
            job = self.server_job()
            if job is None:
                return

            process = self.processes[job["id"]]
            watcher = self.tasks[job["id"]]
            request_id = uuid4().hex
            response = asyncio.get_running_loop().create_future()
            self.server_stop_responses[request_id] = response

            try:
                async with asyncio.timeout(5):
                    await self.bridge.send_stop(process, request_id)
                    await asyncio.wait(
                        (response, watcher), return_when=asyncio.FIRST_COMPLETED
                    )
                    if not response.done():
                        raise OSError("Server exited before answering the stop request")
                    if not response.result():
                        raise RuntimeError(
                            "Wait for active incoming transfers to finish."
                        )

                    await asyncio.shield(watcher)
            except OSError:
                # A failed or draining receiver may exit before it answers.
                if process.returncode is None:
                    raise
                async with asyncio.timeout(5):
                    await asyncio.shield(watcher)
            finally:
                del self.server_stop_responses[request_id]

    async def change_peer(self, operation, *args, fingerprint, revoke=False):
        async with self.lock:
            if self.pairing.committing(fingerprint.lower()):
                raise RuntimeError("Wait for the LAN pairing confirmation to finish.")
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            if revoke and any(
                self.jobs[job_id]["kind"] == "send" for job_id in self.processes
            ):
                raise RuntimeError(
                    "Wait for active transfers to finish before removing trust."
                )

            async def commit():
                # The receiver reads the saved peers for each new connection. A
                # new peer needs no restart, but revoking one must also rule out
                # connections that were authenticated earlier.
                if revoke:
                    await self._stop_server()
                result = await asyncio.to_thread(operation, *args)
                if revoke:
                    await self.drop_queued(fingerprint.lower())
                    # Its permissions, alias and groups must not outlive the trust.
                    self.direct.verified.pop(fingerprint.lower(), None)
                    await self.link.forget(fingerprint.lower())
                    await self.file_requests.forget(fingerprint.lower())
                    await self.profiles.forget(fingerprint.lower())
                else:
                    await self.profiles.paired(result["fingerprint"], result["name"])
                self.trust_revision += 1
                self.notify()
                return result

            # Keep the trust lock until disk writes finish, even if the request is cancelled.
            return await self._finish_operation(commit())

    async def drop_queued(self, fingerprint):
        """Nothing waits for a device that is no longer trusted."""
        try:
            await self.queue.take_returned()
            dropped = [task for task in self.queue.tasks if task["peer_id"] == fingerprint]
            if dropped:
                await self.queue.remove(dropped)
        except (sqlite3.Error, OSError):
            # They cannot start without trust and fail with this reason instead.
            logger.exception("Failed to update the transfer queue")
            return
        for task in dropped:
            await self.record_unstarted(
                task, "Trust in this device was removed before the transfer."
            )

    async def change_profile(self, fingerprint, changes):
        async with self.lock:
            peer = await asyncio.to_thread(self.security.get_peer, fingerprint)
            if fingerprint not in self.profiles.names:
                raise ValueError("Device is not paired")
            if changes.get("auto_accept") and peer.get("pairing_unconfirmed"):
                raise RuntimeError("Confirm the pairing of this device first.")
            return await self._finish_operation(self.profiles.update(fingerprint, changes))

    async def save_group(self, name, members, group_id=None):
        async with self.lock:
            return await self._finish_operation(
                self.profiles.save_group(name, members, group_id)
            )

    async def delete_group(self, group_id):
        async with self.lock:
            await self._finish_operation(self.profiles.delete_group(group_id))

    def get_devices(self):
        return self.discovery.devices()

    def devices_changed(self):
        addresses = {}
        for device in self.get_devices():
            addresses.setdefault(device["peer_id"], []).append(device["address"])
        for fingerprint, found in addresses.items():
            # A device with several addresses keeps the one that is already known.
            known = self.profiles.get(fingerprint)["address"]
            self.profiles.seen(fingerprint, known if known in found else found[0])
        self.queue.wake()
        self.notify()

    def snapshot(self):
        return {
            "jobs": deepcopy(list(self.jobs.values())),
            "devices": self.get_devices(),
            "pairing": self.pairing.snapshot(),
            "receiver": self.receiver.snapshot(),
            "trust_revision": self.trust_revision,
            "history_revision": self.history_revision,
            "transfers": self.transfer_manager.get_transfers(),
            "sessions": [
                {
                    key: value for key, value in session.items()
                    if key not in ("cancelled_transfer", "paused_transfer", "context", "peer_id")
                }
                for session in self.sessions.values()
            ],
            "queue": self.queue.snapshot(),
            "operations": self.operations.snapshot(),
            "connection": self.direct.snapshot(),
            "auto_accepted": deepcopy(list(self.incoming.accepted)),
            "selections": deepcopy(list(self.selections)),
            "link": self.link.snapshot(),
            "file_requests": self.file_requests.snapshot(),
            "integrity": self.integrity.snapshot(),
            "presets": self.presets.snapshot(),
            **self.profiles.snapshot(),
            "resume_entries": [
                {
                    "id": item["key"], "filename": item["filename"], "peer_id": item["peer_id"],
                    "direction": "send" if item["address"] is not None else "receive",
                    "total_bytes": item["total_bytes"], "offset": item["offset"],
                    "busy": self.resume_busy(item["key"]),
                    "source_available": item["source_available"],
                    "awaiting_receipt": item.get("awaiting_receipt", False),
                    "file_count": (item.get("folder") or {}).get("files"),
                    "files_done": (item.get("folder") or {}).get("files_done"),
                }
                for item in self.resume_entries.values()
            ],
            "resume_error": self.resume_error,
            "settings": deepcopy(self.settings),
            "pending_requests": deepcopy(list(self.pending_requests.values())),
            "request_results": deepcopy(list(self.request_results)),
        }

    def subscribe(self):
        signal = asyncio.Event()

        self.subscribers.add(signal)

        signal.set()

        return signal

    def unsubscribe(self, signal):
        self.subscribers.discard(signal)

    def notify(self):
        for signal in self.subscribers:
            signal.set()

    async def prepare_desktop_shutdown(self, force):
        async with self.lock:
            if self.closing:
                return

            if not force:
                if any(
                    self.jobs[job_id]["kind"] == "send" for job_id in self.processes
                ):
                    raise RuntimeError("Transfers are still in progress")
                # The engine checks its own workers, including the interval before
                # an incoming request or a transfer is visible in the API snapshot.
                await self._stop_server()

            self.closing = True

    async def close(self):
        async with self.lock:
            self.closing = True
            if self.cleaning is not None:
                # The rest is deleted after the next start.
                self.cleaning.cancel()
            job_ids = list(self.processes)
            finishing = [
                task for job_id, task in self.tasks.items() if job_id not in self.processes
            ]

        await asyncio.gather(
            self.link.close(),
            self.integrity.cancel(),
            self.file_requests.close(),
            self.discovery.close(),
            self.direct.close(),
            self.pairing.close(),
            self.incoming.close(),
            self.receiver.close(),
            *finishing,
            *(self.stop_job(job_id) for job_id in job_ids),
        )
        await self.queue.close()
        await self.profiles.close()
        await asyncio.gather(*self.background_tasks, return_exceptions=True)
        if self.cleaning is not None:
            await asyncio.gather(self.cleaning, return_exceptions=True)

    async def cancel_session(self, session_key):
        async with self.lock:
            if session_key in self.cancelled_sessions:
                return "cancelled"
            session = self.sessions.get(session_key)
            if session is None:
                raise ValueError("Transfer session is no longer active")
            if session["cancel_requested"]:
                return "submitted"
            process = self.processes.get(session["job_id"])
            if self.closing or process is None:
                raise RuntimeError("The session engine is unavailable")

            async def submit():
                session["cancel_requested"] = True
                self.notify()
                try:
                    async with asyncio.timeout(5):
                        await self.bridge.cancel_session(process, session["engine_id"])
                except OSError:
                    session["cancel_requested"] = False
                    self.notify()
                    if session_key not in self.cancelled_sessions:
                        raise
                    return "cancelled"
                return "submitted"

            return await self._finish_operation(submit())

    async def pause_session(self, session_key):
        async with self.lock:
            session = self.sessions.get(session_key)
            if session is None:
                raise ValueError("Transfer session is no longer active")
            if session["cancel_requested"]:
                raise RuntimeError("Session cancellation is in progress")
            if not session["can_pause"]:
                raise RuntimeError("Only the sender can pause a transfer that has started")
            process = self.processes.get(session["job_id"])
            if self.closing or process is None:
                raise RuntimeError("The session engine is unavailable")
            if session["pause_requested"]:
                return "submitted"

            async def submit():
                session["pause_requested"] = True
                self.notify()
                try:
                    async with asyncio.timeout(5):
                        await self.bridge.pause_session(process, session["engine_id"])
                except OSError:
                    session["pause_requested"] = False
                    self.notify()
                    raise
                return "submitted"

            return await self._finish_operation(submit())

    def _open_request(self, request_key):
        """Return a request that still needs an answer, and its engine process."""
        request = self.pending_requests.get(request_key)

        if request is None:
            raise ValueError("Incoming request not found or expired")

        if request["status"] != "pending":
            raise RuntimeError("Request already answered")

        session = self.sessions.get(request.get("session_id"))
        if session is not None and session["cancel_requested"]:
            raise RuntimeError("Session cancellation is in progress")

        process = self.processes.get(request["job_id"])

        if process is None:
            raise RuntimeError("Server process unavailable")

        return request, process

    async def relocate_request(self, request_key, receive_directory):
        """Save one incoming transfer in another directory than the usual one."""
        async with self.lock:
            request, process = self._open_request(request_key)
            if request["resuming"]:
                raise RuntimeError("A resumed transfer keeps its folder")
            # The engine answers with the updated request.
            await self.bridge.relocate(process, request["request_id"], receive_directory)

    async def get_received(self, transfer_id):
        return await asyncio.to_thread(self.database.get_received, transfer_id)

    async def folder_versions(self, request_key):
        request, _ = self._open_request(request_key)
        return await self.incoming.folder_versions(request) if request["update"] else []

    async def approve_request(self, request_key, accept, base=None, files=None):
        """Answer a request. A Smart Folder Update can use a local folder as its base.

        If the sender supports it, several files can be accepted in part.
        """
        async with self.lock:
            request, process = self._open_request(request_key)
            if base is not None and not request["update"]:
                raise RuntimeError("Only a Smart Folder Update can use an earlier version")
            if files is not None:
                if not accept or not request["selectable"]:
                    raise RuntimeError("This transfer can only be accepted as a whole")
                files = sorted(set(files))
                if not files or files[0] < 0 or files[-1] >= len(request["files"]):
                    raise RuntimeError("The selected files do not belong to this transfer")

            request["status"] = "responded"
            if accept:
                # The session can already end while the answer is written.
                self.incoming.reserve(request, files=files)

            try:
                await self.bridge.send_decision(
                    process, request["request_id"], accept, base, files
                )

            except (OSError, RuntimeError):
                self.incoming.withdraw(request)
                request["status"] = "pending"
                raise

            finally:
                self.notify()
