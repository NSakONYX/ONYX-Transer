import ipaddress
import os
import re
import secrets
import socket
import sys
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent

ENGINE_DIRECTORY = PROJECT_ROOT / "engine"

ENGINE_NAME = "engine.exe" if os.name == "nt" else "engine"

DEFAULT_ENGINE_PATH = ENGINE_DIRECTORY / "target" / "debug" / ENGINE_NAME

PACKAGED = getattr(sys, "frozen", False)
if PACKAGED:
    # The frozen backend and the native engine share an executable directory.
    RUNTIME_DIRECTORY = Path(sys.executable).resolve().parent
    INSTALL_DIRECTORY = RUNTIME_DIRECTORY.parent.parent
    ENGINE_PATH = RUNTIME_DIRECTORY / ENGINE_NAME
    if sys.platform == "darwin":
        helper_path = Path("Contents/Helpers/onyx-backend.app/Contents/MacOS")
        if RUNTIME_DIRECTORY.parts[-len(helper_path.parts):] == helper_path.parts:
            INSTALL_DIRECTORY = RUNTIME_DIRECTORY.parents[len(helper_path.parts) - 1]
    elif sys.platform == "linux":
        appdir = Path(os.environ.get("APPDIR", ""))
        if appdir.is_absolute():
            appdir = appdir.resolve()
            if appdir != Path("/") and INSTALL_DIRECTORY.parent == appdir / "usr" / "lib":
                INSTALL_DIRECTORY = appdir
else:
    INSTALL_DIRECTORY = None
    ENGINE_PATH = (
        Path(os.getenv("ONYX_ENGINE_PATH", str(DEFAULT_ENGINE_PATH))).expanduser().resolve()
    )


CONFIGURED_DATA_DIRECTORY = Path(
    os.getenv("ONYX_DATA_DIR", str(Path.home() / ".onyx-transfer"))
).expanduser()
DATA_DIRECTORY = CONFIGURED_DATA_DIRECTORY.resolve()

DATABASE_PATH = DATA_DIRECTORY / "onyx.db"


DEFAULT_RECEIVE_DIRECTORY = Path.home() / "ONYX-Received"

DEFAULT_DEVICE_NAME = (
    re.sub(r"[^a-zA-Z0-9._-]", "", socket.gethostname())[:64] or "ONYX-Device"
)

MAX_OUTGOING_SESSIONS = 4

# The highest limit in MiB/s that the settings accept.
MAX_BANDWIDTH = 10000

LAN_NETWORKS = tuple(
    ipaddress.IPv4Network(network)
    for network in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "127.0.0.0/8")
)


def lan_ipv4(host):
    ip = ipaddress.IPv4Address(host)
    if not any(ip in network for network in LAN_NETWORKS):
        raise ValueError("Address outside allowed local networks")
    return str(ip)


def validate_address(address):
    host, port = address.rsplit(":", 1)
    ip = lan_ipv4(host)
    port = int(port)
    if not 1 <= port <= 65535:
        raise ValueError("Invalid port")
    return f"{ip}:{port}"


APP_VERSION = "0.10.0-beta"
API_HOST = "127.0.0.1"
API_PORT = 8000

CONFIGURED_TOKEN = os.getenv("ONYX_API_TOKEN")

API_TOKEN = CONFIGURED_TOKEN or secrets.token_urlsafe(32)


class InvalidDataDirectoryError(ValueError):
    pass


def validate_data_directory(path):
    if INSTALL_DIRECTORY is not None and (
        not path.is_absolute() or path.resolve().is_relative_to(INSTALL_DIRECTORY)
    ):
        raise InvalidDataDirectoryError(
            "The profile and receive directory must be absolute paths outside the installation folder."
        )
