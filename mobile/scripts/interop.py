"""Test the mobile core against a real ONYX Transfer desktop.

Both run in network namespaces of their own, so they never meet an installed application and
can use the usual ports. This needs root on Linux and:

    interop.py <desktop repository> <engine> <console example> [work directory]

The desktop repository can be an exported release. The interpreter that runs this script also
runs the desktop backend and needs its requirements.
"""

import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

PC, PHONE = "onyx-test-pc", "onyx-test-phone"
PC_IP, PHONE_IP = "192.168.177.1", "192.168.177.2"
TOKEN = "interop"
MIB = 1024 * 1024


def run(*command):
    subprocess.run(command, check=True)


def create_network():
    remove_network()
    for name in (PC, PHONE):
        run("ip", "netns", "add", name)
    run("ip", "link", "add", "onyx0", "netns", PC, "type", "veth", "peer", "name", "onyx0", "netns", PHONE)
    for name, address in ((PC, PC_IP), (PHONE, PHONE_IP)):
        inside = ("ip", "-n", name)
        run(*inside, "address", "add", address + "/24", "broadcast", "192.168.177.255", "dev", "onyx0")
        run(*inside, "link", "set", "lo", "up")
        run(*inside, "link", "set", "onyx0", "up")
        run(*inside, "route", "add", "default", "dev", "onyx0")


def remove_network():
    for name in (PC, PHONE):
        subprocess.run(("ip", "netns", "delete", name), stderr=subprocess.DEVNULL)


def wait(what, check, seconds=30):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.05)
    raise AssertionError(f"Timed out: {what}")


def digest(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


class Desktop:
    def __init__(self, repository, engine, root):
        self.received = root / "home" / "ONYX-Received"
        (root / "home").mkdir(parents=True)
        environment = os.environ | {
            "HOME": str(root / "home"),
            "ONYX_DATA_DIR": str(root / "profile"),
            "ONYX_ENGINE_PATH": str(engine),
            "ONYX_API_TOKEN": TOKEN,
            "PYTHONDONTWRITEBYTECODE": "1",
        }
        self.log = open(root / "desktop.log", "w")
        self.process = subprocess.Popen(
            ("ip", "netns", "exec", PC, sys.executable, "-m", "uvicorn", "backend.main:app",
             "--host", "127.0.0.1", "--port", "8000", "--log-level", "warning"),
            cwd=repository, env=environment, stdout=self.log, stderr=self.log,
        )
        wait("desktop", self.is_ready)
        self.id = self.call("GET", "identity")["fingerprint"]

    def call(self, method, path, body=None):
        # The API listens only inside the namespace.
        code = (
            "import sys, urllib.request as r\n"
            "q = r.Request(sys.argv[2], method=sys.argv[1], data=sys.stdin.buffer.read() or None,"
            " headers={'Authorization': 'Bearer ' + sys.argv[3], 'Content-Type': 'application/json'})\n"
            "try: sys.stdout.buffer.write(r.urlopen(q, timeout=20).read())\n"
            "except r.HTTPError as e: sys.stderr.buffer.write(e.read()); sys.exit(3)\n"
        )
        result = subprocess.run(
            ("ip", "netns", "exec", PC, sys.executable, "-c", code, method,
             "http://127.0.0.1:8000/api/" + path, TOKEN),
            input=b"" if body is None else json.dumps(body).encode(), capture_output=True,
        )
        if result.returncode:
            raise RuntimeError(result.stderr.decode())
        return json.loads(result.stdout)

    def is_ready(self):
        if self.process.poll() is not None:
            raise RuntimeError("The desktop has ended")
        try:
            return self.state()["receiver"]
        except RuntimeError:
            return None

    def state(self):
        return self.call("GET", "state")

    def pairing(self, phase):
        def find():
            pairing = self.state()["pairing"]
            return next((s for s in pairing["sessions"] + pairing["results"] if s["phase"] == phase), None)
        return wait(f"desktop pairing phase {phase}", find)

    def act(self, phase, action, code=None):
        session = self.pairing(phase)["id"]
        self.call("POST", f"pairing/{session}/action", {"action": action} | ({"code": code} if code else {}))

    def request(self):
        return wait("request on the desktop", lambda: next(
            (r for r in self.state()["pending_requests"] if r.get("status") != "responded"), None))

    def answer(self, accept):
        request = self.request()
        self.call("POST", f"requests/{request['id']}/decision", {"accept": accept})
        return request

    def send(self, peer, *files, folders=()):
        return self.call("POST", "transfers/send", {
            "recipients": [peer], "files": [str(file) for file in files],
            "folders": [str(folder) for folder in folders],
        })

    def finished(self, status, *names):
        def find():
            transfers = self.state()["transfers"]
            return all(any(t["filename"] == name and t["status"] == status for t in transfers) for name in names)
        wait(f"{names} {status} on the desktop", find, 90)

    def stop(self):
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGINT)
            self.process.wait(20)


