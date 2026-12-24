"""Benchmark-only observer of the regular desktop backend's native engine events."""

import asyncio
import time

from backend import engine_manager
from backend.desktop import announce, serve
from backend.engine_bridge import EngineBridge


class ObservedBridge(EngineBridge):
    @staticmethod
    async def read_events(process):
        async for event in EngineBridge.read_events(process):
            kind = event["event"]
            if kind.startswith(("session_", "transfer_")) or kind in ("incoming_request", "error"):
                announce("engine_event", at=time.monotonic(), pid=process.pid, data=event)
            yield event


if __name__ == "__main__":
    engine_manager.EngineBridge = ObservedBridge
    raise SystemExit(asyncio.run(serve()))
