import os
import secrets
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent

ENGINE_DIRECTORY = PROJECT_ROOT / "engine"

ENGINE_NAME = "engine.exe" if os.name == "nt" else "engine"

DEFAULT_ENGINE_PATH = ENGINE_DIRECTORY / "target" / "debug" / ENGINE_NAME

ENGINE_PATH = (
    Path(os.getenv("ONYX_ENGINE_PATH", str(DEFAULT_ENGINE_PATH))).expanduser().resolve()
)

API_HOST = "127.0.0.1"
API_PORT = 8000

CONFIGURED_TOKEN = os.getenv("ONYX_API_TOKEN")

API_TOKEN = CONFIGURED_TOKEN or secrets.token_urlsafe(32)

MAX_OUTGOING_SESSIONS = 4
