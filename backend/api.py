import asyncio
import json
import re
import secrets
import sqlite3
from contextlib import contextmanager
from datetime import date, timedelta
from pathlib import Path
from typing import Annotated, Literal

from fastapi import APIRouter, Depends, HTTPException, Query, Request
from fastapi.responses import JSONResponse
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from .config import API_TOKEN, validate_address
from .directories import prepare_receive_directory, prepare_request_directory
from .history_export import check_target, write_history
from .incoming import prepare_base
from .link_report import write_report
from .models import (
    ApprovalDecision,
    DirectConnect,
    FileRequestCreate,
    GroupUpdate,
    HistoryExport,
    LinkCheck,
    LinkDecision,
    LinkReport,
    OperationRetry,
    PairingStart,
    PairRequest,
    PresetUpdate,
    ProfileUpdate,
    QueueMove,
    QueuePriority,
    RequestLocation,
    Selection,
    SendRequest,
    SettingsUpdate,
)
from .security import AlreadyPairedError
from .transfer_queue import start_error
from .transfer_statistics import day_start, get_statistics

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
HISTORY_UNAVAILABLE = "History database unavailable"


@contextmanager
def api_errors(unavailable=None):
    """Turn the errors of an operation into responses. The message is for storage."""
    try:
        yield
    except LookupError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except (sqlite3.Error, OSError) as error:
        raise HTTPException(status_code=503, detail=unavailable or str(error)) from error


def check_id(value):
    if re.fullmatch(r"[0-9a-f]{32}", value) is None:
        raise HTTPException(status_code=400, detail="Invalid ID")


def check_fingerprint(value):
    if re.fullmatch(r"[0-9a-f]{64}", value) is None:
        raise HTTPException(status_code=400, detail="Invalid device identity")


def validate_source(value):
    path = Path(value)

    if not path.is_absolute():
        raise ValueError(f"Absolute path required: {value}")

    return path.resolve(strict=True)


def validate_send_request(data):
    try:
        address = validate_address(data.address) if data.address else None
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    return address, *validate_selection(data)


def validate_selection(data):
    try:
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

        return files, folders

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


@router.get("/pairing/invitation")
async def pairing_invitation(request: Request):
    try:
        return await request.app.state.manager.pairing.invitation()
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except (OSError, ValueError, TimeoutError) as error:
        raise HTTPException(
            status_code=503, detail="Could not create the pairing code."
        ) from error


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
        await manager.direct.probe()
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

    operation_id = None
    options = {
        "priority": data.priority,
        "update": data.update,
        "exclusions": data.exclusions.rules() if data.exclusions else None,
    }
    try:
        if address is None:
            job_ids, operation_id = await manager.send(
                data.recipients, files, folders, **options
            )
        else:
            job_ids = await manager.send_files(
                address, files, folders, data.peer_id, **options
            )

        return {
            "job_id": job_ids[0], "job_ids": job_ids, "operation_id": operation_id,
            "status": "accepted",
        }

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))

    except OSError as error:
        raise HTTPException(status_code=503, detail=start_error(error)) from error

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


@router.put("/queue/{task_id}/priority")
async def prioritize_queued(task_id: str, data: QueuePriority, request: Request):
    check_id(task_id)
    with api_errors(QUEUE_UNAVAILABLE):
        await request.app.state.manager.prioritize_queued(task_id, data.priority)
    return {"status": "changed"}


@router.post("/queue/{task_id}/move")
async def move_queued(task_id: str, data: QueueMove, request: Request):
    check_id(task_id)
    with api_errors(QUEUE_UNAVAILABLE):
        await request.app.state.manager.move_queued(task_id, data.direction)
    return {"status": "moved"}


@router.delete("/queue")
async def clear_queue(request: Request):
    with api_errors(QUEUE_UNAVAILABLE):
        return {"removed": await request.app.state.manager.clear_queue()}


@router.post("/operations/{operation_id}/cancel", status_code=202)
async def cancel_operation(operation_id: str, request: Request):
    check_id(operation_id)
    with api_errors("Unable to cancel every transfer"):
        await request.app.state.manager.cancel_operation(operation_id)
    return {"status": "submitted"}


