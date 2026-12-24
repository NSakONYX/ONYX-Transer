import hashlib
import json
import os
import shutil
import time
from pathlib import Path

MIB = 1024**2
GIB = 1024**3
BLOCK = 4 * MIB
SIZES = {"100MiB": 100 * MIB, "1GiB": GIB, "10GiB": 10 * GIB, "50GiB": 50 * GIB}


def write_json(path, data):
    with path.open("x", encoding="utf-8") as file:
        json.dump(data, file, indent=2, ensure_ascii=False, allow_nan=False)
        file.write("\n")


def require_space(directory, size):
    free = shutil.disk_usage(directory).free
    if free < size + 64 * MIB:
        raise ValueError(f"{directory}: need {size} bytes plus 64 MiB free, found {free} bytes")


def generate(directory, size, count, allow_large):
    total = size * count
    if total >= 10 * GIB and not allow_large:
        raise ValueError("Generating 10 GiB or more requires --allow-large")
    require_space(directory.parent.resolve(strict=True), total)
    directory.mkdir()
    created = []
    try:
        for index in range(1, count + 1):
            path = directory / f"onyx-{size}-{index:03d}.bin"
            with path.open("xb") as file:
                created.append(path)
                remaining = size
                while remaining:
                    length = min(BLOCK, remaining)
                    file.write(os.urandom(length))
                    remaining -= length
    except BaseException:
        for path in created:
            path.unlink()
        directory.rmdir()
        raise


def source_files(inputs):
    paths = []
    for path in inputs:
        if path.is_dir():
            paths.extend(sorted(item.resolve(strict=True) for item in path.iterdir() if item.is_file()))
        else:
            paths.append(path.resolve(strict=True))
    if not 1 <= len(paths) <= 256:
        raise ValueError("Select 1–256 files")
    if any(not path.is_file() for path in paths):
        raise ValueError("All sources must be regular files")
    if len({path.name.casefold() for path in paths}) != len(paths):
        raise ValueError("Filenames must be unique, ignoring case")
    return {path.name: path for path in paths}


def hash_file(path):
    start = time.monotonic()
    with path.open("rb") as file:
        before = os.fstat(file.fileno())
        digest = hashlib.file_digest(file, "sha256").hexdigest()
        after = os.fstat(file.fileno())
    if (before.st_size, before.st_mtime_ns) != (after.st_size, after.st_mtime_ns):
        raise ValueError(f"File changed while hashing: {path}")
    return {"size_bytes": after.st_size, "sha256": digest, "sha256_seconds": time.monotonic() - start}


def prepare(inputs):
    return {name: hash_file(path) for name, path in source_files(inputs).items()}


def load_manifest(path):
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or data.get("version") != 1:
        raise ValueError("Expected a version 1 benchmark manifest")
    files = data.get("files")
    if not isinstance(files, dict) or not 1 <= len(files) <= 256:
        raise ValueError("Expected 1–256 manifest entries")
    if len({name.casefold() for name in files}) != len(files):
        raise ValueError("Filenames must be unique, ignoring case")
    for name, info in files.items():
        if (not name or name.startswith(".") or name.endswith((".", " "))
                or any(c in name for c in "/\\:\x00")):
            raise ValueError(f"Unsafe manifest filename: {name!r}")
        if not isinstance(info, dict):
            raise ValueError(f"Malformed manifest entry: {name}")
        size = info.get("size_bytes")
        digest = info.get("sha256")
        if (type(size) is not int or not 0 <= size <= 1024**4
                or not isinstance(digest, str) or len(digest) != 64
                or any(c not in "0123456789abcdef" for c in digest)):
            raise ValueError(f"Invalid size or SHA-256 for {name}")
    return files
