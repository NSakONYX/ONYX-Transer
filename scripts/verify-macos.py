"""Verify and smoke-test the signed application on the mounted disk image."""

import argparse
import asyncio
import errno
import json
import os
import plistlib
import re
import secrets
import socket
import subprocess
import sys
import tempfile
from contextlib import asynccontextmanager
from pathlib import Path
from urllib.request import ProxyHandler, Request, build_opener


MACH_O_MAGIC = {
    bytes.fromhex(value)
    for value in ("feedface", "cefaedfe", "feedfacf", "cffaedfe",
                  "cafebabe", "bebafeca", "cafebabf", "bfbafeca")
}
SIGNATURE_CHECK = ["codesign", "--verify", "--strict", "--all-architectures"]


def version_parts(version):
    return tuple(map(int, (version + ".0.0").split(".")[:3]))


def verify_bundle(app, architecture, minimum_version):
    contents = app / "Contents"
    helper = contents / "Helpers/onyx-backend.app/Contents"
    runtime = helper / "MacOS"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if (info["CFBundleIdentifier"] != "app.onyxtransfer.desktop"
            or info["LSMinimumSystemVersion"] != minimum_version
            or not info.get("NSLocalNetworkUsageDescription", "").strip()):
        raise RuntimeError("The application's bundle metadata is incomplete.")

    executables = {contents / "MacOS" / info["CFBundleExecutable"], runtime / "onyx-backend", runtime / "engine"}
    binaries = set()
    app = app.resolve()
    for path in app.rglob("*"):
        if path.is_symlink():
            if not path.resolve(strict=True).is_relative_to(app):
                raise RuntimeError(f"Bundle link points outside the application: {path}")
            continue
        if not path.is_file():
            continue
        with path.open("rb") as file:
            if file.read(4) not in MACH_O_MAGIC:
                continue
        binaries.add(path)
        archs = subprocess.check_output(["xcrun", "lipo", "-archs", path], text=True).split()
        if archs != [architecture]:
            raise RuntimeError(f"Expected {architecture} in {path}, found {archs}")
        build = subprocess.check_output(["xcrun", "vtool", "-show-build", path], text=True)
        versions = re.findall(r"^\s*minos\s+(\d+(?:\.\d+)*)", build, re.MULTILINE)
        if not versions and "LC_VERSION_MIN_MACOSX" in build:
            versions = re.findall(r"^\s*version\s+(\d+(?:\.\d+)*)", build, re.MULTILINE)
        platforms = re.findall(r"^\s*platform\s+(\S+)", build, re.MULTILINE)
        if (not versions or any(version_parts(v) > version_parts(minimum_version) for v in versions)
                or any(platform.lower() not in ("macos", "1") for platform in platforms)):
            raise RuntimeError(f"Unexpected deployment target in {path}\n{build}")
        load_commands = subprocess.check_output(["xcrun", "otool", "-l", path], text=True)
        dependencies = re.findall(
            r"\bcmd LC_(?:LOAD|LOAD_WEAK|LOAD_UPWARD|REEXPORT|LAZY_LOAD)_DYLIB\s+"
            r"cmdsize \d+\s+name (.+?) \(offset \d+\)",
            load_commands,
        )
        for dependency in dependencies:
            if dependency.startswith("/") and not dependency.startswith(("/System/Library/", "/usr/lib/")):
                raise RuntimeError(f"{path} links to a library outside macOS and the bundle: {dependency}")
        subprocess.run([*SIGNATURE_CHECK, path], check=True)
    if not all(path.resolve() in binaries and os.access(path, os.X_OK) for path in executables):
        raise RuntimeError("A required Mach-O executable is missing or lacks execute permission.")
    if not (helper / "Frameworks").is_dir():
        raise RuntimeError("The frozen Python libraries are missing.")
    subprocess.run([*SIGNATURE_CHECK, "--deep", app], check=True)
    print(f"Verified the signed {architecture} app and {len(binaries)} Mach-O files.", flush=True)
    return runtime / "onyx-backend"