@router.post("/operations/{operation_id}/retry", status_code=202)
async def retry_operation(operation_id: str, data: OperationRetry, request: Request):
    check_id(operation_id)
    with api_errors():
        await request.app.state.manager.retry_operation(operation_id, data.peer_id)
    return {"status": "accepted"}


@router.delete("/operations/{operation_id}")
async def remove_operation(operation_id: str, request: Request):
    check_id(operation_id)
    with api_errors():
        await request.app.state.manager.remove_operation(operation_id)
    return {"status": "removed"}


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


def history_filter(
    search: str = Query(default="", max_length=128),
    direction: Literal["send", "receive"] | None = None,
    status: Literal[
        "active", "completed", "failed", "interrupted", "cancelled", "paused"
    ] | None = None,
    peer: str | None = Query(default=None, pattern=r"^(id:[a-f0-9]{64}|name:.{1,100})$"),
    mode: Literal["file", "folder", "update"] | None = None,
    first: date | None = None,
    last: date | None = None,
):
    """Filters that the history and its export share. Dates are local days."""
    try:
        return {
            "search": search,
            "direction": direction,
            "status": status,
            "peer": peer,
            "mode": mode,
            "since": day_start(first) if first else None,
            "until": day_start(last + timedelta(days=1)) if last else None,
        }
    except (OverflowError, OSError, ValueError) as error:
        raise HTTPException(status_code=400, detail="Invalid date") from error


HistoryFilter = Annotated[dict, Depends(history_filter)]


@router.get("/history")
async def get_history(
    request: Request,
    filters: HistoryFilter,
    limit: int = Query(default=50, ge=1, le=200),
    offset: int = Query(default=0, ge=0, le=MAX_HISTORY_OFFSET),
    sort: Literal["date", "size", "name", "device", "duration"] = "date",
    order: Literal["asc", "desc"] = "desc",
):
    with api_errors(HISTORY_UNAVAILABLE):
        return await request.app.state.manager.get_history(
            limit, offset, sort=sort, order=order, **filters
        )


@router.get("/history/devices")
async def get_history_devices(request: Request):
    with api_errors(HISTORY_UNAVAILABLE):
        return await asyncio.to_thread(request.app.state.manager.database.history_devices)


@router.post("/history/export")
async def export_history(data: HistoryExport, request: Request, filters: HistoryFilter):
    """Write the entries that match the filters to a file that the user has chosen."""
    manager = request.app.state.manager
    try:
        target = await asyncio.to_thread(check_target, data.path, data.format)
        entries = manager.read_history(**filters)
        count = await asyncio.to_thread(
            write_history, entries, target, data.format, dict(manager.profiles.profiles)
        )
    except ValueError as error:
        raise HTTPException(status_code=400, detail=str(error)) from error
    except sqlite3.Error as error:
        raise HTTPException(status_code=503, detail=HISTORY_UNAVAILABLE) from error
    except OSError as error:
        raise HTTPException(status_code=503, detail="Unable to write the file") from error
    return {"exported": count}


@router.get("/history/{transfer_id}/source")
async def get_history_source(transfer_id: str, request: Request):
    with api_errors(HISTORY_UNAVAILABLE):
        return await request.app.state.manager.history_source(transfer_id)


@router.delete("/history/{transfer_id}")
async def delete_history_entry(transfer_id: str, request: Request):
    """Delete an entry of the list. The received files always stay."""
    with api_errors(HISTORY_UNAVAILABLE):
        await request.app.state.manager.delete_history_entry(transfer_id)
    return {"status": "deleted"}


@router.get("/statistics")
async def get_transfer_statistics(
    request: Request,
    range: Literal["today", "week", "month", "all", "custom"] = "week",
    first: date | None = None,
    last: date | None = None,
):
    with api_errors(HISTORY_UNAVAILABLE):
        return await asyncio.to_thread(
            get_statistics, request.app.state.manager.database, range, first, last
        )


@router.get("/settings")
async def get_settings(request: Request):
    manager = request.app.state.manager

    return {"settings": dict(manager.settings)}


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


