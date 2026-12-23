import asyncio
import json
import os

from .config import ENGINE_DIRECTORY, ENGINE_PATH


class EngineBridge:
    @staticmethod
    async def start(arguments, environment=None):
        if not ENGINE_PATH.is_file():
            raise FileNotFoundError(f"Rust engine not found: {ENGINE_PATH}")

        process_environment = os.environ.copy()

        if environment:
            process_environment.update(environment)

        return await asyncio.create_subprocess_exec(
            str(ENGINE_PATH),
            *arguments,
            cwd=str(ENGINE_DIRECTORY),
            env=process_environment,
            stdin=(
                asyncio.subprocess.PIPE
                if arguments[0] == "server"
                else asyncio.subprocess.DEVNULL
            ),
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
                raise TypeError("Invalid engine event")

            yield event

    @staticmethod
    async def send_decision(process, request_id, accept):
        if process.stdin is None:
            raise RuntimeError("Engine stdin unavailable")

        if process.returncode is not None:
            raise RuntimeError("Engine process already finished")

        command = {"request_id": request_id, "accept": accept}

        data = (json.dumps(command) + "\n").encode("utf-8")

        process.stdin.write(data)

        await process.stdin.drain()
