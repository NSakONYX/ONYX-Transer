import os
import re
import shutil
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryFile

from .config import DATA_DIRECTORY, validate_data_directory

# Subfolders for received files, from the outside to the inside. Dates are local days. The
# engine creates the folder for the type, because every file can have another one.
ORGANIZE = {
    "none": (),
    "day": ("%Y-%m-%d",),
    "month": ("%Y-%m",),
    "device": ("device",),
    "type": ("type",),
    "device_day": ("device", "%Y-%m-%d"),
    "device_day_type": ("device", "%Y-%m-%d", "type"),
}
# A profile that says "none" follows the settings, and "off" is its own choice.
PROFILE_ORGANIZE = ("off", *ORGANIZE)
RESERVED = re.compile(r"(?i)(con|prn|aux|nul|com[0-9¹²³]|lpt[0-9¹²³]|conin\$|conout\$)")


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


def prepare_request_directory(value):
    directory = Path(prepare_receive_directory(value))
    # Received files must not mix with the keys and the trusted peers.
    if directory.is_relative_to(DATA_DIRECTORY):
        raise ValueError("Choose a folder outside the ONYX Transfer profile.")
    return str(directory)


def device_folder(name, fingerprint):
    """Return a folder name for a device that is valid on every system.

    The name comes from the other device or from the user. Everything that could lead to
    another place or hide a character is replaced.
    """
    folder = re.sub(r"[^\w.+()-]+", "-", name or "").strip(".-_ ")[:64].rstrip(".-_ ")
    if not folder or RESERVED.fullmatch(folder.split(".")[0]):
        folder = f"Device-{fingerprint[:8]}"
    return folder


def prepare_device_directory(value, organize="none", name=None, fingerprint=""):
    """Create the directory for one transfer. Return it, and whether types are separated.

    Only subfolders are created. The chosen folder itself can be missing because a drive
    is not connected, and then nothing must be saved in its place.
    """
    directory = Path(value)
    if not directory.is_dir():
        raise ValueError("The folder is not available")
    parts = ORGANIZE[organize]
    today = datetime.now()
    for part in parts:
        if part == "device":
            directory /= device_folder(name, fingerprint)
        elif part != "type":
            directory /= today.strftime(part)
    return prepare_request_directory(directory), "type" in parts


def space_on_volume(directory):
    """Return an identifier of the volume and its free space in bytes."""
    return os.stat(directory).st_dev, shutil.disk_usage(directory).free