class Phone:
    def __init__(self, console, root):
        self.console, self.root = console, root
        self.downloads = root / "phone" / "downloads"
        self.log = open(root / "phone.log", "a")
        self.start()

    def start(self):
        self.process = subprocess.Popen(
            ("ip", "netns", "exec", PHONE, str(self.console), str(self.root / "phone")),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, text=True,
        )
        self.id = self.state()["device"]["fingerprint"]
        wait("receiver of the phone", lambda: self.state()["receiver"]["running"])

    def kill(self):
        self.process.kill()
        self.process.wait()

    def call(self, command, **arguments):
        self.process.stdin.write(json.dumps({"command": command} | arguments) + "\n")
        self.process.stdin.flush()
        answer = json.loads(self.process.stdout.readline())
        if "error" in answer:
            raise RuntimeError(answer["error"])
        return answer["result"]

    def state(self):
        return self.call("state")

    def device(self, fingerprint, check=lambda device: True):
        def find():
            devices = self.state()["devices"]
            return next((d for d in devices if d["fingerprint"] == fingerprint and check(d)), None)
        return wait("device on the phone", find)

    def pairing(self, phase, check=lambda session: True):
        def find():
            pairing = self.state()["pairing"]
            sessions = pairing["sessions"] + pairing["results"]
            return next((s for s in sessions if s["phase"] == phase and check(s)), None)
        return wait(f"phone pairing phase {phase}", find)

    def act(self, phase, action, code=None, check=lambda session: True):
        self.call("pairing_action", id=self.pairing(phase, check)["id"], action=action, code=code)

    def request(self):
        return wait("request on the phone", lambda: next(
            (r for r in self.state()["requests"] if not r["answered"]), None))

    def answer(self, accept):
        request = self.request()
        self.call("answer", id=request["id"], accept=accept)
        return request

    def finished(self, status):
        """Wait until nothing is left to do, and return the last finished transfer."""
        def find():
            state = self.state()
            history = self.call("history")
            return not state["transfers"] and not state["requests"] and history and history[0]
        transfer = wait("end on the phone", find, 90)
        assert transfer["status"] == status, transfer
        return transfer

    def transfer(self, check):
        return wait("transfer on the phone", lambda: next(
            (t for t in self.state()["transfers"] if check(t)), None), 60)


def moved(transfer):
    return sum(file["transferred"] for file in transfer["files"])


def pair_from_phone(desktop, phone):
    phone.call("pair", fingerprint=desktop.id)
    desktop.act("request", "accept")
    code = desktop.call("GET", f"pairing/{desktop.pairing('code')['id']}/code")["code"]
    phone.act("code", "submit", "00000000" if code != "00000000" else "11111111")
    phone.act("code", "submit", code, lambda session: session["incorrect"])
    phone.act("confirm", "confirm")
    desktop.act("confirm", "confirm")
    phone.pairing("success")
    desktop.pairing("success")


def pair_from_desktop(desktop, phone):
    address = f"{PHONE_IP}:7878"
    wait("phone on the desktop", lambda: any(
        d["peer_id"] == phone.id
        for d in desktop.state()["devices"]))
    desktop.call("POST", "pairing", {"fingerprint": phone.id, "address": address})
    phone.act("request", "accept")
    code = phone.call("pairing_code", id=phone.pairing("code")["id"])
    desktop.act("code", "submit", code)
    desktop.act("confirm", "confirm")
    phone.act("confirm", "confirm")
    phone.pairing("success")


