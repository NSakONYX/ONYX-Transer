import asyncio
from copy import deepcopy
from datetime import UTC, datetime
from uuid import uuid4

from .config import MAX_OUTGOING_SESSIONS
from .engine_bridge import EngineBridge
from .transfer_manager import TransferManager


class EngineManager:
    def __init__(self):
        self.bridge = EngineBridge()
        self.transfer_manager = TransferManager()

        self.jobs = {}
        self.devices = {}

        self.processes = {}
        self.tasks = {}

        self.subscribers = set()

        self.lock = asyncio.Lock()
        self.closing = False

    async def start_job(self, kind, arguments):
        async with self.lock:
            if self.closing:
                raise RuntimeError("Engine manager is shutting down")

            active_jobs = [self.jobs[job_id] for job_id in self.processes]

            if kind in ("server", "discover"):
                if any(job["kind"] == kind for job in active_jobs):
                    raise RuntimeError(f"{kind} process already running")

            if kind == "send":
                active_sends = sum(job["kind"] == "send" for job in active_jobs)

                if active_sends >= MAX_OUTGOING_SESSIONS:
                    raise RuntimeError("Maximum outgoing sessions reached")

            job_id = uuid4().hex

            process = await self.bridge.start(arguments)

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

            self.processes[job_id] = process

            if kind == "discover":
                self.devices.clear()

            self.tasks[job_id] = asyncio.create_task(
                self.watch_process(job_id, process)
            )

            self.notify()

            return job_id

    async def watch_process(self, job_id, process):
        job = self.jobs[job_id]
        job["status"] = "running"

        self.notify()

        try:
            async for event in self.bridge.read_events(process):
                self.handle_event(job_id, event)

        except Exception as error:
            job["error"] = str(error)

            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass

        finally:
            exit_code = await process.wait()

            job["exit_code"] = exit_code

            job["finished_at"] = datetime.now(UTC).isoformat()

            if job["stop_requested"]:
                job["status"] = "stopped"

            elif exit_code != 0 or job["error"]:
                job["status"] = "failed"

                if not job["error"]:
                    job["error"] = f"Engine exited with code {exit_code}"

            else:
                job["status"] = "completed"

            job["ready"] = False

            self.transfer_manager.finish_job(
                job_id, job["error"] or "Process ended before transfer completed"
            )

            self.processes.pop(job_id, None)
            self.tasks.pop(job_id, None)

            self.notify()

    def handle_event(self, job_id, event):
        event_type = event.get("event")

        job = self.jobs[job_id]

        match event_type:
            case "server_started":
                job["ready"] = True

            case "device_found":
                address = event["address"]

                self.devices[address] = {"name": event["name"], "address": address}

            case "error":
                # Błąd sesji odbiorczej nie oznacza,
                # że cały serwer przestał działać.
                if job["kind"] != "server":
                    job["error"] = event["message"]

                else:
                    job["last_error"] = event["message"]

        self.transfer_manager.handle_event(job_id, event)

        self.notify()

    async def start_server(self):
        return await self.start_job("server", ["server"])

    async def discover(self):
        return await self.start_job("discover", ["discover"])

    async def send_files(self, address, files):
        return await self.start_job("send", ["client", address, *files])

    async def stop_job(self, job_id):
        process = self.processes.get(job_id)
        task = self.tasks.get(job_id)

        if process is None or task is None:
            return

        job = self.jobs[job_id]

        job["stop_requested"] = True
        job["status"] = "stopping"

        self.notify()

        if process.returncode is None:
            try:
                process.terminate()
            except ProcessLookupError:
                pass

        try:
            await asyncio.wait_for(asyncio.shield(task), timeout=5)

        except TimeoutError:
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass

            await task

    async def stop_server(self):
        for job_id in list(self.processes):
            job = self.jobs[job_id]

            if job["kind"] == "server":
                if self.transfer_manager.has_active_transfers(job_id):
                    raise RuntimeError("Server has active transfers")

                await self.stop_job(job_id)
                return

    def snapshot(self):
        return {
            "jobs": deepcopy(list(self.jobs.values())),
            "devices": deepcopy(list(self.devices.values())),
            "transfers": self.transfer_manager.get_transfers(),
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

    async def close(self):
        async with self.lock:
            self.closing = True
            job_ids = list(self.processes)

        await asyncio.gather(*[self.stop_job(job_id) for job_id in job_ids])
