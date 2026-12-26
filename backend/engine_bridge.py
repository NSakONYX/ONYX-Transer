import asyncio
import json
import os
import subprocess

from .config import ENGINE_PATH, PACKAGED


class EngineBridge:
    @staticmethod
    async def start(arguments, environment=None):
        if not ENGINE_PATH.is_file():
            raise FileNotFoundError(f"Rust engine not found: {ENGINE_PATH}")

        process_environment = os.environ.copy()

        if environment:
            process_environment.update(environment)
        process_environment["ONYX_MANAGED_ENGINE"] = "1"
        process_environment.pop("ONYX_API_TOKEN", None)
        if PACKAGED and os.name == "posix":
            # PyInstaller prepends _internal for Python extensions. The native
            # engine uses the library search path from before Python started.
            original_library_path = process_environment.pop("LD_LIBRARY_PATH_ORIG", None)
            if original_library_path is None:
                process_environment.pop("LD_LIBRARY_PATH", None)
            else:
                process_environment["LD_LIBRARY_PATH"] = original_library_path

        return await asyncio.create_subprocess_exec(
            str(ENGINE_PATH),
            *arguments,
            cwd=str(ENGINE_PATH.parent),
            env=process_environment,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            limit=262144,
            **({"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}),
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

    async def storage(self, arguments, directory, timeout=8):
        return await self.run(
            arguments, {"ONYX_RESUME_DIRECTORY": str(directory)}, timeout,
            "Unable to access partial transfers",
        )

    async def run(self, arguments, environment, timeout, failure):
        """Return the events of a command that ends by itself."""
        process = await self.start(arguments, environment)
        try:
            async with asyncio.timeout(timeout):
                events = [event async for event in self.read_events(process)]
                code = await process.wait()
        finally:
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
                await process.wait()
        if code:
            message = next(
                (event["message"] for event in events if event["event"] == "error"),
                failure,
            )
            raise RuntimeError(message)
        return events

    @staticmethod
    async def send_decision(process, request_id, accept, base=None, files=None, busy=False):
        await EngineBridge.send_command(
            process, {"request_id": request_id, "accept": accept}
            | ({"base": base} if base is not None else {})
            | ({"files": files} if files is not None else {})
            | ({"busy": True} if busy else {})
        )

    @staticmethod
    async def relocate(process, request_id, receive_directory, by_type=False):
        await EngineBridge.send_command(
            process,
            {
                "command": "relocate",
                "request_id": request_id,
                "receive_directory": receive_directory,
                "by_type": by_type,
            },
        )

    @staticmethod
    async def send_stop(process, request_id, drain=False):
        await EngineBridge.send_command(
            process, {"command": "stop", "request_id": request_id, "drain": drain}
        )

    @staticmethod
    async def configure(
        process, device_name, receive_directory, bandwidth_limit, opposite_limit=None
    ):
        await EngineBridge.send_command(
            process,
            {
                "command": "configure",
                "device_name": device_name,
                "receive_directory": receive_directory,
                "bandwidth_limit": bandwidth_limit,
                "opposite_limit": opposite_limit,
            },
        )

    @staticmethod
    async def cancel_session(process, session_id):
        await EngineBridge.send_command(
            process, {"command": "cancel_session", "session_id": session_id}
        )

    @staticmethod
    async def pause_session(process, session_id):
        await EngineBridge.send_command(
            process, {"command": "pause_session", "session_id": session_id}
        )

    @staticmethod
    async def send_command(process, command):
        if process.stdin is None or process.stdin.is_closing():
            raise BrokenPipeError("Engine stdin unavailable")

        if process.returncode is not None:
            raise BrokenPipeError("Engine process already finished")

        data = (json.dumps(command) + "\n").encode("utf-8")

        process.stdin.write(data)

        await process.stdin.drain()
