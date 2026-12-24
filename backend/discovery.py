import asyncio
import logging
import time
from datetime import UTC, datetime

logger = logging.getLogger(__name__)
DEVICE_EXPIRATION = 16
UPDATE_INTERVAL = 1
RETRY_INTERVAL = 5
MAX_DISCOVERY_ADDRESSES = 256


class Discovery:
    def __init__(self, bridge, security, notify):
        self.bridge = bridge
        self.security = security
        self.notify = notify
        self.addresses = {}
        self.changed = False
        self.stopped = asyncio.Event()
        self.task = None

    def observe(self, event):
        key = (event["peer_id"], event["address"])
        pairing = event.get("pairing_available")
        previous = self.addresses.get(key)
        if (
            pairing is None and previous is not None and previous[0] > time.monotonic()
            and previous[1]["pairing_available"] is not None
        ):
            return
        self.addresses.pop(key, None)
        self.addresses[key] = (
            time.monotonic() + DEVICE_EXPIRATION,
            {
                "name": event["name"],
                "address": event["address"],
                "peer_id": event["peer_id"],
                "receiver_available": event.get("receiver_available", True),
                "pairing_available": pairing,
                "last_seen": datetime.now(UTC).isoformat(),
            },
        )
        if len(self.addresses) > MAX_DISCOVERY_ADDRESSES:
            self.addresses.pop(next(iter(self.addresses)))
        self.changed = True

    def devices(self):
        now = time.monotonic()
        return [
            device.copy()
            for expires, device in reversed(self.addresses.values())
            if expires > now
        ]

    def publish(self, now):
        while self.addresses:
            key = next(iter(self.addresses))
            if self.addresses[key][0] > now:
                break
            del self.addresses[key]
            self.changed = True
        if self.changed:
            self.notify()
            self.changed = False

    def start(self, configuration):
        self.task = asyncio.create_task(self.run(configuration))

    async def close(self):
        self.stopped.set()
        if self.task is not None:
            await self.task

    async def run(self, configuration):
        worker = reader = previous = peer_id = None
        retry_at = 0
        try:
            while not self.stopped.is_set():
                now = time.monotonic()
                self.publish(now)
                desired = configuration()
                if desired != previous:
                    retry_at = 0
                    previous = desired
                    if worker is not None:
                        await self.stop_worker(worker, reader)
                        worker = reader = None
                elif reader is not None and reader.done():
                    await self.stop_worker(worker, reader)
                    worker = reader = None
                    retry_at = now + RETRY_INTERVAL

                if desired is not None and worker is None and now >= retry_at:
                    name, receiver_available, pairing_available = desired
                    try:
                        if peer_id is None:
                            identity = await asyncio.to_thread(self.security.identity)
                            peer_id = identity["fingerprint"]
                        worker = await self.bridge.start(
                            ["advertise", "1" if receiver_available else "0"],
                            {
                                "ONYX_DEVICE_NAME": name, "ONYX_IDENTITY_ID": peer_id,
                                "ONYX_PAIRING_AVAILABLE": "1" if pairing_available else "0",
                            },
                        )
                    except (OSError, ValueError) as error:
                        logger.warning("Unable to start automatic discovery: %s", error)
                        retry_at = now + RETRY_INTERVAL
                    else:
                        reader = asyncio.create_task(self.read_worker(worker))

                try:
                    await asyncio.wait_for(self.stopped.wait(), timeout=UPDATE_INTERVAL)
                except TimeoutError:
                    pass
        finally:
            if worker is not None:
                await self.stop_worker(worker, reader)

    async def read_worker(self, worker):
        try:
            async for event in self.bridge.read_events(worker):
                if event["event"] == "device_found":
                    self.observe(event)
                elif event["event"] == "error":
                    logger.warning("Automatic discovery engine: %s", event["message"])
        except (OSError, ValueError, RuntimeError, TypeError, KeyError) as error:
            logger.warning("Unable to read automatic discovery events: %s", error)
            worker.stdin.close()
            # Keep draining stdout so the subprocess can be reaped even if the
            # reader stopped on an invalid event while the pipe was full.
            try:
                while await worker.stdout.read(65536):
                    pass
            except OSError:
                logger.warning(
                    "Unable to drain automatic discovery output", exc_info=True
                )

    @staticmethod
    async def stop_worker(worker, reader):
        worker.stdin.close()
        try:
            await asyncio.wait_for(worker.wait(), timeout=2)
        except TimeoutError:
            try:
                worker.kill()
            except ProcessLookupError:
                pass
            await worker.wait()
        finally:
            await reader
