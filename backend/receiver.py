import asyncio
import logging

logger = logging.getLogger(__name__)
# Delays before each automatic retry. After the last one the receiver stays
# stopped until the user restarts it or turns incoming transfers on again.
RETRY_DELAYS = (1, 5, 15)
START_SECONDS = 15
STABLE_SECONDS = 60


class Receiver:
    """Keep the engine's file receiver in the state chosen in the settings."""

    def __init__(self, manager):
        self.manager = manager
        self.changed = asyncio.Event()
        self.task = None
        self.failures = 0
        self.error = None
        self.retry_at = 0
        self.start_deadline = 0
        self.ready_at = None

    @property
    def enabled(self):
        return self.manager.settings["incoming_transfers"]

    @property
    def exhausted(self):
        return self.failures > len(RETRY_DELAYS)

    def start(self):
        self.task = asyncio.create_task(self.run())

    async def close(self):
        self.changed.set()
        if self.task is not None:
            await self.task

    def wake(self):
        self.changed.set()

    def reset(self):
        self.failures = 0
        self.error = None
        self.retry_at = 0
        self.wake()

    def starting(self):
        self.ready_at = None
        self.start_deadline = asyncio.get_running_loop().time() + START_SECONDS

    def listening(self):
        self.ready_at = asyncio.get_running_loop().time()
        self.error = None
        # The settings can have changed since the process started.
        self.wake()

    def failed(self, error):
        now = asyncio.get_running_loop().time()
        # Only a receiver that stayed up earns a new set of retries, so one
        # that keeps crashing after startup is bounded as well.
        if self.ready_at is not None and now - self.ready_at >= STABLE_SECONDS:
            self.failures = 0
        self.ready_at = None
        self.failures += 1
        self.error = error
        if not self.exhausted:
            self.retry_at = now + RETRY_DELAYS[self.failures - 1]
        self.wake()

    def snapshot(self):
        job = self.manager.server_job()
        if job is not None and job["stop_requested"]:
            status = "stopping"
        elif job is not None and job["ready"]:
            status = "listening"
        elif not self.enabled:
            status = "disabled"
        elif self.exhausted:
            status = "failed"
        else:
            status = "retrying" if self.failures else "starting"
        return {
            "status": status,
            "error": self.error if status in ("retrying", "failed") else None,
        }

    async def run(self):
        while not self.manager.closing:
            self.changed.clear()
            delay = await self.reconcile()
            try:
                async with asyncio.timeout(delay):
                    await self.changed.wait()
            except TimeoutError:
                pass

    async def reconcile(self):
        """Take at most one step. Return the delay before the next timed check."""
        manager = self.manager
        async with manager.lock:
            if manager.closing:
                return None
            now = asyncio.get_running_loop().time()
            job = manager.server_job()
            if job is None:
                if not self.enabled or self.exhausted:
                    return None
                if now < self.retry_at:
                    return self.retry_at - now
                try:
                    await manager.start_receiver()
                except Exception:
                    # The failure is recorded and has already woken this task.
                    logger.warning("Unable to start the file receiver", exc_info=True)
                    return None
                return START_SECONDS
            if job["stop_requested"]:
                return None
            if not self.enabled:
                try:
                    await manager.drain_receiver(job)
                except OSError:
                    logger.warning("Unable to stop the file receiver", exc_info=True)
                    return 5
            elif not job["ready"]:
                if now < self.start_deadline:
                    return self.start_deadline - now
                job["error"] = "The receiver did not become ready in time."
                try:
                    manager.processes[job["id"]].kill()
                except ProcessLookupError:
                    pass
            elif job["effective_settings"] != manager.receiver_settings():
                try:
                    await manager.configure_receiver(job)
                except OSError:
                    logger.warning("Unable to update the file receiver", exc_info=True)
                    return 5
            return None