def main():
    repository, engine, console = (Path(path).resolve() for path in sys.argv[1:4])
    root = Path(sys.argv[4] if len(sys.argv) > 4 else tempfile.mkdtemp(prefix="onyx-interop-"))
    shutil.rmtree(root, ignore_errors=True)
    files = root / "files"
    files.mkdir(parents=True)
    small = files / "Zażółć gęślą 東京.txt"
    small.write_text("hello from the other side\n")
    empty = files / "empty.bin"
    empty.touch()
    last = files / "zz last.txt"
    last.write_text("sent after the others\n")
    large = files / "large.bin"
    with open(large, "wb") as file:
        for _ in range(20):
            file.write(os.urandom(MIB) * 8)
    folder = files / "folder"
    folder.mkdir()
    (folder / "inside.txt").write_text("x")

    create_network()
    desktop = phone = None

    def step(text):
        print(f"[{time.strftime('%H:%M:%S')}] {text}", flush=True)

    try:
        desktop = Desktop(repository, engine, root)
        phone = Phone(console, root)
        step("discovery and pairing, started by the phone")
        phone.device(desktop.id, lambda d: d["pairing_available"] and not d["paired"])
        pair_from_phone(desktop, phone)
        phone.device(desktop.id, lambda d: d["paired"] and d["receiver_available"])

        step("phone sends one file")
        phone.call("send", fingerprint=desktop.id, files=[str(small)])
        assert desktop.answer(True)["filename"] == small.name
        sent = phone.finished("completed")
        assert sent["files"][0]["sha256"] == digest(small) == digest(desktop.received / small.name)

        step("phone sends several files with one question")
        (desktop.received / small.name).unlink()
        phone.call("send", fingerprint=desktop.id, files=[str(p) for p in (small, empty, large)])
        assert len(desktop.answer(True)["files"]) == 3
        phone.finished("completed")
        for path in (small, empty, large):
            assert digest(path) == digest(desktop.received / path.name)
        shutil.rmtree(desktop.received)

        step("desktop declines")
        phone.call("send", fingerprint=desktop.id, files=[str(small)])
        desktop.answer(False)
        phone.finished("declined")

        step("desktop sends one file")
        desktop.send(phone.id, small)
        request = phone.answer(True)
        assert request["files"] == [{"name": small.name, "bytes": small.stat().st_size}]
        phone.finished("completed")
        desktop.finished("completed", small.name)
        assert digest(small) == digest(phone.downloads / small.name)

        step("desktop sends several files, one name is already taken")
        desktop.send(phone.id, small, empty, large)
        assert len(phone.answer(True)["files"]) == 3
        received = phone.finished("completed")
        names = {file["name"] for file in received["files"]}
        assert names == {"Zażółć gęślą 東京 (1).txt", empty.name, large.name}, names
        for name, path in zip(sorted(names), sorted((small, empty, large), key=lambda p: p.name)):
            assert digest(path) == digest(phone.downloads / name)
        desktop.finished("completed", large.name)
        (phone.downloads / large.name).unlink()

        step("phone declines")
        desktop.send(phone.id, empty)
        phone.answer(False)
        phone.finished("declined")

        step("desktop learns that the phone does not support folders")
        desktop.send(phone.id, folders=[folder])
        failed = wait("refused folder", lambda: next(
            (job for job in desktop.state()["jobs"] if job.get("filename") == folder.name and job["error"]), None))
        assert "cannot receive folders" in failed["error"], failed
        assert not phone.state()["requests"]

        step("phone pauses and continues")
        id = phone.call("send", fingerprint=desktop.id, files=[str(large), str(last)])
        desktop.answer(True)
        phone.transfer(lambda t: moved(t) > 8 * MIB)
        phone.call("pause", id=id)
        paused = phone.transfer(lambda t: t["status"] == "paused")
        assert 0 < moved(paused) < large.stat().st_size, paused
        phone.call("resume", id=id)
        assert desktop.answer(True)["resuming"]
        wait("second request", lambda: any(
            not r["resuming"] for r in desktop.state()["pending_requests"]))
        desktop.answer(True)
        phone.finished("completed")
        assert digest(large) == digest(desktop.received / large.name)
        shutil.rmtree(desktop.received)

        step("phone cancels")
        id = phone.call("send", fingerprint=desktop.id, files=[str(large)])
        desktop.answer(True)
        phone.transfer(lambda t: moved(t) > 8 * MIB)
        phone.call("cancel", id=id)
        phone.finished("cancelled")
        assert not (desktop.received / large.name).exists()

        step("the phone app dies while it sends, then continues")
        id = phone.call("send", fingerprint=desktop.id, files=[str(large)])
        desktop.answer(True)
        phone.transfer(lambda t: moved(t) > 16 * MIB)
        phone.kill()
        phone.start()
        interrupted = phone.transfer(lambda t: t["id"] == id)
        assert interrupted["status"] == "interrupted", interrupted
        phone.call("resume", id=id)
        assert desktop.answer(True)["resuming"]
        phone.finished("completed")
        assert digest(large) == digest(desktop.received / large.name)

        step("the phone app dies while it receives, then the desktop continues")
        phone.device(desktop.id, lambda d: d["online"])
        desktop.send(phone.id, large)
        phone.answer(True)
        phone.transfer(lambda t: moved(t) > 16 * MIB)
        phone.kill()
        phone.start()
        interrupted = phone.transfer(lambda t: t["direction"] == "receive")
        assert interrupted["status"] == "interrupted", interrupted
        assert not (phone.downloads / large.name).exists()
        entry = wait("partial on the desktop", lambda: next(
            (e for e in desktop.state()["resume_entries"] if e["direction"] == "send" and not e["busy"]), None))
        desktop.call("POST", f"partials/{entry['id']}/resume")
        assert phone.answer(True)["resuming"]
        assert phone.finished("completed")["id"] == interrupted["id"]
        assert digest(large) == digest(phone.downloads / large.name)

        step("connection by address without announcements")
        settings = phone.state()["settings"]
        phone.call("settings", settings=settings | {"automatic_discovery": False})
        phone.call("connect", address=PC_IP)
        connection = wait("connection", lambda: (c := phone.state()["connection"]) and c["status"] != "connecting" and c)
        assert (connection["status"], connection["fingerprint"]) == ("paired", desktop.id), connection
        phone.call("send", fingerprint=desktop.id, files=[str(empty)])
        desktop.answer(True)
        phone.finished("completed")

        step("a device without trust is refused by the desktop")
        desktop.call("DELETE", f"peers/{phone.id}")
        phone.call("send", fingerprint=desktop.id, files=[str(small)])
        failed = phone.transfer(lambda t: t["status"] in ("failed", "interrupted"))
        assert not desktop.state()["pending_requests"]
        print("   ", failed["status"], "-", failed["message"])
        phone.call("cancel", id=failed["id"])

        step("a device without trust is refused by the phone")
        phone.call("remove_device", fingerprint=desktop.id)
        phone.call("settings", settings=settings)
        phone.call("connect", address=PC_IP)
        connection = wait("connection", lambda: (c := phone.state()["connection"]) and c["status"] != "connecting" and c)
        assert connection["status"] == "unknown", connection

        step("pairing, started by the desktop")
        pair_from_desktop(desktop, phone)
        phone.call("remove_device", fingerprint=desktop.id)
        wait("phone on the desktop", lambda: any(
            d.get("receiver_available") for d in desktop.state()["devices"]))
        desktop.send(phone.id, small)
        failed = wait("refusal", lambda: next(
            (job for job in reversed(desktop.state()["jobs"]) if job.get("filename") == small.name and job["error"]),
            None), 60)
        print("   ", failed["error"])
        assert not phone.state()["requests"]
        step("done")
    except BaseException:
        if desktop and phone:
            print(json.dumps({"desktop": desktop.state(), "phone": phone.state()}, indent=1), file=open(root / "state.json", "w"))
        raise
    finally:
        if phone:
            phone.kill()
        if desktop:
            desktop.stop()
        remove_network()


if __name__ == "__main__":
    main()