@router.put("/peers/{fingerprint}/profile")
async def change_profile(fingerprint: str, data: ProfileUpdate, request: Request):
    check_fingerprint(fingerprint)
    changes = data.model_dump(exclude_unset=True)
    if directory := changes.get("receive_directory"):
        with api_errors():
            try:
                changes["receive_directory"] = await asyncio.to_thread(
                    prepare_request_directory, directory
                )
            except OSError as error:
                raise ValueError(str(error)) from error
    elif "receive_directory" in changes:
        changes["receive_directory"] = None
    with api_errors("Unable to save the device settings"):
        return await request.app.state.manager.change_profile(fingerprint, changes)


@router.post("/groups")
async def create_group(data: GroupUpdate, request: Request):
    with api_errors("Unable to save the group"):
        return await request.app.state.manager.save_group(data.name, data.members)


@router.put("/groups/{group_id}")
async def update_group(group_id: str, data: GroupUpdate, request: Request):
    check_id(group_id)
    with api_errors("Unable to save the group"):
        return await request.app.state.manager.save_group(data.name, data.members, group_id)


@router.delete("/groups/{group_id}")
async def delete_group(group_id: str, request: Request):
    """Delete only the group. Its devices stay paired."""
    check_id(group_id)
    with api_errors("Unable to delete the group"):
        await request.app.state.manager.delete_group(group_id)
    return {"status": "deleted"}


@router.post("/connection", status_code=202)
async def connect_by_address(data: DirectConnect, request: Request):
    """Look for a device at an address. The state reports the result."""
    with api_errors():
        connection_id = request.app.state.manager.direct.start(data.address, data.expected)
    return {"id": connection_id, "status": "accepted"}


@router.post("/connection/cancel")
async def cancel_connection(request: Request):
    request.app.state.manager.direct.cancel()
    return {"status": "cancelled"}


@router.delete("/connection")
async def dismiss_connection(request: Request):
    request.app.state.manager.direct.dismiss()
    return {"status": "dismissed"}


@router.get("/requests")
async def get_incoming_requests(request: Request):
    manager = request.app.state.manager

    return list(manager.pending_requests.values())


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


@router.get("/requests/{request_id}/versions")
async def get_folder_versions(request_id: str, request: Request):
    """Return earlier versions of an offered folder that are still on this device."""
    try:
        return await request.app.state.manager.folder_versions(request_id)
    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error
    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error
    except (sqlite3.Error, OSError) as error:
        raise HTTPException(status_code=503, detail=HISTORY_UNAVAILABLE) from error


@router.post("/requests/{request_id}/decision")
async def decide_request(request_id: str, data: ApprovalDecision, request: Request):
    manager = request.app.state.manager

    base = None
    if data.base is not None:
        try:
            base = await asyncio.to_thread(prepare_base, data.base)
        except (ValueError, OSError) as error:
            raise HTTPException(status_code=400, detail=str(error)) from error

    try:
        await manager.approve_request(request_id, data.accept, base, data.files)

    except ValueError as error:
        raise HTTPException(status_code=404, detail=str(error)) from error

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error)) from error

    except OSError as error:
        raise HTTPException(
            status_code=503, detail="Unable to communicate with engine"
        ) from error

    return {"status": "submitted"}


@router.post("/peers/{fingerprint}/link", status_code=202)
async def check_link(fingerprint: str, data: LinkCheck, request: Request):
    """Check the connection to a paired device, with a speed test if wanted."""
    check_fingerprint(fingerprint)
    with api_errors():
        await request.app.state.manager.link.start(fingerprint, data.test)
    return {"status": "accepted"}


@router.post("/peers/{fingerprint}/link/cancel")
async def cancel_link(fingerprint: str, request: Request):
    check_fingerprint(fingerprint)
    await request.app.state.manager.link.cancel(fingerprint)
    return {"status": "cancelled"}


@router.post("/peers/{fingerprint}/link/report")
async def export_link_report(fingerprint: str, data: LinkReport, request: Request):
    """Write what is known about a connection to a file that the user has chosen."""
    check_fingerprint(fingerprint)
    with api_errors("Unable to write the file"):
        target = await asyncio.to_thread(check_target, data.path, data.format)
        await write_report(
            request.app.state.manager, fingerprint, target, data.format, data.anonymous
        )
    return {"status": "exported"}


@router.post("/link-requests/{request_id}/decision")
async def decide_link_request(request_id: str, data: LinkDecision, request: Request):
    with api_errors("Unable to communicate with engine"):
        await request.app.state.manager.link.decide(request_id, data.accept)
    return {"status": "submitted"}


