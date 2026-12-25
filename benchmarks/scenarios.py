import time
from contextlib import nullcontext
from itertools import pairwise
from statistics import fmean, median

from .datasets import MIB, hash_file, require_space, source_files
from .relay import CutRelay
from .runtime import BenchmarkError, Resources, wait_for

TERMINAL = {
    "transfer_completed": "completed",
    "transfer_interrupted": "interrupted",
    "transfer_cancelled": "cancelled",
    "transfer_failed": "failed",
}


MAX_RATE_SAMPLES = 512


class RateSamples:
    """Copying speed over time, at a resolution of at least one second."""

    def __init__(self, at, position):
        self.interval = 1.0
        self.points = [(at, position)]

    def add(self, at, position):
        if at - self.points[-1][0] < self.interval:
            return
        self.points.append((at, position))
        if len(self.points) > MAX_RATE_SAMPLES:
            self.points = self.points[::2]
            self.interval *= 2

    def report(self):
        rates = [
            (after[1] - before[1]) / MIB / (after[0] - before[0])
            for before, after in pairwise(self.points)
        ]
        if len(rates) < 4:
            return None
        ordered = sorted(rates)
        quarter = len(rates) // 4
        return {
            "minimum_interval_seconds": self.interval,
            "slowest": ordered[0],
            "median": median(ordered),
            "fastest": ordered[-1],
            "first_quarter_mean": fmean(rates[:quarter]),
            "last_quarter_mean": fmean(rates[-quarter:]),
            "samples": [round(rate, 2) for rate in rates],
        }


def offered_files(request):
    # Several files arrive as one request that lists them.
    listed = request.get("files") or [
        {"name": request["filename"], "bytes": request["total_bytes"]}
    ]
    return {file["name"]: file["bytes"] for file in listed}


