import json
import os
import queue
import secrets
import subprocess
import sys
import threading
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener

import psutil

ROOT = Path(__file__).resolve().parents[1]
ENGINE = ROOT / "engine" / "target" / "release" / ("engine.exe" if os.name == "nt" else "engine")


class BenchmarkError(RuntimeError):
    pass


class Backend:
    def __init__(self, profile, engine, diagnostics=False):
        self.profile = profile.resolve()
        self.engine = engine.resolve(strict=True)
        self.diagnostics = {"ONYX_DIAGNOSTICS": "1"} if diagnostics else {}
        self.token = secrets.token_urlsafe(32)
        self.events = queue.Queue()
        self.opener = build_opener(ProxyHandler({}))

    def __enter__(self):
        self.process = subprocess.Popen(
            [sys.executable, "-B", "-m", "benchmarks.observe_backend"],
            cwd=ROOT,
            env={
                **os.environ,
                **self.diagnostics,
                "ONYX_API_TOKEN": self.token,
                "ONYX_DATA_DIR": str(self.profile),
                "ONYX_ENGINE_PATH": str(self.engine),
                "PYTHONIOENCODING": "utf-8",
            },
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8",
        )
        self.reader = threading.Thread(target=self.read_stdout, daemon=True)
        self.reader.start()
        try:
            try:
                ready = self.events.get(timeout=30)
            except queue.Empty as error:
                raise BenchmarkError("Timed out waiting for backend startup") from error
            if not isinstance(ready, dict) or ready.get("event") != "desktop_ready":
                raise BenchmarkError(f"Backend failed to start: {ready}")
            self.port = ready["port"]
            return self
        except BaseException:
            self.__exit__()
            raise

    def read_stdout(self):
        try:
            for line in self.process.stdout:
                self.events.put(json.loads(line))
        finally:
            self.events.put(None)

    def __exit__(self, *exc):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=17)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=5)
        self.reader.join(timeout=3)
        self.process.stdout.close()

    def api(self, path, body=None, method=None):
        headers = {"Authorization": f"Bearer {self.token}"}
        if body is not None:
            headers["Content-Type"] = "application/json"
        request = Request(
            f"http://127.0.0.1:{self.port}/api/{path}",
            data=json.dumps(body).encode() if body is not None else None,
            method=method, headers=headers,
        )
        try:
            with self.opener.open(request, timeout=10) as response:
                return json.load(response)
        except HTTPError as error:
            detail = error.read().decode("utf-8", errors="replace")
            raise BenchmarkError(f"{request.get_method()} {path}: HTTP {error.code} {detail}") from error

    def post(self, path, body=None):
        return self.api(path, body, "POST")

    def event(self, timeout):
        try:
            event = self.events.get(timeout=timeout)
        except queue.Empty:
            return None
        if event is None:
            raise BenchmarkError("Backend exited during the benchmark")
        return event


def wait_for(check, seconds, description):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.05)
    raise BenchmarkError(f"Timed out waiting for {description}")


class Resources:
    """Sample cumulative user+system CPU and simultaneous RSS across the process tree."""

    def __init__(self, pid):
        self.root = psutil.Process(pid)
        self.interval = 0.1
        self.stop = threading.Event()
        self.last_cpu = {}
        self.cpu = 0.0
        self.peak_rss = 0
        self.samples = 0
        self.max_processes = 0

    def sample(self, baseline=False):
        rss = 0
        processes = 0
        try:
            tree = [self.root, *self.root.children(recursive=True)]
        except psutil.NoSuchProcess:
            return
        for process in tree:
            try:
                with process.oneshot():
                    key = (process.pid, process.create_time())
                    cpu_times = process.cpu_times()
                    cpu = cpu_times.user + cpu_times.system
                    rss += process.memory_info().rss
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                continue
            previous = self.last_cpu.get(key, cpu if baseline else 0.0)
            self.cpu += max(0.0, cpu - previous)
            self.last_cpu[key] = cpu
            processes += 1
        self.peak_rss = max(self.peak_rss, rss)
        self.max_processes = max(self.max_processes, processes)
        self.samples += 1

    def run(self):
        while not self.stop.wait(self.interval):
            self.sample()

    def __enter__(self):
        self.started = time.monotonic()
        self.sample(baseline=True)
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()
        return self

    def __exit__(self, *exc):
        self.stop.set()
        self.worker.join()
        self.sample()
        self.elapsed = time.monotonic() - self.started

    def report(self):
        return {
            "window_seconds": self.elapsed,
            "interval_seconds": self.interval,
            "samples": self.samples,
            "max_sampled_processes": self.max_processes,
            "sampled_cpu_seconds": self.cpu,
            "mean_cpu_percent_one_core": 100 * self.cpu / self.elapsed,
            "peak_total_rss_bytes": self.peak_rss,
        }