@router.post("/link-serving/cancel")
async def stop_link_serving(request: Request):
    with api_errors("Unable to communicate with engine"):
        await request.app.state.manager.link.stop_serving()
    return {"status": "cancelled"}


@router.post("/local-test", status_code=202)
async def start_local_test(request: Request):
    with api_errors():
        await request.app.state.manager.link.start_local()
    return {"status": "accepted"}


@router.post("/local-test/cancel")
async def cancel_local_test(request: Request):
    await request.app.state.manager.link.cancel_local()
    return {"status": "cancelled"}


REQUESTS_UNAVAILABLE = "Unable to save the request"


@router.post("/file-requests", status_code=202)
async def create_file_request(data: FileRequestCreate, request: Request):
    """Ask a paired device for files. The person there decides what to send."""
    with api_errors(REQUESTS_UNAVAILABLE):
        request_id = await request.app.state.manager.file_requests.create(
            data.peer_id, data.text
        )
    return {"id": request_id, "status": "accepted"}


@router.post("/file-requests/{request_id}/cancel")
async def cancel_file_request(request_id: str, request: Request):
    check_id(request_id)
    with api_errors(REQUESTS_UNAVAILABLE):
        await request.app.state.manager.file_requests.cancel(request_id)
    return {"status": "cancelled"}


@router.post("/file-requests/{request_id}/decline")
async def decline_file_request(request_id: str, request: Request):
    check_id(request_id)
    with api_errors(REQUESTS_UNAVAILABLE):
        await request.app.state.manager.file_requests.decline(request_id)
    return {"status": "declined"}


@router.post("/file-requests/{request_id}/send", status_code=202)
async def fulfil_file_request(request_id: str, data: Selection, request: Request):
    """Send files that the user of this device has chosen for a request."""
    check_id(request_id)
    manager = request.app.state.manager
    files, folders = await asyncio.to_thread(validate_selection, data)
    if not files and not folders:
        raise HTTPException(status_code=400, detail="Select a file or a folder")

    async def send(peer_id):
        return await manager.send(
            [peer_id], files, folders, update=data.update,
            exclusions=data.exclusions.rules() if data.exclusions else None,
        )

    with api_errors(QUEUE_UNAVAILABLE):
        job_ids, _ = await manager.file_requests.fulfil(request_id, send)
    return {"job_ids": job_ids, "status": "accepted"}


@router.delete("/file-requests/{direction}/{request_id}")
async def dismiss_file_request(
    direction: Literal["incoming", "outgoing"], request_id: str, request: Request
):
    check_id(request_id)
    with api_errors(REQUESTS_UNAVAILABLE):
        await request.app.state.manager.file_requests.dismiss(direction, request_id)
    return {"status": "dismissed"}


@router.post("/history/{transfer_id}/verify", status_code=202)
async def verify_transfer(transfer_id: str, request: Request):
    """Compare received files with the digests of their transfer."""
    with api_errors(HISTORY_UNAVAILABLE):
        await request.app.state.manager.integrity.start(transfer_id)
    return {"status": "accepted"}


@router.post("/integrity/cancel")
async def cancel_verification(request: Request):
    await request.app.state.manager.integrity.cancel()
    return {"status": "cancelled"}


@router.delete("/integrity")
async def dismiss_verification(request: Request):
    request.app.state.manager.integrity.dismiss()
    return {"status": "dismissed"}


PRESETS_UNAVAILABLE = "Unable to save the preset"


@router.post("/presets")
async def create_preset(data: PresetUpdate, request: Request):
    with api_errors(PRESETS_UNAVAILABLE):
        return await request.app.state.manager.presets.save(data.kind, data.name, data.content())


@router.put("/presets/{preset_id}")
async def update_preset(preset_id: str, data: PresetUpdate, request: Request):
    check_id(preset_id)
    with api_errors(PRESETS_UNAVAILABLE):
        return await request.app.state.manager.presets.save(
            data.kind, data.name, data.content(), preset_id
        )


@router.delete("/presets/{preset_id}")
async def delete_preset(preset_id: str, request: Request):
    check_id(preset_id)
    with api_errors(PRESETS_UNAVAILABLE):
        await request.app.state.manager.presets.delete(preset_id)
    return {"status": "deleted"}
