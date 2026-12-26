"""Test the mobile core against a real ONYX Transfer desktop.

Both run in network namespaces of their own, so they never meet an installed application and
can use the usual ports. This needs root on Linux and:

    interop.py <desktop repository> <engine> <console example> [work directory] [--features]

The desktop repository can be an exported release. The interpreter that runs this script also
runs the desktop backend and needs its requirements. With `--features`, only connection
checks, requests for files and the choice of files are tested.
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
# A device answers the next speed test of another one only after ten seconds.
BREAK = 11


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


def tree(path):
    """The digests of all files in a folder, and nothing for its directories."""
    return {str(p.relative_to(path)): digest(p) if p.is_file() else None for p in path.rglob("*")}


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

    def answer(self, accept, base=None, files=None):
        request = self.request()
        decision = {"accept": accept} | ({"base": str(base)} if base else {}) | ({"files": files} if files else {})
        self.call("POST", f"requests/{request['id']}/decision", decision)
        return request

    def send(self, peer, *files, folders=(), update=False):
        return self.call("POST", "transfers/send", {
            "recipients": [peer], "files": [str(file) for file in files],
            "folders": [str(folder) for folder in folders],
        } | ({"update": True} if update else {}))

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

    def answer(self, accept, files=None, base=None):
        request = self.request()
        self.call("answer", id=request["id"], accept=accept, files=files, base=base)
        return request

    def checked(self, fingerprint, test):
        """Check the connection and return the result."""
        self.call("check_link", fingerprint=fingerprint, test=test)
        return lambda: wait("link check on the phone", lambda: (link := self.state()["link"])
            and not link["current"] and next(r for r in link["results"] if r["peer_id"] == fingerprint))

    def verified(self, id):
        """Compare a transfer of the history with its digests."""
        self.call("verify", id=id)
        wait("comparison", lambda: "integrity" not in self.state())
        return next(t for t in self.call("history") if t["id"] == id)["integrity"]["report"]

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


def pair_from_phone(desktop, phone, invitation=None):
    """Pair with the announced desktop, or with the one whose QR code contains this text."""
    if invitation:
        phone.call("pair_with_invitation", text=invitation)
    else:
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


def file_request(device, direction, status):
    return wait(f"{direction} request {status}", lambda: next(
        (r for r in device.state()["file_requests"] if (r["direction"], r["status"]) == (direction, status)), None))


def older_desktop(desktop, phone, step, files):
    """A desktop without the new protocols keeps everything that it had."""
    step("a check recognizes the older desktop")
    result = phone.checked(desktop.id, True)()
    assert result["report"]["problem"]["code"] == "older_version" and result["speed"] is None, result

    step("the older desktop cannot be asked for files")
    phone.call("request_files", fingerprint=desktop.id, text="photos")
    print("   ", file_request(phone, "outgoing", "failed")["error"])

    step("several files of the older desktop come without a choice")
    desktop.send(phone.id, *files)
    request = phone.answer(True)
    assert not request["selectable"] and len(request["files"]) == len(files), request
    assert "selected" not in phone.finished("completed")


def new_features(desktop, phone, step, files, folder):
    received = sorted(path.name for path in phone.downloads.iterdir())
    step("connection check, then a speed test that the desktop allows")
    result = phone.checked(desktop.id, False)()
    assert (result["report"]["problem"], result["report"]["remote"]["platform"]) == (None, "linux"), result
    question = lambda device: wait("question about a test", lambda: next(iter(device.state()["link"]["requests"]), None))
    allow = lambda accept: desktop.call("POST", f"link-requests/{question(desktop)['id']}/decision", {"accept": accept})
    finish = phone.checked(desktop.id, True)
    allow(True)
    result = finish()
    speed = result["speed"]
    assert result["report"]["problem"] is None and speed["latency"]["median_ms"] > 0, result
    for direction in ("upload", "download"):
        assert 0 < speed[direction]["average_bps"] <= speed[direction]["peak_bps"], speed
        print(f"    {direction} {speed[direction]['average_bps'] / MIB:.0f} MiB/s")

    step("the desktop wants a break, then the phone cancels a test, and the desktop declines one")
    refused = lambda: phone.checked(desktop.id, True)()["report"]["problem"]["code"]
    assert refused() == "too_soon"
    time.sleep(BREAK)
    finish = phone.checked(desktop.id, True)
    question(desktop)
    phone.call("cancel_link")
    assert finish()["report"]["problem"]["code"] == "cancelled"
    wait("the question ends", lambda: not desktop.state()["link"]["requests"])
    time.sleep(BREAK)
    finish = phone.checked(desktop.id, True)
    allow(False)
    assert finish()["report"]["problem"]["code"] == "declined"

    step("the desktop tests the phone, which then forbids it")
    def checks():
        return [r for r in desktop.state()["link"]["results"] if r["peer_id"] == phone.id]
    def test_phone():
        before = checks()
        desktop.call("POST", f"peers/{phone.id}/link", {"test": True})
        return lambda: wait("link check on the desktop", lambda: (after := checks()) != before and after)[0]
    finish = test_phone()
    phone.call("answer_link", id=question(phone)["id"], accept=True)
    result = finish()
    assert result["report"]["problem"] is None and result["speed"]["upload"]["average_bps"] > 0, result
    profile = phone.device(desktop.id)["profile"]
    phone.call("profile", fingerprint=desktop.id, profile=profile | {"link_tests": "never"})
    time.sleep(BREAK)
    assert test_phone()()["report"]["problem"]["code"] == "declined"
    phone.call("profile", fingerprint=desktop.id, profile=profile)
    # Test data is never saved.
    assert sorted(path.name for path in phone.downloads.iterdir()) == received
    assert not desktop.received.exists() or not list(desktop.received.iterdir())

    step("phone asks for files, and the desktop sends one")
    phone.call("request_files", fingerprint=desktop.id, text="The contract, please")
    request = file_request(desktop, "incoming", "pending")
    assert request["text"] == "The contract, please" and not phone.state()["requests"], request
    desktop.call("POST", f"file-requests/{request['id']}/send", {"files": [str(files[0])], "folders": []})
    phone.answer(True)
    phone.finished("completed")
    file_request(phone, "outgoing", "accepted")

    step("desktop asks for files: declined, withdrawn, then answered")
    ask = lambda: desktop.call("POST", "file-requests", {"peer_id": phone.id, "text": "Photos"})["id"]
    pending = lambda: file_request(phone, "incoming", "pending")["id"]
    ask()
    phone.call("decline_request", id=pending())
    file_request(desktop, "outgoing", "declined")
    desktop.call("POST", f"file-requests/{ask()}/cancel")
    file_request(phone, "incoming", "withdrawn")
    ask()
    phone.call("send", fingerprint=desktop.id, files=[str(files[1])], request=pending())
    desktop.answer(True)
    phone.finished("completed")
    file_request(desktop, "outgoing", "accepted")
    assert digest(desktop.received / files[1].name) == digest(files[1])
    shutil.rmtree(desktop.received)

    step("the phone accepts two of five files, sorted into subfolders")
    settings = phone.state()["settings"]
    phone.call("settings", settings=settings | {"organize": "device_day_type"})
    desktop.send(phone.id, *files)
    request = phone.answer(True, files=[0, 3])
    assert request["selectable"], request
    transfer = phone.finished("completed")
    phone.call("settings", settings=settings)
    assert transfer["selected"]["accepted_files"] == 2, transfer
    # The receiver only keeps the files that it has chosen, and the sender marks the others.
    chosen = [request["files"][0], request["files"][3]]
    assert [file["name"] for file in transfer["files"]] == [file["name"] for file in chosen], transfer
    for file, offered in zip(transfer["files"], chosen):
        print("   ", file["subfolder"], "/", file["name"])
        assert file["status"] == "done", file
        assert file["subfolder"] == offered["subfolder"] and file["subfolder"].count("/") == 2, file
        assert (phone.downloads / file["subfolder"] / file["name"]).is_file()
    wait("the notice on the desktop", lambda: any(
        (s["direction"], s["accepted_files"], s["offered_files"]) == ("send", 2, 5) for s in desktop.state()["selections"]))

    step("received files are compared with their digests")
    def verified(*expected):
        report = phone.verified(transfer["id"])
        assert tuple(report[key] for key in ("outcome", "matching", "modified", "missing")) == expected, report
    verified("verified", 2, 0, 0)
    paths = [phone.downloads / file["subfolder"] / file["name"] for file in transfer["files"]]
    paths[0].write_bytes(paths[0].read_bytes() + b"x")
    verified("modified", 1, 1, 0)
    paths[0].unlink()
    # As long as something is left, the contents have changed.
    verified("modified", 1, 0, 1)
    paths[1].unlink()
    verified("missing", 0, 0, 2)

    step("the desktop accepts two of five files")
    phone.call("send", fingerprint=desktop.id, files=[str(path) for path in files])
    names = [file["name"] for file in desktop.answer(True, files=[1, 4])["files"]]
    sent = phone.finished("completed")
    assert (sent["selected"]["accepted_files"], sent["selected"]["offered_files"]) == (2, 5), sent
    assert [file["status"] for file in sent["files"]].count("skipped") == 3, sent
    assert sorted(p.name for p in desktop.received.iterdir()) == sorted((names[1], names[4]))
    shutil.rmtree(desktop.received)

    step("phone leaves out a directory of a folder")
    phone.call("send", fingerprint=desktop.id, folder=str(folder),
               exclusions={"directories": ["many"], "files": [], "extensions": ["bin"], "patterns": []})
    desktop.answer(True)
    sent = phone.finished("completed")
    assert sent["files"][0]["folder"]["rules"]["directories"] == ["many"], sent
    copied = desktop.received / folder.name
    assert not (copied / "many").exists() and not list(copied.rglob("*.bin")) and list(copied.rglob("*.jpg"))
    shutil.rmtree(desktop.received)


def main():
    features_only = "--features" in sys.argv
    arguments = [argument for argument in sys.argv[1:] if argument != "--features"]
    repository, engine, console = (Path(path).resolve() for path in arguments[:3])
    root = Path(arguments[3] if len(arguments) > 3 else tempfile.mkdtemp(prefix="onyx-interop-"))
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
    folder = files / "Wakacje 東京 2026"
    (folder / "zdjęcia" / "pusty" / "folder").mkdir(parents=True)
    (folder / "zdjęcia" / "żółw.jpg").write_bytes(os.urandom(MIB))
    (folder / "many").mkdir()
    for number in range(300):
        (folder / "many" / f"{number}.txt").write_text(str(number))
    (folder / "empty.bin").touch()
    os.link(large, folder / "zz large.bin")

    create_network()
    desktop = phone = None

    def step(text):
        print(f"[{time.strftime('%H:%M:%S')}] {text}", flush=True)

    try:
        desktop = Desktop(repository, engine, root)
        phone = Phone(console, root)
        step("discovery and pairing, started by the phone")
        phone.device(desktop.id, lambda d: d["pairing_available"] and not d["paired"])
        invitation = None
        if "link" in desktop.state():
            step("pairing with the QR code of the desktop, which names no other device")
            shown = desktop.call("GET", "pairing/invitation")
            assert shown["addresses"] == [PC_IP], shown
            assert PHONE_IP in phone.state()["device"]["invitation"]
            invitation = shown["code"]
            phone.call("pair_with_invitation", text=invitation.replace(desktop.id, "ab" * 32))
            phone.pairing("verification_failed")
            assert not desktop.state()["pairing"]["sessions"]
        pair_from_phone(desktop, phone, invitation)
        phone.device(desktop.id, lambda d: d["paired"] and d["receiver_available"])

        offered = []
        for name in ("a.jpg", "b.txt", "c.mp4", "d.pdf", "e.dat"):
            offered.append(files / name)
            offered[-1].write_bytes(os.urandom(MIB // 4))
        if "link" in desktop.state():
            new_features(desktop, phone, step, offered, folder)
        else:
            older_desktop(desktop, phone, step, offered)
        for path in offered:
            (phone.downloads / path.name).unlink(missing_ok=True)
        if features_only:
            return step("done")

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
        assert request["files"] == [{"name": small.name, "bytes": small.stat().st_size, "subfolder": ""}]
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

        step("phone sends a folder, pauses and continues")
        settings = phone.state()["settings"]
        phone.call("settings", settings=settings | {"send_limit": 40 * MIB})
        id = phone.call("send", fingerprint=desktop.id, folder=str(folder))
        assert desktop.answer(True)["filename"] == folder.name
        phone.transfer(lambda t: moved(t) > 8 * MIB)
        phone.call("pause", id=id)
        phone.transfer(lambda t: t["status"] == "paused")
        assert not (desktop.received / folder.name).exists()
        phone.call("settings", settings=settings)
        phone.call("resume", id=id)
        assert desktop.answer(True)["resuming"]
        phone.finished("completed")
        assert tree(desktop.received / folder.name) == tree(folder)

        step("desktop sends a folder, its name is already taken")
        (phone.downloads / folder.name).mkdir()
        (phone.downloads / folder.name / "mine.txt").write_text("mine")
        desktop.send(phone.id, folders=[folder])
        request = phone.answer(True)
        assert (request["folder"]["files"], request["taken"]) == (303, [folder.name]), request
        assert phone.finished("completed")["files"][0]["name"] == folder.name + " (1)"
        assert tree(phone.downloads / (folder.name + " (1)")) == tree(folder)
        assert len(tree(phone.downloads / folder.name)) == 1
        shutil.rmtree(phone.downloads / (folder.name + " (1)"))

        step("the phone app dies while it receives a folder, then the desktop continues")
        phone.call("settings", settings=settings | {"receive_limit": 40 * MIB})
        desktop.send(phone.id, folders=[folder])
        phone.answer(True)
        phone.transfer(lambda t: moved(t) > 16 * MIB)
        phone.kill()
        phone.start()
        interrupted = phone.transfer(lambda t: t["direction"] == "receive")
        assert interrupted["status"] == "interrupted", interrupted
        phone.call("settings", settings=settings)
        entry = wait("partial on the desktop", lambda: next(
            (e for e in desktop.state()["resume_entries"] if e["direction"] == "send" and not e["busy"]), None))
        desktop.call("POST", f"partials/{entry['id']}/resume")
        assert phone.answer(True)["resuming"]
        assert phone.finished("completed")["id"] == interrupted["id"]
        assert tree(phone.downloads / (folder.name + " (1)")) == tree(folder)

        step("phone sends only the changes of a folder")
        base = desktop.received / folder.name
        old = tree(base)
        (folder / "many" / "7.txt").write_text("changed")
        (folder / "many" / "8.txt").unlink()
        (folder / "new.txt").write_text("new")
        phone.call("send", fingerprint=desktop.id, folder=str(folder), update=True)
        assert desktop.answer(True, base)["update"]
        sent = phone.finished("completed")["files"][0]["folder"]
        assert sent["update"] and sent["unchanged"] == 301, sent
        assert tree(base) == old
        versions = [path for path in desktop.received.iterdir() if path.is_dir() and path != base]
        assert [tree(path) for path in versions] == [tree(folder)], versions
        shutil.rmtree(desktop.received)

        step("desktop sends only the changes of a folder")
        base = phone.downloads / (folder.name + " (1)")
        old = tree(base)
        desktop.send(phone.id, folders=[folder], update=True)
        request = phone.answer(True, base=0)
        assert request["folder"]["update"], request
        assert [version["name"] for version in request["versions"]] == [base.name], request
        received = phone.finished("completed")["files"][0]
        found = {name: received["folder"][name] for name in ("unchanged", "new_files", "changed_files")}
        assert found == {"unchanged": 301, "new_files": 1, "changed_files": 1}, received
        assert received["name"] == folder.name + " (2)"
        assert tree(phone.downloads / received["name"]) == tree(folder) and tree(base) == old
        summary = next(t["update_summary"] for t in desktop.state()["transfers"]
            if t["direction"] == "send" and t["update_summary"])
        assert (summary["identical_files"], summary["needed_files"]) == (301, 2), summary

        step("the phone app dies while it receives changes, then the desktop continues")
        (folder / "more.bin").write_bytes(os.urandom(64 * MIB))
        phone.call("settings", settings=settings | {"receive_limit": 40 * MIB})
        desktop.send(phone.id, folders=[folder], update=True)
        assert len(phone.answer(True, base=0)["versions"]) == 2
        phone.transfer(lambda t: t["files"][0]["folder"].get("unchanged") == 303
            and moved(t) - t["files"][0]["folder"]["reused_bytes"] > 16 * MIB)
        phone.kill()
        phone.start()
        phone.call("settings", settings=settings)
        # The earlier version is not needed any more.
        shutil.rmtree(phone.downloads / received["name"])
        entry = wait("partial on the desktop", lambda: next(
            (e for e in desktop.state()["resume_entries"] if e["direction"] == "send" and not e["busy"]), None))
        desktop.call("POST", f"partials/{entry['id']}/resume")
        request = phone.answer(True)
        assert request["resuming"] and not request["versions"], request
        received = phone.finished("completed")["files"][0]
        assert received["folder"]["unchanged"] == 303, received
        assert tree(phone.downloads / received["name"]) == tree(folder)
        (folder / "more.bin").unlink()

        step("phone accepts files of the desktop without asking")
        profile = phone.device(desktop.id)["profile"]
        phone.call("profile", fingerprint=desktop.id, profile=profile | {"auto_accept": True})
        phone.device(desktop.id, lambda d: d["online"])
        desktop.send(phone.id, last)
        accepted = phone.finished("completed")
        assert accepted["auto_accepted"] and digest(phone.downloads / last.name) == digest(last), accepted
        desktop.send(phone.id, last)
        assert "same name" in phone.answer(False)["notice"]
        phone.finished("declined")
        phone.call("profile", fingerprint=desktop.id, profile=profile)

        step("a waiting transfer survives the end of the phone app")
        for path in (small, empty, last):
            phone.call("send", fingerprint=desktop.id, files=[str(path)])
        wait("two requests", lambda: len(desktop.state()["pending_requests"]) == 2)
        queued = phone.transfer(lambda t: t["status"] == "queued")
        assert (queued["files"][0]["name"], queued["wait"]) == (last.name, "turn"), queued
        phone.kill()
        wait("no request", lambda: not desktop.state()["pending_requests"])
        phone.start()
        assert desktop.answer(True)["filename"] == last.name
        wait("the waiting file", lambda: len(phone.state()["transfers"]) == 2)
        assert digest(desktop.received / last.name) == digest(last)
        for transfer in phone.state()["transfers"]:
            assert transfer["status"] == "interrupted", transfer
            phone.call("cancel", id=transfer["id"])
        shutil.rmtree(desktop.received)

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
