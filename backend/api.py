import asyncio
import json
import re
import secrets
import sqlite3
from pathlib import Path
from tempfile import TemporaryFile
from typing import Annotated, Literal

from fastapi import APIRouter, Depends, HTTPException, Query, Request
from fastapi.responses import JSONResponse
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from .config import API_TOKEN, DATA_DIRECTORY, validate_address, validate_data_directory
from .models import (
    ApprovalDecision,
    PairingStart,
    PairRequest,
    RequestLocation,
    SendRequest,
    SettingsUpdate,
)
from .security import AlreadyPairedError

security = HTTPBearer(auto_error=False)


async def require_token(
    credentials: Annotated[HTTPAuthorizationCredentials | None, Depends(security)],
):
    if credentials is None:
        raise HTTPException(status_code=401, detail="API token required")

    if not secrets.compare_digest(credentials.credentials.encode(), API_TOKEN.encode()):
        raise HTTPException(status_code=401, detail="Invalid API token")


router = APIRouter(prefix="/api", dependencies=[Depends(require_token)])

MAX_HISTORY_OFFSET = 2**63 - 1
QUEUE_UNAVAILABLE = "Unable to save the transfer queue"


def validate_source(value):
    path = Path(value)

    if not path.is_absolute():
        raise ValueError(f"Absolute path required: {value}")

    return path.resolve(strict=True)


def validate_send_request(data):
    try:
        address = validate_address(data.address)
        files = []
        folders = []

        for filepath in data.files:
            path = validate_source(filepath)

            if not path.is_file():
                raise ValueError(f"Not a regular file: {filepath}")

            files.append(str(path))

        for folder in data.folders:
            path = validate_source(folder)

            if not path.is_dir():
                raise ValueError(f"Not a folder: {folder}")

            if str(path) not in folders:
                folders.append(str(path))

        return address, files, folders

    except (ValueError, OSError, RuntimeError) as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


@router.post("/pairing", status_code=202)
async def start_pairing(data: PairingStart, request: Request):
    try:
        request.app.state.manager.pairing.start(data.fingerprint, data.address)
    except (AlreadyPairedError, RuntimeError) as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(status_code=503, detail="Unable to access the local trust store") from error
    return {"status": "accepted"}


@router.post("/pairing/{session_id}/action", status_code=202)
async def pairing_action(session_id: str, request: Request):
    # Validation errors for code entry must never echo the request body.
    body = bytearray()
    async for chunk in request.stream():
        if len(body) + len(chunk) > 256:
            raise HTTPException(status_code=400, detail="Invalid pairing action")
        body.extend(chunk)
    try:
        data = json.loads(body)
    except (ValueError, RecursionError):
        raise HTTPException(status_code=400, detail="Invalid pairing action") from None
    action = data.get("action") if isinstance(data, dict) else None
    code = data.get("code") if isinstance(data, dict) else None
    if action not in ("accept", "decline", "submit", "confirm", "cancel"):
        raise HTTPException(status_code=400, detail="Invalid pairing action")
    if action == "submit" and (not isinstance(code, str) or re.fullmatch(r"[0-9]{8}", code) is None):
        raise HTTPException(status_code=400, detail="Enter an eight-digit pairing code")
    try:
        request.app.state.manager.pairing.act(session_id, action, code)
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    return {"status": "submitted"}


@router.get("/pairing/{session_id}/code")
async def pairing_code(session_id: str, request: Request):
    try:
        code = request.app.state.manager.pairing.get_code(session_id)
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    return JSONResponse({"code": code}, headers={"Cache-Control": "no-store"})


@router.get("/state")
async def get_state(request: Request):
    return request.app.state.manager.snapshot()


@router.get("/transfers")
async def get_transfers(request: Request):
    manager = request.app.state.manager

    return manager.transfer_manager.get_transfers()


@router.get("/devices")
async def get_devices(request: Request):
    manager = request.app.state.manager

    return manager.get_devices()


@router.post("/devices/discover", status_code=202)
async def discover_devices(request: Request):
    manager = request.app.state.manager

    try:
        job_id = await manager.discover()

        return {"job_id": job_id, "status": "accepted"}

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))

    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error))