@asynccontextmanager
async def backend(executable, workspace, profile):
    token = secrets.token_hex(32)
    environment = os.environ | {
        "HOME": str(workspace),
        "ONYX_API_TOKEN": token,
        "ONYX_DATA_DIR": str(profile),
        "ONYX_ENGINE_PATH": str(workspace / "missing-engine"),
        "PATH": str(workspace / "empty-path"),
        "PYINSTALLER_RESET_ENVIRONMENT": "1",
    }
    for setting in ("PYTHONHOME", "PYTHONPATH", "PYTHONINSPECT"):
        environment.pop(setting, None)

    with tempfile.TemporaryFile() as logs:
        process = await asyncio.create_subprocess_exec(
            executable, cwd=workspace, env=environment, stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE, stderr=logs,
        )
        try:
            message = json.loads(await asyncio.wait_for(process.stdout.readline(), timeout=25))
            yield process, message, token
        except Exception:
            logs.seek(0)
            print(logs.read().decode(errors="replace").replace(token, "<redacted>"), file=sys.stderr)
            raise
        finally:
            process.stdin.close()
            try:
                await asyncio.wait_for(process.wait(), timeout=17)
            except TimeoutError:
                process.kill()
                await process.wait()
                raise


def request(port, token, endpoint, method="GET"):
    opener = build_opener(ProxyHandler({}))
    query = Request(
        f"http://127.0.0.1:{port}/api/{endpoint}", method=method,
        headers={"Authorization": f"Bearer {token}"},
    )
    with opener.open(query, timeout=3) as response:
        return json.load(response)


async def smoke_test(executable, app, workspace):
    async with backend(executable, workspace, app / "profile-must-stay-outside") as (_, message, _):
        if message != {"event": "desktop_error", "code": "invalid_data_directory"}:
            raise RuntimeError(f"Unexpected response for a profile inside the app: {message}")

    profile = workspace / "profile"
    async with backend(executable, workspace, profile) as (process, message, token):
        if message["event"] != "desktop_ready":
            raise RuntimeError(f"The frozen backend did not start: {message}")
        port = message["port"]
        identity = request(port, token, "identity")["fingerprint"]
        job_id = request(port, token, "server/start", method="POST")["job_id"]
        async with asyncio.timeout(12):
            while True:
                job = next(item for item in request(port, token, "state")["jobs"] if item["id"] == job_id)
                if job["ready"]:
                    break
                if job["status"] == "failed":
                    raise RuntimeError(f"The bundled engine did not start: {job['error']}")
                await asyncio.sleep(0.1)
        with socket.create_connection(("127.0.0.1", 7878), timeout=3):
            pass

    if process.returncode != 0:
        raise RuntimeError(f"The backend exited with status {process.returncode} after stdin closed.")
    with socket.socket() as probe:
        probe.settimeout(3)
        if probe.connect_ex(("127.0.0.1", 7878)) != errno.ECONNREFUSED:
            raise RuntimeError("The bundled receiver is still listening after backend shutdown.")

    async with backend(executable, workspace, profile) as (_, message, token):
        if message["event"] != "desktop_ready" or request(message["port"], token, "identity")["fingerprint"] != identity:
            raise RuntimeError(f"The backend could not reopen its profile: {message}")
    print("The bundled backend and receiver started, stopped at owner EOF and preserved the profile.")


def main(disk_image, architecture, app_name, minimum_version, smoke):
    subprocess.run(["hdiutil", "verify", disk_image], check=True)
    with tempfile.TemporaryDirectory(prefix="onyx-macos-verify-") as directory:
        workspace = Path(directory).resolve()
        mount = workspace / "image"
        mount.mkdir()
        subprocess.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, disk_image], check=True)
        try:
            app = mount / app_name
            executable = verify_bundle(app, architecture, minimum_version)
            if smoke:
                asyncio.run(smoke_test(executable, app, workspace))
        finally:
            subprocess.run(["hdiutil", "detach", mount], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("disk_image", type=Path)
    parser.add_argument("architecture", choices=("arm64", "x86_64"))
    parser.add_argument("app_name")
    parser.add_argument("minimum_version")
    parser.add_argument("--smoke", action="store_true")
    main(**vars(parser.parse_args()))
