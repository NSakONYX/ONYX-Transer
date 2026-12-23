import asyncio
import ipaddress
import secrets
from pathlib import Path

from fastapi import APIRouter, Depends, HTTPException, Request
from fastapi.security import HTTPAuthorizationCredentials, HTTPBearer

from .config import API_TOKEN
from .models import SendRequest

security = HTTPBearer(auto_error=False)


async def require_token(credentials: HTTPAuthorizationCredentials = Depends(security)):
    if credentials is None:
        raise HTTPException(status_code=401, detail="API token required")

    if not secrets.compare_digest(credentials.credentials.encode(), API_TOKEN.encode()):
        raise HTTPException(status_code=401, detail="Invalid API token")


router = APIRouter(prefix="/api", dependencies=[Depends(require_token)])


def validate_send_request(data):
    try:
        host, port = data.address.rsplit(":", 1)

        ip = ipaddress.IPv4Address(host)

        port = int(port)

        allowed_networks = [
            ipaddress.ip_network("10.0.0.0/8"),
            ipaddress.ip_network("172.16.0.0/12"),
            ipaddress.ip_network("192.168.0.0/16"),
            ipaddress.ip_network("169.254.0.0/16"),
            ipaddress.ip_network("127.0.0.0/8"),
        ]

        if not any(ip in network for network in allowed_networks):
            raise ValueError("Address outside allowed local networks")

        if not 1 <= port <= 65535:
            raise ValueError("Invalid port")

        address = f"{ip}:{port}"

        files = []

        for filepath in data.files:
            path = Path(filepath)

            if not path.is_absolute():
                raise ValueError(f"Absolute path required: {filepath}")

            path = path.resolve(strict=True)

            if not path.is_file():
                raise ValueError(f"Not a regular file: {filepath}")

            files.append(str(path))

        return address, files

    except (ValueError, OSError) as error:
        raise HTTPException(status_code=400, detail=str(error)) from error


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

    return manager.snapshot()["devices"]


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


@router.post("/server/start", status_code=202)
async def start_server(request: Request):
    manager = request.app.state.manager

    try:
        job_id = await manager.start_server()

        return {"job_id": job_id, "status": "accepted"}

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))

    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error))


@router.post("/server/stop")
async def stop_server(request: Request):
    manager = request.app.state.manager

    try:
        await manager.stop_server()

        return {"status": "stopped"}

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))


@router.post("/transfers/send", status_code=202)
async def send_files(data: SendRequest, request: Request):
    manager = request.app.state.manager

    address, files = await asyncio.to_thread(validate_send_request, data)

    try:
        job_id = await manager.send_files(address, files)

        return {"job_id": job_id, "status": "accepted"}

    except RuntimeError as error:
        raise HTTPException(status_code=409, detail=str(error))

    except OSError as error:
        raise HTTPException(status_code=503, detail=str(error))
