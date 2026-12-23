import json
import os
import subprocess
import sys
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent

ENGINE_NAME = "engine.exe" if os.name == "nt" else "engine"

ENGINE_PATH = PROJECT_ROOT / "engine" / "target" / "debug" / ENGINE_NAME


def run_engine(arguments):
    if not ENGINE_PATH.is_file():
        raise FileNotFoundError(f"Rust engine not found: {ENGINE_PATH}")

    command = [str(ENGINE_PATH), *arguments]

    with subprocess.Popen(
        command,
        cwd=PROJECT_ROOT / "engine",
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        bufsize=1,
    ) as process:
        for line in process.stdout:
            line = line.strip()

            if not line:
                continue

            try:
                event = json.loads(line)

                handle_event(event)

            except json.JSONDecodeError:
                print(f"Invalid engine output: {line}")

        return process.wait()


def handle_event(event):
    event_type = event.get("event")

    match event_type:
        case "device_found":
            print(f"Device found: {event['name']} ({event['address']})")

        case "discovery_completed":
            print(f"Discovery completed: {event['device_count']} device(s)")

        case "transfer_started":
            transfer = event["transfer"]

            print(f"Transfer #{transfer['id']} started: {transfer['filename']}")

        case "transfer_progress":
            transfer = event["transfer"]
            speed_mb = event["speed_bps"] / 1_000_000

            print(
                f"Transfer #{transfer['id']} | "
                f"{event['percentage']:.2f}% | "
                f"{speed_mb:.2f} MB/s"
            )

        case "transfer_completed":
            transfer = event["transfer"]

            print(f"Transfer #{transfer['id']} completed.")

        case "transfer_failed":
            transfer = event["transfer"]

            print(f"Transfer #{transfer['id']} failed: {event['message']}")

        case "error":
            print(f"Engine error: {event['message']}")

        case _:
            print(event)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Please provide engine command.")
        sys.exit(1)

    sys.exit(run_engine(sys.argv[1:]))