@router.post("/server/restart", status_code=202)
async def restart_server(request: Request):
    manager = request.app.state.manager

    try:
        job_id = await manager.restart_server()
        return {"job_id": job_id, "status": "accepted"}
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error)) from error


@router.post("/transfers/send", status_code=202)
async def send_files(data: SendRequest, request: Request):
    manager = request.app.state.manager

    address, files, folders = await asyncio.to_thread(validate_send_request, data)

    try:
        job_ids = await manager.send_files(address, files, folders, data.peer_id)

        return {"job_id": job_ids[0], "job_ids": job_ids, "status": "accepted"}

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))

    except OSError as error:
        message = str(error)
        if getattr(error, "winerror", None) == 206:
            message = "The combined file paths are too long for one Windows session. Send in smaller batches."
        raise HTTPException(status_code=503, detail=message) from error

    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error

    except sqlite3.Error as error:
        raise HTTPException(status_code=503, detail=QUEUE_UNAVAILABLE) from error


@router.get("/transfers/{transfer_id}/location")
async def get_transfer_location(transfer_id: str, request: Request):
    try:
        received = await request.app.state.manager.get_received(transfer_id)
    except (sqlite3.Error, OSError) as error:
        raise HTTPException(
            status_code=503, detail="History database unavailable"
        ) from error
    if received is None:
        raise HTTPException(
            status_code=404, detail="The location of this transfer was not recorded."
        )
    return received


@router.post("/sessions/{session_id}/cancel", status_code=202)
async def cancel_session(session_id: str, request: Request):
    manager = request.app.state.manager
    try:
        return {"status": await manager.cancel_session(session_id)}
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to confirm submission to the engine"
        ) from error


@router.post("/sessions/{session_id}/pause", status_code=202)
async def pause_session(session_id: str, request: Request):
    try:
        return {"status": await request.app.state.manager.pause_session(session_id)}
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to confirm submission to the engine"
        ) from error


async def change_queue(operation, task_id):
    if re.fullmatch(r"[0-9a-f]{32}", task_id) is None:
        raise HTTPException(status_code=400, detail="Invalid queue ID")
    try:
        await operation(task_id)
    except LookupError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except (sqlite3.Error, OSError) as error:
        raise HTTPException(status_code=503, detail=QUEUE_UNAVAILABLE) from error


@router.delete("/queue/{task_id}")
async def remove_queued(task_id: str, request: Request):
    await change_queue(request.app.state.manager.remove_queued, task_id)
    return {"status": "removed"}


@router.post("/queue/{task_id}/resume", status_code=202)
async def resume_queued(task_id: str, request: Request):
    await change_queue(request.app.state.manager.resume_queued, task_id)
    return {"status": "accepted"}


def validate_partial_key(key):
    if re.fullmatch(r"(?:s-|r-[0-9a-f]{64}-)[0-9a-f]{32}", key) is None:
        raise HTTPException(status_code=400, detail="Invalid partial transfer ID")


@router.post("/partials/{key}/resume", status_code=202)
async def resume_transfer(key: str, request: Request):
    validate_partial_key(key)
    try:
        job_id = await request.app.state.manager.resume_transfer(key)
    except LookupError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except (ValueError, RuntimeError) as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error)) from error
    except sqlite3.Error as error:
        raise HTTPException(status_code=503, detail=QUEUE_UNAVAILABLE) from error
    return {"job_id": job_id, "status": "accepted"}


@router.post("/partials/{key}/discard")
async def discard_transfer(key: str, request: Request):
    validate_partial_key(key)
    try:
        await request.app.state.manager.discard_transfer(key)
    except LookupError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error)) from error
    except sqlite3.Error as error:
        raise HTTPException(status_code=503, detail=QUEUE_UNAVAILABLE) from error
    return {"status": "discarded"}


