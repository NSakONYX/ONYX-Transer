import argparse
import json
import os
import platform
import re
import sys
import time
from pathlib import Path

from .datasets import MIB, SIZES, generate, load_manifest, prepare, write_json


def fingerprint(value):
    if not re.fullmatch(r"[a-fA-F0-9]{64}", value):
        raise argparse.ArgumentTypeError("Expected a 64-digit SHA-256 fingerprint")
    return value.lower()


def positive_int(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("Expected a positive integer")
    return number


def percentage(value):
    number = float(value)
    if not 0 <= number < 100:
        raise argparse.ArgumentTypeError("Expected a percentage from 0 to less than 100")
    return number


def parse_args():
    parser = argparse.ArgumentParser(description="ONYX Transfer LAN benchmarks")
    parser.add_argument("--profile", type=Path, help="Dedicated benchmark profile (required for ONYX commands)")
    parser.add_argument("--engine", type=Path, help="Path to engine binary (default: release build in engine/target)")
    commands = parser.add_subparsers(dest="command", required=True)

    generator = commands.add_parser("generate", help="Explicitly create a new directory of random test files")
    generator.add_argument("directory", type=Path)
    size = generator.add_mutually_exclusive_group(required=True)
    size.add_argument("--size", choices=SIZES)
    size.add_argument("--mib", type=positive_int, help="Custom size of each file in MiB")
    generator.add_argument("--count", type=positive_int, default=1)
    generator.add_argument("--allow-large", action="store_true", help="Allow generating 10 GiB or more in total")

    manifest = commands.add_parser("prepare", help="Hash existing files and create a shareable manifest")
    manifest.add_argument("manifest", type=Path)
    manifest.add_argument("sources", type=Path, nargs="+", help="File paths or flat directories")

    identity = commands.add_parser("identity", help="Export the local profile's public identity")
    identity.add_argument("output", type=Path)
    pair = commands.add_parser("pair", help="Import a public identity and verify its fingerprint")
    pair.add_argument("identity", type=Path)
    pair.add_argument("--expect", type=fingerprint, required=True, help="Independently verified fingerprint")

    for role in ("receive", "send"):
        command = commands.add_parser(role, help=f"Run and measure the {role} side of a benchmark")
        command.add_argument("manifest", type=Path)
        command.add_argument("--peer", type=fingerprint, required=True, help="Paired remote fingerprint")
        command.add_argument("--report", type=Path, required=True, help="New results JSON file")
        command.add_argument("--scenario", choices=("transfer", "cancel", "resume"), default="transfer")
        command.add_argument("--timeout", type=positive_int, default=14400, help="Maximum run time in seconds")
        command.add_argument("--diagnostics", action="store_true", help="Record where the engine spends its time")
        if role == "receive":
            command.add_argument("destination", type=Path, help="Empty directory for this run")
            command.add_argument("--approve", action="store_true", help="Approve this peer's matching manifest files")
        else:
            command.add_argument("sources", type=Path, nargs="+", help="File paths or flat directories")
            command.add_argument("--address", required=True, help="Receiver's LAN IPv4 address and TCP port")
            command.add_argument("--sessions", type=positive_int, default=1, help="Concurrent sessions, at most 4")
            command.add_argument("--at", type=percentage, default=50.0, help="Cancel or interrupt near this percentage")
            command.add_argument("--relay-cut", action="store_true", help="For resume, cut TCP with a local TLS pass-through relay")

    args = parser.parse_args()
    if args.command not in ("generate", "prepare") and args.profile is None:
        parser.error("--profile is required for ONYX commands")
    if args.command == "send" and args.relay_cut and (args.scenario != "resume" or args.at == 0):
        parser.error("--relay-cut requires --scenario resume and --at above 0")
    return args


def run_network(args):
    from .runtime import Backend, BenchmarkError, ENGINE
    from .scenarios import Measurements, check_integrity, receive, send

    engine = args.engine or Path(os.environ.get("ONYX_ENGINE_PATH", ENGINE))
    with Backend(args.profile, engine, getattr(args, "diagnostics", False)) as backend:
        if args.command == "identity":
            identity = backend.api("identity")
            write_json(args.output, {"format": "onyx-identity", "version": 1, **identity})
            print(identity["fingerprint"])
            return
        if args.command == "pair":
            if args.identity.stat().st_size > 128 * 1024:
                raise ValueError("Public identity exceeds 128 KiB")
            identity = json.loads(args.identity.read_text(encoding="utf-8"))
            if (identity["format"] != "onyx-identity" or identity["version"] != 1
                    or identity["fingerprint"].lower() != args.expect):
                raise ValueError("Public identity does not match the independently verified fingerprint")
            paired = backend.post("peers", {
                "name": identity["name"], "expected_fingerprint": args.expect,
                "certificate_pem": identity["certificate_pem"], "ca_pem": identity["ca_pem"],
            })
            print(f"Paired {paired['name']} ({paired['fingerprint']})")
            return

        files = load_manifest(args.manifest)
        if args.scenario != "transfer" and (len(files) != 1 or not next(iter(files.values()))["size_bytes"]):
            raise ValueError("Cancel and resume require a single nonempty file")
        measurements = Measurements(args.command, files, args.peer)
        report = {
            "version": 1, "role": args.command, "scenario": args.scenario,
            "os": platform.platform(), "peer_fingerprint": args.peer, "source_manifest": files,
            "integrity": None,
        }
        if args.command == "send":
            report.update(address=args.address, requested_sessions=args.sessions)
            if args.scenario != "transfer":
                report.update(target_percent=args.at, tcp_relay=args.relay_cut)
        with args.report.open("x", encoding="utf-8") as output:
            try:
                verified = {}
                if args.command == "send":
                    send(backend, args, measurements)
                else:
                    verified = receive(backend, args, measurements)
                report["destination_sha256"] = verified
                try:
                    report["integrity"] = check_integrity(measurements, verified, args.scenario)
                except BenchmarkError:
                    report["integrity"] = False
                    raise
                if args.command == "send" and args.sessions > 1:
                    if measurements.report()["peak_overlapping_sessions"] != args.sessions:
                        raise ValueError("Fewer sessions overlapped than requested")
                report["status"] = "passed"
            except BaseException as error:
                report.update(status="failed", error=str(error) or type(error).__name__)
                raise
            finally:
                report.update(measurements.report())
                if hasattr(args, "resources"):
                    report["resources"] = args.resources.report()
                if hasattr(args, "receiver_partial_retained"):
                    report["receiver_partial_retained"] = args.receiver_partial_retained
                json.dump(report, output, ensure_ascii=False, indent=2, allow_nan=False)
                output.write("\n")
        print(f"Results: {args.report}")


def main():
    args = parse_args()
    try:
        if args.command == "generate":
            size = SIZES[args.size] if args.size else args.mib * MIB
            if args.count > 256 or size > 1024**4:
                raise ValueError("Use at most 256 files, each at most 1 TiB")
            generate(args.directory, size, args.count, args.allow_large)
            print(f"Generated {args.count} file(s), {size} bytes each")
        elif args.command == "prepare":
            if args.manifest.exists():
                raise FileExistsError(args.manifest)
            start = time.monotonic()
            files = prepare(args.sources)
            write_json(args.manifest, {
                "version": 1, "files": files, "preparation_seconds": time.monotonic() - start,
            })
            print(f"Hashed {len(files)} file(s): {args.manifest}")
        else:
            run_network(args)
    except (OSError, RuntimeError, ValueError, KeyError, EOFError) as error:
        print(f"Benchmark error: {error}", file=sys.stderr)
        return 1
    except ModuleNotFoundError as error:
        print(f"Missing dependency {error.name}. Install backend and benchmark requirements.", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