class Measurements:
    def __init__(self, direction, files, peer):
        self.direction = direction
        self.files = files
        self.peer = peer
        self.started = None
        self.ended = None
        self.attempts = {}
        self.sessions = {}
        self.last_print = {}
        self.rates = {}

    def observe(self, message):
        event = message["data"]
        event_type = event["event"]
        at = message["at"]
        if (self.direction == "receive" and event_type == "incoming_request" and self.started is None
                and event["peer_id"] == self.peer and offered_files(event).keys() <= self.files.keys()):
            self.started = at
        if event_type == "session_started" and event["direction"] == self.direction:
            self.sessions[(message["pid"], event["session_id"])] = [at, None]
        if event_type == "session_finished":
            session = self.sessions.get((message["pid"], event["session_id"]))
            if session:
                session[1] = at
        transfer = event.get("transfer")
        if not transfer or transfer["direction"] != self.direction or transfer.get("peer_id") != self.peer:
            return None
        name = transfer["filename"]
        if name not in self.files:
            return None
        key = (message["pid"], transfer["id"])
        row = self.attempts.setdefault(key, {
            "filename": name,
            "total_bytes": transfer["total_bytes"],
            "resume_key": transfer.get("resume_key"),
            "engine_pid": message["pid"],
            "engine_session_id": transfer["session_id"],
            "status": "active",
        })
        if event_type == "transfer_awaiting_receiver":
            row["offer_at"] = at
        elif event_type == "transfer_started":
            row.update(copy_start_at=at, offset_bytes=event["offset"], last_progress_at=at,
                       last_reported_position_bytes=event["offset"])
            self.rates[key] = RateSamples(at, event["offset"])
        elif event_type == "transfer_progress" and "copy_start_at" in row:
            position = event["transferred_bytes"]
            row.update(last_progress_at=at, last_reported_position_bytes=position)
            self.rates[key].add(at, position)
            percentage = event["percentage"]
            if at - self.last_print.get(key, float("-inf")) >= 1 or percentage == 100:
                print(f"{self.direction} {name}: {percentage:.1f}%", flush=True)
                self.last_print[key] = at
            if position == row["total_bytes"]:
                row["copy_end_at"] = at
                copied = position - row["offset_bytes"]
                if copied and event["speed_bps"] > 0:
                    row["copy_engine_seconds"] = copied / event["speed_bps"]
        elif event_type == "transfer_diagnostics":
            row["diagnostics"] = {
                name: event[name] for name in ("prepare", "copy", "finish", "tcp") if name in event
            }
        elif event_type in TERMINAL:
            row.update(status=TERMINAL[event_type], terminal_at=at, engine_sha256=event.get("sha256"),
                       error=event.get("message"))
            self.ended = at
            print(f"{self.direction} {name}: {row['status']}", flush=True)
        return row

    def terminal(self, status):
        return [row for row in self.attempts.values() if row["status"] == status]

    def session_intervals(self):
        used = {(row["engine_pid"], row["engine_session_id"]) for row in self.attempts.values()}
        return [self.sessions[key] for key in used if key in self.sessions]

    def sessions_finished(self):
        return all(end is not None for _, end in self.session_intervals())

    def report(self):
        rows = []
        edges = []
        exact_payload = 0
        for key, attempt in self.attempts.items():
            row = attempt.copy()
            if key in self.rates:
                row["copy_rate_mib_per_second"] = self.rates[key].report()
            start = row.get("copy_start_at")
            end = row.get("copy_end_at")
            terminal = row.get("terminal_at")
            offset = row.get("offset_bytes")
            if start is not None:
                row["payload_bytes_observed"] = row["last_reported_position_bytes"] - offset
                row["payload_bytes_exact"] = end is not None
                if end is not None:
                    exact_payload += row["payload_bytes_observed"]
                    seconds = row.get("copy_engine_seconds")
                    row["copy_mib_per_second"] = row["payload_bytes_observed"] / MIB / seconds if seconds else None
                    if end > start and row["payload_bytes_observed"]:
                        edges.extend([(start, 1), (end, -1)])
                    if terminal is not None:
                        row["post_copy_seconds"] = terminal - end
            if self.started is not None:
                for key in list(row):
                    if key.endswith("_at"):
                        row[key.removesuffix("_at") + "_since_start_seconds"] = row.pop(key) - self.started
            rows.append(row)

        active_seconds, peak = interval_stats(edges)
        session_edges = [
            edge for start, end in self.session_intervals() if end is not None and end > start
            for edge in ((start, 1), (end, -1))
        ]
        _, peak_sessions = interval_stats(session_edges)
        operation = self.ended - self.started if self.started is not None and self.ended is not None else None
        return {
            "operation_seconds": operation,
            "completed_copy_active_seconds": active_seconds,
            "completed_copy_mib_per_second": exact_payload / MIB / active_seconds if active_seconds else None,
            "peak_overlapping_completed_copies": peak,
            "peak_overlapping_sessions": peak_sessions,
            "manifest_bytes": sum(file["size_bytes"] for file in self.files.values()),
            "attempts": rows,
        }


def interval_stats(edges):
    concurrent = peak = 0
    previous = None
    active_seconds = 0.0
    for stamp, change in sorted(edges):
        if concurrent:
            active_seconds += stamp - previous
        concurrent += change
        peak = max(peak, concurrent)
        previous = stamp
    return active_seconds, peak


def check_peer(backend, fingerprint):
    if not any(peer["fingerprint"] == fingerprint for peer in backend.api("peers")):
        raise BenchmarkError("Expected peer is not paired in this profile")


def check_terminal(measurements, expect, count):
    terminals = [row for row in measurements.attempts.values() if row["status"] != "active"]
    unexpected = [row for row in terminals if row["status"] not in expect]
    if unexpected:
        row = unexpected[0]
        raise BenchmarkError(f"{row['filename']}: unexpected {row['status']}: {row['error']}")
    return len(terminals) >= count and measurements.sessions_finished()