@router.get("/history")
async def get_history(
    request: Request,
    limit: int = Query(default=50, ge=1, le=200),
    offset: int = Query(default=0, ge=0, le=MAX_HISTORY_OFFSET),
    search: str = Query(default="", max_length=128),
    direction: Literal["send", "receive"] | None = None,
    status: Literal[
        "active", "completed", "failed", "interrupted", "cancelled", "paused"
    ] | None = None,
    order: Literal["asc", "desc"] = "desc",
):
    manager = request.app.state.manager

    try:
        return await manager.get_history(
            limit,
            offset,
            search=search,
            direction=direction,
            status=status,
            order=order,
        )

    except (sqlite3.Error, OSError) as error:
        raise HTTPException(
            status_code=503, detail="History database unavailable"
        ) from error


@router.get("/settings")
async def get_settings(request: Request):
    manager = request.app.state.manager

    return {"settings": dict(manager.settings)}


def prepare_receive_directory(value):
    directory = Path(value).expanduser()
    if not directory.is_absolute():
        raise ValueError("Absolute directory path required")

    directory = directory.resolve()
    validate_data_directory(directory)
    directory.mkdir(parents=True, exist_ok=True)
    with TemporaryFile(dir=directory):
        pass
    return str(directory)


@router.put("/settings")
async def update_settings(data: SettingsUpdate, request: Request):
    manager = request.app.state.manager

    try:
        settings = data.model_dump(exclude_unset=True)
        settings["receive_directory"] = await asyncio.to_thread(
            prepare_receive_directory, data.receive_directory
        )

    except (ValueError, OSError, RuntimeError) as error:
        raise HTTPException(status_code=400, detail=str(error)) from error

    try:
        return await manager.update_settings(settings)

    except (sqlite3.Error, OSError) as error:
        raise HTTPException(
            status_code=503, detail="Settings database unavailable"
        ) from error


@router.get("/identity")
async def get_identity(request: Request):
    manager = request.app.state.manager

    identity = await asyncio.to_thread(manager.security.identity)

    identity["name"] = manager.settings["device_name"]

    return identity


@router.get("/peers")
async def get_peers(request: Request):
    manager = request.app.state.manager

    async with manager.lock:
        peers = await asyncio.to_thread(manager.security.list_peers)

    return [
        {
            key: peer[key] for key in ("name", "fingerprint", "pairing_unconfirmed") if key in peer
        }
        for peer in peers
    ]


@router.post("/peers")
async def pair_device(data: PairRequest, request: Request):
    manager = request.app.state.manager

    try:
        peer = await manager.change_peer(
            manager.security.add_peer,
            data.name,
            data.expected_fingerprint,
            data.certificate_pem,
            data.ca_pem,
            fingerprint=data.expected_fingerprint,
        )
    except (AlreadyPairedError, RuntimeError) as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to save paired device"
        ) from error

    return {"name": peer["name"], "fingerprint": peer["fingerprint"]}


@router.delete("/peers/{fingerprint}")
async def remove_peer(fingerprint: str, request: Request):
    manager = request.app.state.manager

    try:
        await manager.change_peer(
            manager.security.remove_peer, fingerprint, fingerprint=fingerprint, revoke=True
        )
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to remove paired device"
        ) from error

    return {"status": "removed"}


@router.get("/requests")
async def get_incoming_requests(request: Request):
    manager = request.app.state.manager

    return list(manager.pending_requests.values())


def prepare_request_directory(value):
    directory = Path(prepare_receive_directory(value))
    # Received files must not mix with the keys and the trusted peers.
    if directory.is_relative_to(DATA_DIRECTORY):
        raise ValueError("Choose a folder outside the ONYX Transfer profile.")
    return str(directory)


@router.post("/requests/{request_id}/location")
async def relocate_request(request_id: str, data: RequestLocation, request: Request):
    try:
        directory = await asyncio.to_thread(
            prepare_request_directory, data.receive_directory
        )
    except (ValueError, OSError) as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    try:
        await request.app.state.manager.relocate_request(request_id, directory)
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to communicate with engine"
        ) from error
    return {"status": "submitted"}


@router.post("/requests/{request_id}/decision")
async def decide_request(request_id: str, data: ApprovalDecision, request: Request):
    manager = request.app.state.manager

    try:
        await manager.approve_request(request_id, data.accept)

    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error

    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to communicate with engine"
        ) from error

    return {"status": "submitted"}
