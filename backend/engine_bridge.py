import asyncio
import json

from .config import ENGINE_DIRECTORY, ENGINE_PATH


class EngineBridge:
    @staticmethod
    async def start(arguments):
        if not ENGINE_PATH.is_file():
            raise FileNotFoundError(f"Rust engine not found: {ENGINE_PATH}")

        return await asyncio.create_subprocess_exec(
            str(ENGINE_PATH),
            *arguments,
            cwd=str(ENGINE_DIRECTORY),
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            limit=262144,
        )

    @staticmethod
    async def read_events(process):
        if process.stdout is None:
            raise RuntimeError("Engine stdout unavailable")

        async for line in process.stdout:
            if not line.strip():
                continue

            try:
                event = json.loads(line)

            except json.JSONDecodeError as error:
                raise RuntimeError("Invalid JSON received from engine") from error

            if not isinstance(event, dict):
                raise RuntimeError("Invalid engine event")

            yield event
