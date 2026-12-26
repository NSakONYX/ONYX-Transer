"""Write what is known about the connection to a device as a text or as JSON.

A report never contains keys, certificates, tokens or pairing codes, because none of its
sources has them. Names, addresses, identities and paths are left out unless the user
wants them.
"""

import asyncio
import json
import os
import platform
import re
from datetime import UTC, datetime
from tempfile import NamedTemporaryFile

from .config import APP_VERSION
from .directories import space_on_volume

MAX_ERRORS = 10
UNLIMITED = "unlimited"
# What a missing value means in the text. Everything else is not known.
MISSING = {
    "problem": "none", "receiver_error": "none", "speed_test": "not measured",
    "local_test": "not measured", "upload": "not measured", "download": "not measured",
}
ADDRESS = re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b")
IDENTITY = re.compile(r"\b[0-9a-fA-F]{32,}\b")
# A Windows or Unix path up to the end of a sentence or a quotation.
PATH = re.compile(r"(?:\b[A-Za-z]:[\\/]|\\\\|(?<![\w.])/(?=\w))[^\"“”'\n]*")
QUOTED = re.compile(r"“[^”]*”")


def cleaned(text, names=()):
    """Remove from a message what identifies a device, a person or a file."""
    if text is None:
        return None
    text = QUOTED.sub("“…”", text)
    text = ADDRESS.sub("[address]", IDENTITY.sub("[identity]", text))
    text = PATH.sub("[path]", text)
    for name in sorted(filter(None, names), key=len, reverse=True):
        text = re.sub(rf"(?i)(?<!\w){re.escape(name)}(?!\w)", "[name]", text)
    return text


def measurement(value):
    return value and {key: value[key] for key in ("bytes", "ms", "average_bps", "peak_bps", "stability")}


def collect(manager, peer_id, errors, free, anonymous):
    profile = manager.profiles.get(peer_id)
    names = {
        manager.profiles.names.get(peer_id), profile["alias"], manager.settings["device_name"]
    }

    def text(value):
        return cleaned(value, names) if anonymous else value

    result = manager.link.results.get(peer_id, {})
    report = result.get("report") or {}
    problem = report.get("problem")
    remote = report.get("remote") or {}
    speed = result.get("speed") or {}
    local = (manager.link.local or {}).get("report") or {}
    receiver = manager.receiver.snapshot()
    device = next(
        (item for item in manager.get_devices() if item["peer_id"] == peer_id), None
    )
    content = {
        "format": "onyx-link-report",
        "version": 1,
        "created_at": datetime.now(UTC).isoformat(),
        "anonymous": anonymous,
        "this_device": {
            "app": APP_VERSION,
            "platform": platform.system(),
            "platform_version": platform.release(),
            "receiver_state": receiver["status"],
            "receiver_error": text(receiver["error"]),
            "send_limit_bps": manager.bandwidth_limit("send_limit") or UNLIMITED,
            "receive_limit_bps": manager.bandwidth_limit("receive_limit") or UNLIMITED,
            "discovery": manager.settings["automatic_discovery"],
            "free_bytes_in_receive_folder": free,
        },
        "other_device": {
            "app": remote.get("app"),
            "platform": remote.get("platform"),
            "protocols": remote.get("protocols"),
            "send_limit_bps": remote.get("send_limit") or (UNLIMITED if remote else None),
            "receive_limit_bps": remote.get("receive_limit") or (UNLIMITED if remote else None),
            "discovered": device is not None,
            "receiver_available": device["receiver_available"] if device else None,
            "last_seen": profile["last_seen"],
        },
        "connection": {
            "checked_at": result.get("checked_at"),
            "last_contact": result.get("last_contact"),
            "negotiated_protocol": report.get("negotiated"),
            "connect_ms": report.get("connect_ms"),
            "latency": report.get("latency"),
            "problem": problem and {
                "code": problem["code"], "message": text(problem["message"])
            },
        },
        "speed_test": speed and {
            "tested_at": speed["tested_at"],
            "scope": "Encrypted ONYX Transfer connection without storage",
            "latency": speed["latency"],
            "upload": measurement(speed["upload"]),
            "download": measurement(speed["download"]),
        } or None,
        "local_test": local and {
            key: local.get(key)
            for key in ("test_bytes", "write_bps", "read_bps", "read_cached", "hash_bps")
        } or None,
        "recent_errors": [
            {"at": error["finished_at"], "status": error["status"], "message": text(error["error"])}
            for error in errors
        ],
    }
    if not anonymous:
        content["this_device"]["name"] = manager.settings["device_name"]
        content["this_device"]["address"] = report.get("local_address")
        content["other_device"]["name"] = manager.profiles.label(peer_id)
        content["other_device"]["address"] = report.get("address") or profile["address"]
        content["other_device"]["identity"] = peer_id
    return content


def readable(content):
    """Return the same content as lines of text."""
    def speed(value):
        return f"{value * 8 / 1e6:.1f} Mbit/s ({value / 1e6:.1f} MB/s)"

    def value_of(key, value):
        if value is None:
            return MISSING.get(key, "not known")
        if isinstance(value, str):
            return value
        if isinstance(value, bool):
            return "yes" if value else "no"
        if key.endswith("_bps"):
            return speed(value)
        if key == "stability":
            return f"{value:.0f}%"
        if isinstance(value, float):
            return f"{value:.2f}"
        if isinstance(value, list):
            return ", ".join(map(str, value)) or "none"
        return str(value)

    lines = ["ONYX Transfer connection report", ""]

    def add(title, values, indent=""):
        lines.append(f"{indent}{title}")
        for key, value in values.items():
            label = key.removesuffix("_bps").replace("_", " ")
            if isinstance(value, dict):
                add(label, value, indent + "  ")
            else:
                lines.append(f"{indent}  {label}: {value_of(key, value)}")

    for key, value in content.items():
        label = key.replace("_", " ").capitalize()
        if key == "recent_errors":
            lines.append(label)
            lines.extend(
                f"  {error['at']}  {error['status']}: {error['message']}" for error in value
            )
            if not value:
                lines.append("  none")
        elif isinstance(value, dict):
            add(label, value)
            lines.append("")
        elif key not in ("format", "version"):
            lines.append(f"{label}: {value_of(key, value)}")
            if key != "created_at":
                lines.append("")
    return "\n".join(lines) + "\n"


async def write_report(manager, peer_id, target, file_format, anonymous):
    if peer_id not in manager.profiles.names:
        raise LookupError("Device is not paired")
    errors = await asyncio.to_thread(manager.database.recent_errors, peer_id, MAX_ERRORS)
    try:
        async with asyncio.timeout(4):
            _, free = await asyncio.to_thread(
                space_on_volume, manager.settings["receive_directory"]
            )
    except OSError:
        free = None
    content = collect(manager, peer_id, errors, free, anonymous)
    text = (
        json.dumps(content, ensure_ascii=False, indent=2) + "\n"
        if file_format == "json" else readable(content)
    )

    def write():
        temporary = None
        try:
            with NamedTemporaryFile(
                "w", dir=target.parent, delete=False, encoding="utf-8", newline="\n"
            ) as file:
                temporary = file.name
                file.write(text)
            os.replace(temporary, target)
            temporary = None
        finally:
            if temporary is not None:
                os.unlink(temporary)

    await asyncio.to_thread(write)
