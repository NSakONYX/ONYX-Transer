import asyncio
import secrets
import sys
from contextlib import asynccontextmanager
from pathlib import Path

import uvicorn
from fastapi import FastAPI, WebSocket, WebSocketDisconnect

from .api import router
from .config import (
    API_HOST,
    API_PORT,
    API_TOKEN,
    CONFIGURED_DATA_DIRECTORY,
    CONFIGURED_TOKEN,
    DATA_DIRECTORY,
    InvalidDataDirectoryError,
    validate_data_directory,
)
from .database import Database
from .engine_manager import EngineManager
from .profile_lock import ProfileInUseError, lock_profile
from .security import DeviceSecurity


def initialize_profile():
    database = Database()
    database.initialize()
    settings = database.get_settings()
    validate_data_directory(Path(settings["receive_directory"]).expanduser())

    security = DeviceSecurity(DATA_DIRECTORY / "security")
    security.initialize()

    return database, settings, security


async def finish_on_cancellation(coroutine):
    task = asyncio.create_task(coroutine)
    try:
        return await asyncio.shield(task)
    except asyncio.CancelledError:
        await task
        raise


async def maintain_resume_store(manager):
    while True:
        manager.clean_partial_folders()
        await asyncio.sleep(15 * 60)
        await manager.refresh_resume_entries()


@asynccontextmanager
async def lifespan(app: FastAPI):
    app.state.startup_failure = None
    try:
        validate_data_directory(CONFIGURED_DATA_DIRECTORY)
        with lock_profile(DATA_DIRECTORY):
            profile = await finish_on_cancellation(asyncio.to_thread(initialize_profile))
            manager = EngineManager(*profile)
            app.state.manager = manager
            idle = manager.database.hold()
            await manager.refresh_resume_entries()
            await manager.restore_paused()
            maintenance = asyncio.create_task(maintain_resume_store(manager))

            if CONFIGURED_TOKEN is None:
                print(f"Local development API token: {API_TOKEN}", file=sys.stderr)

            try:
                await manager.pairing.configure()
                manager.receiver.start()
                await manager.queue.start()
                manager.discovery.start(manager.discovery_configuration)
                yield
            finally:
                maintenance.cancel()
                await asyncio.gather(maintenance, return_exceptions=True)
                await finish_on_cancellation(manager.close())
                idle.close()
    except ProfileInUseError:
        app.state.startup_failure = "profile_in_use"
        raise
    except InvalidDataDirectoryError:
        app.state.startup_failure = "invalid_data_directory"
        raise


app = FastAPI(title="ONYX-Transfer API", version="0.9.0", lifespan=lifespan)

app.include_router(router)


async def wait_for_disconnect(websocket):
    while (await websocket.receive())["type"] != "websocket.disconnect":
        pass


@app.websocket("/ws")
async def websocket_endpoint(websocket: WebSocket):
    protocols = websocket.scope.get("subprotocols", [])

    authorized = "onyx" in protocols and any(
        secrets.compare_digest(protocol.encode(), API_TOKEN.encode())
        for protocol in protocols
    )

    if not authorized:
        await websocket.close(code=1008)
        return

    await websocket.accept(subprotocol="onyx")

    manager = websocket.app.state.manager
    signal = manager.subscribe()
    disconnected = asyncio.create_task(wait_for_disconnect(websocket))

    try:
        while not disconnected.done():
            update = asyncio.create_task(signal.wait())
            try:
                await asyncio.wait(
                    (update, disconnected), timeout=15, return_when=asyncio.FIRST_COMPLETED
                )
            finally:
                update.cancel()
                await asyncio.gather(update, return_exceptions=True)

            if disconnected.done():
                break
            signal.clear()

            await asyncio.wait_for(
                websocket.send_json(
                    {"event": "state_updated", "data": manager.snapshot()}
                ),
                timeout=5,
            )

    except (TimeoutError, WebSocketDisconnect, RuntimeError, OSError):
        pass

    finally:
        disconnected.cancel()
        await asyncio.gather(disconnected, return_exceptions=True)
        manager.unsubscribe(signal)


if __name__ == "__main__":
    uvicorn.run(app, host=API_HOST, port=API_PORT)
