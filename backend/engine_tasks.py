"""Run short engine commands that belong to no transfer."""

import asyncio
import logging

logger = logging.getLogger(__name__)
CANCEL_SECONDS = 3


class EngineTask:
    """One engine process whose events go to a callback.

    The engine ends as soon as its input is closed. Nothing that it works with needs a
    cleanup: its test data disappears with the process, and its checks only read.
    """

    def __init__(self, bridge, arguments, environment, handle):
        self.cancelled = False
        self.error = None
        self.process = None
        self.task = asyncio.get_running_loop().create_task(
            self.run(bridge, arguments, environment, handle)
        )

    async def run(self, bridge, arguments, environment, handle):
        """Return whether the command has succeeded."""
        try:
            self.process = await bridge.start(arguments, environment)
            if self.cancelled:
                self.process.stdin.close()
            async for event in bridge.read_events(self.process):
                if event.get("event") == "error":
                    self.error = event["message"]
                await handle(event)
            return await self.process.wait() == 0 and not self.cancelled
        except (OSError, RuntimeError, TypeError, ValueError) as error:
            logger.warning("An engine command failed", exc_info=True)
            self.error = str(error)
            return False
        finally:
            if self.process is not None and self.process.returncode is None:
                try:
                    self.process.kill()
                except ProcessLookupError:
                    pass
                await self.process.wait()

    async def cancel(self):
        self.cancelled = True
        if self.process is not None and self.process.stdin is not None:
            self.process.stdin.close()
        try:
            await asyncio.wait_for(asyncio.shield(self.task), CANCEL_SECONDS)
        except TimeoutError:
            if self.process is not None and self.process.returncode is None:
                self.process.kill()
            await self.task
