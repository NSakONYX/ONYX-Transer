import os
import shutil
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryFile

from .config import DATA_DIRECTORY, validate_data_directory

# Subfolders for the transfers of one device, named by the local date.
ORGANIZE = {"none": None, "day": "%Y-%m-%d", "month": "%Y-%m"}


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


def prepare_device_directory(value, organize):
    """Create the directory for one transfer from a device with its own folder.

    Only the dated subfolder is created. The chosen folder itself can be missing because
    a drive is not connected, and then nothing must be saved in its place.
    """
    directory = Path(value)
    if not directory.is_dir():
        raise ValueError("The folder is not available")
    if pattern := ORGANIZE[organize]:
        directory /= datetime.now().strftime(pattern)
    return prepare_request_directory(directory)


def space_on_volume(directory):
    """Return an identifier of the volume and its free space in bytes."""
    return os.stat(directory).st_dev, shutil.disk_usage(directory).free
