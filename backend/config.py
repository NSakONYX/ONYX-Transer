import os
import re
import secrets
import socket
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent

ENGINE_DIRECTORY = PROJECT_ROOT / "engine"

ENGINE_NAME = "engine.exe" if os.name == "nt" else "engine"

DEFAULT_ENGINE_PATH = ENGINE_DIRECTORY / "target" / "debug" / ENGINE_NAME

ENGINE_PATH = (
    Path(os.getenv("ONYX_ENGINE_PATH", str(DEFAULT_ENGINE_PATH))).expanduser().resolve()
)


DATA_DIRECTORY = (
    Path(os.getenv("ONYX_DATA_DIR", str(Path.home() / ".onyx-transfer")))
    .expanduser()
    .resolve()
)

DATABASE_PATH = DATA_DIRECTORY / "onyx.db"


DEFAULT_RECEIVE_DIRECTORY = Path.home() / "ONYX-Received"

DEFAULT_DEVICE_NAME = (
    re.sub(r"[^a-zA-Z0-9._-]", "", socket.gethostname())[:64] or "ONYX-Device"
)

MAX_OUTGOING_SESSIONS = 4


API_HOST = "127.0.0.1"
API_PORT = 8000

CONFIGURED_TOKEN = os.getenv("ONYX_API_TOKEN")

API_TOKEN = CONFIGURED_TOKEN or secrets.token_urlsafe(32)
