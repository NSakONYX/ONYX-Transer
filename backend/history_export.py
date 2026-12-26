import csv
import json
import os
from datetime import UTC, datetime
from pathlib import Path
from tempfile import NamedTemporaryFile

from .config import DATA_DIRECTORY

# Keys of saved data and identities of devices stay out of exported files.
FIELDS = (
    "filename",
    "direction",
    "status",
    "device",
    "device_alias",
    "address",
    "kind",
    "total_bytes",
    "network_bytes",
    "reused_bytes",
    "file_count",
    "started_at",
    "finished_at",
    "average_bps",
    "peak_bps",
    "attempts",
    "auto_accepted",
    "location",
    "sha256",
    "error",
)
# A spreadsheet would run text that starts like this as a formula. Some of them also accept
# the full-width characters.
FORMULA = ("=", "+", "-", "@", "\t", "\r", "\n", "\uff1d", "\uff0b", "\uff0d", "\uff20")


def exported(entry, profiles):
    profile = profiles.get(entry["peer_id"], {})
    if entry["mode"] == "update":
        kind = "smart folder update"
    else:
        kind = "file" if entry["file_count"] is None else "folder"
    values = entry | {
        "device": entry["peer_name"],
        "device_alias": profile.get("alias"),
        "address": entry["peer"],
        "kind": kind,
    }
    return {field: values[field] for field in FIELDS}


def cell(value):
    if isinstance(value, str) and value.startswith(FORMULA):
        return f"'{value}"
    return value


def check_target(path, file_format):
    target = Path(path)
    if not target.is_absolute() or target.suffix.lower() != f".{file_format}":
        raise ValueError(f"Choose an absolute path that ends with .{file_format}.")
    if not target.parent.is_dir() or target.is_dir():
        raise ValueError("The folder for the exported file does not exist.")
    if target.parent.resolve().is_relative_to(DATA_DIRECTORY):
        raise ValueError("Choose a folder outside the ONYX Transfer profile.")
    return target


def write_history(entries, target, file_format, profiles):
    """Write entries to a file that replaces the target only when it is complete."""
    count = 0
    temporary = None
    try:
        with NamedTemporaryFile(
            "w", dir=target.parent, delete=False, newline="",
            # Spreadsheet programs need the mark to recognize Unicode.
            encoding="utf-8-sig" if file_format == "csv" else "utf-8",
        ) as file:
            temporary = file.name
            if file_format == "csv":
                writer = csv.DictWriter(file, FIELDS)
                writer.writeheader()
                for entry in entries:
                    row = exported(entry, profiles)
                    writer.writerow({field: cell(value) for field, value in row.items()})
                    count += 1
            else:
                exported_at = json.dumps(datetime.now(UTC).isoformat())
                file.write(
                    '{"format": "onyx-history", "version": 1, '
                    f'"exported_at": {exported_at}, "transfers": ['
                )
                for entry in entries:
                    file.write(",\n" if count else "\n")
                    file.write(json.dumps(exported(entry, profiles), ensure_ascii=False))
                    count += 1
                file.write("\n]}\n")
        os.replace(temporary, target)
        temporary = None
    finally:
        if temporary is not None:
            os.unlink(temporary)
    return count
