"""Run one FastAPI instance owned by the desktop application's stdin pipe."""

import asyncio
import json
import os
import socket
import sys
import threading

import uvicorn
from fastapi import BackgroundTasks, Depends, HTTPException, Request
from pydantic import BaseModel, StrictBool

from .api import require_token
from .config import API_HOST, CONFIGURED_TOKEN
from .main import app


def announce(event, **details):
    print(json.dumps({"event": event, **details}), flush=True)


class DesktopServer(uvicorn.Server):
    async def startup(self, sockets=None):
        try:
            await super().startup(sockets=sockets)
        except SystemExit:
            # Uvicorn can exit here when ASGI lifespan initialization fails.
            self.should_exit = True
        if self.started and not self.should_exit:
            announce("desktop_ready", port=sockets[0].getsockname()[1])
        elif not self.started:
            announce(
                "desktop_error",
                code=getattr(app.state, "startup_failure", None) or "initialization_failed",
            )

    def request_exit(self):
        self.should_exit = True


class ShutdownRequest(BaseModel):
    force: StrictBool


async def request_shutdown(
    data: ShutdownRequest, request: Request, background_tasks: BackgroundTasks
):
    try:
        await request.app.state.manager.prepare_desktop_shutdown(data.force)
    except RuntimeError as error:
        raise HTTPException(
            status_code=409, detail="A transfer or receiver connection is active"
        ) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to confirm receiver shutdown"
        ) from error

    background_tasks.add_task(request.app.state.desktop_server.request_exit)
    return {"status": "stopping"}


def watch_owner(loop, server, finished):
    try:
        while os.read(sys.stdin.fileno(), 1):
            pass
    except OSError:
        pass

    if finished.is_set():
        return
    try:
        loop.call_soon_threadsafe(server.request_exit)
    except RuntimeError:
        # The event loop is already closing.
        pass
    if not finished.wait(15):
        os._exit(1)


async def serve(port=0):
    if not CONFIGURED_TOKEN:
        announce("desktop_error", code="missing_token")
        return 1

    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        try:
            listener.bind((API_HOST, port))
        except OSError:
            announce("desktop_error", code="bind_failed")
            return 1

        server = DesktopServer(
            uvicorn.Config(
                app,
                host=API_HOST,
                port=port,
                lifespan="on",
                proxy_headers=False,
                access_log=False,
                timeout_graceful_shutdown=5,
            )
        )
        app.state.desktop_server = server
        app.add_api_route(
            "/api/desktop/shutdown",
            request_shutdown,
            methods=["POST"],
            dependencies=[Depends(require_token)],
        )

        finished = threading.Event()
        threading.Thread(
            target=watch_owner,
            args=(asyncio.get_running_loop(), server, finished),
            name="desktop-owner",
            daemon=True,
        ).start()
        try:
            await server.serve(sockets=[listener])
        finally:
            finished.set()
        return 0 if server.started else 1


if __name__ == "__main__":
    raise SystemExit(asyncio.run(serve()))