def receive(backend, args, measurements):
    check_peer(backend, args.peer)
    target = args.destination.resolve()
    target.mkdir(parents=True, exist_ok=True)
    if any(target.iterdir()):
        raise BenchmarkError("The destination directory must be empty")
    require_space(target, sum(item["size_bytes"] for item in measurements.files.values()))
    settings = backend.api("settings")["settings"]
    backend.api("settings", {
        "device_name": settings["device_name"],
        "max_outgoing_sessions": settings["max_outgoing_sessions"],
        "receive_directory": str(target),
        "incoming_transfers": True,
    }, "PUT")

    def receiver_ready():
        state = backend.api("state")
        receiver = state["receiver"]
        if receiver["error"]:
            raise BenchmarkError(receiver["error"])
        if receiver["status"] != "listening":
            return None
        job = next(item for item in state["jobs"] if item["kind"] == "server" and item["ready"])
        # The backend applies a new directory to the running receiver.
        return job["id"] if job["effective_settings"]["receive_directory"] == str(target) else None

    job = wait_for(receiver_ready, 15, "receiver startup")
    print("Receiver ready on TCP 7878.", flush=True)
    approvals = set()
    count = len(measurements.files) + (args.scenario == "resume")
    expected = {
        "transfer": {"completed"}, "cancel": {"interrupted", "cancelled"},
        "resume": {"interrupted", "completed"},
    }[args.scenario]
    deadline = time.monotonic() + args.timeout
    with Resources(backend.process.pid) as resources:
        try:
            while not check_terminal(measurements, expected, count):
                message = next_event(backend, deadline)
                if message is None:
                    continue
                event = message["data"]
                if event["event"] == "incoming_request":
                    key = f"{job}:{event['request_id']}"
                    request = wait_for(lambda: next(
                        (item for item in backend.api("requests") if item["id"] == key), None
                    ), 5, "authorized incoming request")
                    approve_request(backend, args, measurements, request, approvals)
                measurements.observe(message)
        finally:
            args.resources = resources

    if args.scenario == "cancel":
        if any((target / name).exists() for name in measurements.files):
            raise BenchmarkError("Cancelled transfer published a destination file")
        args.receiver_partial_retained = bool(list(target.glob(".onyx-*.part")))
        return {}
    if args.scenario == "resume":
        if len(measurements.terminal("interrupted")) != 1 or len(measurements.terminal("completed")) != 1:
            raise BenchmarkError("Expected an interrupted attempt followed by a completed resume")
        check_resume_offset(measurements)
    return {name: hash_file(target / name) for name in measurements.files}


def approve_request(backend, args, measurements, request, approvals):
    name = request["filename"]
    resumed = request["resuming"]
    offered = offered_files(request)
    eligible = (
        request["peer_id"] == args.peer
        and all(
            file in measurements.files and measurements.files[file]["size_bytes"] == size
            for file, size in offered.items()
        )
        and not any((file, resumed) in approvals for file in offered)
        and (not resumed or (args.scenario == "resume" and (name, False) in approvals))
    )
    accept = False
    if eligible:
        label = "resume" if resumed else "receive"
        accept = args.approve or input(f"Approve {label} {name!r} ({request['total_bytes']} B)? [y/N] ").strip().lower() == "y"
        if accept:
            approvals.update((file, resumed) for file in offered)
    backend.post(f"requests/{request['id']}/decision", {"accept": accept})
    if not accept:
        print(f"Rejected request for {name!r}", flush=True)
        if eligible:
            raise BenchmarkError("Operator declined a benchmark request")


