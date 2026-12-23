import asyncio
import secrets
import sys
from contextlib import asynccontextmanager

import uvicorn
from fastapi import FastAPI, WebSocket, WebSocketDisconnect

from .api import router
from .config import API_HOST, API_PORT, API_TOKEN, CONFIGURED_TOKEN, DATA_DIRECTORY
from .database import Database
from .engine_manager import EngineManager
from .security import DeviceSecurity


@asynccontextmanager
async def lifespan(app: FastAPI):
    database = Database()

    await asyncio.to_thread(database.initialize)

    settings = await asyncio.to_thread(database.get_settings)

    security = DeviceSecurity(DATA_DIRECTORY / "security")

    await asyncio.to_thread(security.initialize)

    app.state.manager = EngineManager(database, settings, security)

    if CONFIGURED_TOKEN is None:
        print(f"Local development API token: {API_TOKEN}", file=sys.stderr)

    try:
        yield

    finally:
        await app.state.manager.close()


app = FastAPI(title="ONYX-Transfer API", version="0.1.0", lifespan=lifespan)

app.include_router(router)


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

    try:
        while True:
            try:
                await asyncio.wait_for(signal.wait(), timeout=15)

            except TimeoutError:
                pass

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
        manager.unsubscribe(signal)


if __name__ == "__main__":
    uvicorn.run(app, host=API_HOST, port=API_PORT)
