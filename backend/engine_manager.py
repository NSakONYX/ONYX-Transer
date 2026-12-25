import asyncio
import logging
import sqlite3
from collections import deque
from copy import deepcopy
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

from .config import DATA_DIRECTORY, validate_address
from .discovery import Discovery
from .engine_bridge import EngineBridge
from .pairing import Pairing
from .receiver import Receiver
from .transfer_manager import TransferManager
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
        self.trust_revision = 0
        self.history_revision = 0

        self.processes = {}
        self.tasks = {}

        self.subscribers = set()

        self.lock = asyncio.Lock()
        self.server_stop_lock = asyncio.Lock()
        self.server_stop_responses = {}
        self.closing = False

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
                filename=task["filename"] if len(arguments) == 3 else None,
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

    def record_unstarted(self, task, error):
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
        }
        self.prune_jobs()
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
        elif kind == "send":
            environment.update(self.security.client_environment(peer_id))

        limit = self.bandwidth_limit("receive_limit" if kind == "server" else "send_limit")
        environment["ONYX_BANDWIDTH_LIMIT"] = str(limit or 0)

        return environment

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

            for key, session in list(self.sessions.items()):
                if session["job_id"] == job_id:
                    del self.sessions[key]

            self.processes.pop(job_id, None)
            if job["kind"] == "send" and self.queue.finished(job):
                # Nothing was sent. The task is in the queue again.
                del self.jobs[job_id]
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
                }

            case "session_awaiting_receiver":
                session = self.sessions.get(f"{job_id}:{event['session_id']}")
                if session is not None:
                    session["awaiting_receiver"] = event["awaiting"]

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
                        self.queue.session_paused(job_id, session.get("paused_transfer"))

            case "incoming_request":
                request_key = f"{job_id}:{event['request_id']}"
                # The engine repeats a request after its location has changed.
                previous = self.pending_requests.get(request_key)

                self.pending_requests[request_key] = {
                    "id": request_key,
                    "job_id": job_id,
                    "request_id": event["request_id"],
                    "session_id": f"{job_id}:{event['session_id']}",
                    "peer_id": event["peer_id"],
                    "filename": event["filename"],
                    "total_bytes": event["total_bytes"],
                    "status": previous["status"] if previous else "pending",
                    "resuming": event["resuming"],
                    "receive_directory": event["receive_directory"],
                    "files": event.get("files"),
                    "taken_names": event["taken_names"],
                    "file_count": None,
                    "saved_name": None,
                    **event.get("folder", {}),
                }

            case "request_closed":
                request_key = f"{job_id}:{event['request_id']}"

                self.close_request(request_key, event["decision"])

            case "error":
                if event["context"] in ("connect", "busy"):
                    # Nothing was offered to the receiver.
                    job["unreachable"] = event["context"]

                # The receiver also reports errors of individual connections.
                if job["kind"] != "server" or event["context"] == "engine":
                    job["error"] = event["message"]

                else:
                    job["last_error"] = event["message"]

        transfer = self.transfer_manager.handle_event(job_id, event, job.get("peer_id"))
        if transfer is not None:
            if transfer["peer_id"] and transfer["peer_name"] is None:
                await self.record_peer_name(transfer)
            await self.persist_transfer(job_id, transfer)

        self.notify()
        if event_type == "session_finished" and job["kind"] == "server":
            await self.refresh_resume_entries()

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
        return await asyncio.to_thread(
            self.database.get_history, limit, offset, **filters
        )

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
            except OSError:
                # An engine that has just finished needs no limit.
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

    async def send_files(self, address, files, folders, peer_id):
        """Send the files in one session and every folder in its own.

        Sessions above the limit wait in the queue.
        """
        async with self.lock:
            peer = await asyncio.to_thread(self.security.get_peer, peer_id)
            new_task = self.queue.new_task
            tasks = [new_task("files", address, peer, files)] if files else []
            tasks += [new_task("folder", address, peer, [folder]) for folder in folders]
            return await self._finish_operation(self.queue.add(tasks))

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
            task = self.queue.new_task(
                "resume", address, peer, [entry["location"]],
                resume_key=key,
                filename=entry["filename"],
                file_count=(entry.get("folder") or {}).get("files"),
            )

            async def resume():
                job_id, = await self.queue.add([task])
                if rest := self.queue.rest_of(key):
                    await self.queue.release(rest)
                return job_id

            return await self._finish_operation(resume())

    async def resume_queued(self, task_id):
        async with self.lock:
            task = self.queue.find(task_id)
            if self.closing or task["state"] != "paused":
                raise RuntimeError("The transfer is already in the queue")
            await self._finish_operation(self.queue.release([task]))

    async def remove_queued(self, task_id):
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")
            await self._finish_operation(self.queue.remove([self.queue.find(task_id)]))

    async def discard_transfer(self, key):
        async with self.lock:
            if self.closing or self.resume_busy(key):
                raise RuntimeError("The partial transfer is in use")

            async def discard():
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
                        await self.queue.remove(rest)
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
            self.record_unstarted(task, "Trust in this device was removed before the transfer.")

    def get_devices(self):
        return self.discovery.devices()

    def devices_changed(self):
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
                    if key not in ("cancelled_transfer", "paused_transfer")
                }
                for session in self.sessions.values()
            ],
            "queue": self.queue.snapshot(),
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
            self.discovery.close(),
            self.pairing.close(),
            self.receiver.close(),
            *finishing,
            *(self.stop_job(job_id) for job_id in job_ids),
        )
        await self.queue.close()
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

    async def approve_request(self, request_key, accept):
        async with self.lock:
            request, process = self._open_request(request_key)

            request["status"] = "responded"

            try:
                await self.bridge.send_decision(process, request["request_id"], accept)

            except (OSError, RuntimeError):
                request["status"] = "pending"
                raise

            finally:
                self.notify()