def next_event(backend, deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise BenchmarkError("Benchmark timed out")
    return backend.event(min(remaining, 0.2))


def check_resume_offset(measurements):
    row, = measurements.terminal("completed")
    offset = row.get("offset_bytes", 0)
    if not 0 < offset < row["total_bytes"]:
        raise BenchmarkError(f"Resume did not transfer a tail after a nonzero offset: {offset}")


def check_integrity(measurements, verified, scenario):
    if scenario == "cancel":
        return None
    completed = measurements.terminal("completed")
    if {row["filename"] for row in completed} != measurements.files.keys():
        raise BenchmarkError("Completed files differ from the manifest")
    for row in completed:
        name = row["filename"]
        source = measurements.files[name]
        if row["engine_sha256"] != source["sha256"] or row["total_bytes"] != source["size_bytes"]:
            raise BenchmarkError(f"{name}: engine SHA-256 or size differs from the source manifest")
        if measurements.direction == "receive" and (
            verified[name]["sha256"] != source["sha256"] or verified[name]["size_bytes"] != source["size_bytes"]
        ):
            raise BenchmarkError(f"{name}: received file SHA-256 or size differs from the source manifest")
    return True


def send(backend, args, measurements):
    from backend.api import validate_address

    check_peer(backend, args.peer)
    args.address = validate_address(args.address)
    paths = source_files(args.sources)
    if paths.keys() != measurements.files.keys():
        raise BenchmarkError("Source filenames differ from the manifest")
    for name, path in paths.items():
        if path.stat().st_size != measurements.files[name]["size_bytes"]:
            raise BenchmarkError(f"{name}: source size differs from the manifest")
    if not 1 <= args.sessions <= min(4, len(paths)):
        raise BenchmarkError("Choose 1–4 sessions and at least one file for each")
    if args.scenario != "transfer" and (len(paths) != 1 or next(iter(measurements.files.values()))["size_bytes"] == 0):
        raise BenchmarkError("Cancel and resume require a single nonempty file")
    settings = backend.api("settings")["settings"]
    if args.sessions > settings["max_outgoing_sessions"]:
        raise BenchmarkError("The profile's outgoing session limit is below --sessions")
    # Measure the sender alone and leave the port to a receiver on the same host.
    backend.api("settings", settings | {"incoming_transfers": False}, "PUT")
    wait_for(
        lambda: backend.api("state")["receiver"]["status"] == "disabled", 15, "receiver shutdown"
    )

    relay = nullcontext()
    if args.relay_cut:
        size = next(iter(measurements.files.values()))["size_bytes"]
        relay = CutRelay(args.address, max(1, int(size * args.at / 100)))
    with relay as proxy, Resources(backend.process.pid) as resources:
        args.resources = resources
        measurements.started = time.monotonic()
        deadline = measurements.started + args.timeout
        job_ids = set()
        files = list(paths.values())
        for index in range(args.sessions):
            response = backend.post("transfers/send", {
                "address": proxy.address if proxy else args.address,
                "peer_id": args.peer,
                "files": [str(path) for path in files[index::args.sessions]],
            })
            job_ids.add(response["job_id"])
        jobs = job_processes(backend, job_ids)
        if args.scenario == "transfer":
            send_phase(backend, args, measurements, deadline, {"completed"}, len(files), jobs)
        elif args.scenario == "cancel":
            send_phase(backend, args, measurements, deadline, {"cancelled"}, 1, jobs, action=True)
        else:
            send_phase(backend, args, measurements, deadline, {"interrupted"}, 1, jobs, action=not proxy)
            partial, = measurements.terminal("interrupted")
            if proxy and (proxy.error or not proxy.cut.is_set()):
                raise BenchmarkError(f"TCP relay did not cut at its budget: {proxy.error}")
            key = partial["resume_key"]
            if not proxy:
                input("Restore the same link and wait until the receiver logged interrupted. Press Enter to resume. ")
            wait_for(lambda: any(
                item["id"] == key and item["source_available"]
                for item in backend.api("state")["resume_entries"]
            ), 15, "sender resume metadata")
            resumed_job = backend.post(f"partials/{key}/resume")["job_id"]
            jobs.update(job_processes(backend, {resumed_job}))
            send_phase(backend, args, measurements, deadline, {"interrupted", "completed"}, 2, jobs)
            check_resume_offset(measurements)


def job_processes(backend, job_ids):
    return {job["pid"]: job["id"] for job in backend.api("state")["jobs"] if job["id"] in job_ids}


def send_phase(backend, args, measurements, deadline, expected, count, jobs, action=False):
    while not check_terminal(measurements, expected, count):
        message = next_event(backend, deadline)
        if message is None:
            continue
        event = message["data"]
        pid = message["pid"]
        if pid not in jobs:
            continue
        if event["event"] == "error" and not any(
            row["engine_pid"] == pid and row["status"] == "interrupted" and "interrupted" in expected
            for row in measurements.attempts.values()
        ):
            raise BenchmarkError(event["message"])
        row = measurements.observe(message)
        if not action or row is None:
            continue
        if event["event"] not in ("transfer_started", "transfer_progress"):
            continue
        if row["last_reported_position_bytes"] * 100 < args.at * row["total_bytes"]:
            continue
        if "copy_end_at" in row:
            print("Target was reached only after payload copying finished.", flush=True)
            action = False
            continue
        action = False
        row["trigger_position_bytes"] = row["last_reported_position_bytes"]
        if args.scenario == "cancel":
            backend.post(f"sessions/{jobs[pid]}:{row['engine_session_id']}/cancel")
        else:
            print("Target reached. Disconnect the test link now.", flush=True)
