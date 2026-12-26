"""Random actions on the queue, transfers to several devices, and trust.

The manager, the queue and the database are real. Only the engine processes are simulated.
A failure names its seed. `ONYX_TEST_SEEDS` and `ONYX_TEST_STEPS` run other or longer series:

    ONYX_TEST_SEEDS=17 ONYX_TEST_STEPS=400 python -m unittest backend.tests.test_random_states
"""

import asyncio
import collections
import logging
import os
import random
import sqlite3
import unittest
from datetime import timedelta
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock, patch
from uuid import uuid4

from backend import transfer_queue
from backend.database import Database
from backend.engine_manager import EngineManager
from backend.operations import UNFINISHED

PEERS = {letter * 64: f"Device {letter}" for letter in "abcd"}
SEEDS = [int(seed) for seed in os.environ.get("ONYX_TEST_SEEDS", "1,2,3,4").split(",")]
STEPS = int(os.environ.get("ONYX_TEST_STEPS", "60"))
SIZE = 1000
# What the API answers to an action that is not possible at the moment.
REFUSED = (LookupError, RuntimeError, ValueError)


class Engine:
    """One engine process that sends to a device."""

    def __init__(self, world, arguments):
        self.world = world
        self.pid = len(world.engines) + 1
        self.returncode = None
        self.stdout = None
        self.stdin = Mock(close=lambda: self.end(1), is_closing=lambda: self.returncode is not None)
        self.events = asyncio.Queue()
        self.reading = False
        self.exited = asyncio.Event()
        self.command = arguments[0]
        self.address = arguments[1]
        self.peer = world.peer_at(self.address)
        self.key = arguments[2] if self.command == "resume" else None
        self.paths = [world.saved[self.key]["location"]] if self.key else arguments[2:]
        self.next_file = 0
        self.stage = "connecting"
        self.cancelled = self.paused = False

    def emit(self, name, **details):
        self.events.put_nowait({"event": name, **details})

    def kill(self):
        self.end(1)

    def end(self, code):
        if self.returncode is None:
            self.returncode = code
            self.events.put_nowait(None)
            self.exited.set()

    async def wait(self):
        await self.exited.wait()
        return self.returncode

    def info(self):
        path = Path(self.paths[self.next_file])
        info = {
            "id": self.next_file + 2, "session_id": 1, "filename": path.name, "direction": "send",
            "peer": self.address, "total_bytes": SIZE, "resume_key": self.key,
        }
        return info | ({"file_count": 1} if self.command.startswith("client-folder") else {})

    def finish(self, cancelled=False, paused=False, error=None):
        self.emit("session_finished", session_id=1, cancelled=cancelled, paused=paused)
        if error:
            self.emit("error", context="engine", message=error)
        self.end(1 if error else 0)

    def fail(self, kind):
        """Lose the connection, or be refused by the receiver."""
        if self.returncode is not None:
            return None
        if self.stage == "connecting":
            if kind == "busy":
                self.emit("session_started", session_id=1, direction="send", file_count=1,
                          peer=self.address)
            self.emit("error", context="busy" if kind == "busy" else "connect", message=kind)
            self.emit("error", context="engine", message=kind)
            return self.end(1)
        if kind == "refused":
            self.world.forget(self.key)
            self.emit("transfer_failed", transfer=self.info(), message="Transfer rejected")
        else:
            self.emit("transfer_interrupted", transfer=self.info(), message=kind)
        self.finish(error=kind)

    def step(self):
        """Do the next thing that a real transfer does."""
        if self.returncode is not None:
            return None
        if self.cancelled:
            if self.stage != "connecting":
                self.emit("transfer_cancelled", transfer=self.info())
                self.world.forget(self.key)
            return self.finish(cancelled=True)
        if self.paused:
            if self.stage == "sending":
                self.emit("transfer_paused", transfer=self.info())
            return self.finish(paused=True)
        if self.stage == "connecting":
            self.stage = "offering"
            self.emit("session_started", session_id=1, direction="send",
                      file_count=len(self.paths), peer=self.address)
            self.world.delivered.add(self)
        elif self.stage == "offering":
            self.key = self.key or f"s-{uuid4().hex}"
            self.world.save(self.key, self)
            self.stage = "sending"
            self.emit("transfer_started", transfer=self.info(), offset=0)
        else:
            self.emit("transfer_completed", transfer=self.info(), sha256="0" * 64)
            self.world.received[self.peer, self.paths[self.next_file]] += 1
            self.world.forget(self.key)
            self.next_file += 1
            self.key = None
            self.stage = "offering"
            if self.next_file == len(self.paths):
                self.finish()


class World:
    """What exists outside the backend: devices, trust, and the data of partial transfers."""

    def __init__(self, directory):
        self.directory = directory
        self.engines = []
        self.saved = {}
        self.delivered = set()
        self.received = collections.Counter()
        self.trusted = dict(PEERS)
        self.present = set(PEERS)

    @staticmethod
    def address(peer):
        return f"192.168.1.{list(PEERS).index(peer) + 10}:7878"

    @staticmethod
    def peer_at(address):
        return next(peer for peer in PEERS if World.address(peer) == address)

    def running(self):
        return [engine for engine in self.engines if engine.returncode is None]

    def save(self, key, engine):
        self.saved[key] = {
            "key": key, "filename": Path(engine.paths[engine.next_file]).name,
            "peer_id": engine.peer, "address": engine.address, "total_bytes": SIZE, "offset": 1,
            "location": engine.paths[engine.next_file], "engine": engine,
            "folder": {"files": 1, "files_done": 0}
            if engine.command.startswith("client-folder") else None,
        }
        (self.directory / f"{key}.json").touch()

    def forget(self, key):
        if self.saved.pop(key, None):
            (self.directory / f"{key}.json").unlink()

    # The interface of the engine bridge.

    async def start(self, arguments, _environment=None):
        self.engines.append(Engine(self, arguments))
        return self.engines[-1]

    @staticmethod
    async def read_events(engine):
        while True:
            engine.reading = True
            event = await engine.events.get()
            engine.reading = False
            if event is None:
                return
            yield event

    async def storage(self, arguments, _directory, timeout=None):
        if arguments[0] == "resume-discard":
            for key in arguments[1:]:
                self.forget(key)
        if arguments[0] != "resume-list":
            return []
        # The list leaves out what another process uses.
        return [
            {"event": "resume_entry", "source_available": True,
             "metadata": {name: value for name, value in item.items() if name != "engine"}}
            for item in self.saved.values() if item["engine"].returncode is not None
        ]

    async def cancel_session(self, engine, _session):
        engine.cancelled = True

    async def pause_session(self, engine, _session):
        engine.paused = True

    async def configure(self, *_):
        pass


class RandomStateTests(unittest.IsolatedAsyncioTestCase):
    async def test_random_actions_keep_every_state_consistent(self):
        for seed in SEEDS:
            with self.subTest(seed=seed), TemporaryDirectory() as directory:
                self.random = random.Random(seed)
                self.root = Path(directory)
                (self.root / "resume").mkdir()
                self.world = World(self.root / "resume")
                self.database = Database(self.root / "state.db")
                self.history = []
                self.withdrawn = set()
                self.launched = []
                self.names = 0
                # A device that was busy is asked again without a delay.
                with patch.object(transfer_queue, "BUSY_DELAY", timedelta(0)):
                    await self.open()
                    try:
                        await self.play()
                    except AssertionError as error:
                        steps = "\n".join(self.history[-40:])
                        raise AssertionError(f"Seed {seed}: {error}\n{steps}") from error
                    finally:
                        await self.manager.close()

    async def open(self):
        security = Mock()
        security.list_peers.side_effect = lambda: [
            {"fingerprint": peer, "name": name} for peer, name in self.world.trusted.items()
        ]

        def get_peer(peer):
            if peer not in self.world.trusted:
                raise ValueError("Device is not paired")
            return {"fingerprint": peer, "name": self.world.trusted[peer]}

        security.get_peer.side_effect = get_peer
        self.database.initialize()
        self.manager = manager = EngineManager(self.database, self.database.get_settings(), security)
        manager.bridge = self.world
        manager._stop_server = self.nothing
        manager._job_environment = lambda _kind, peer: get_peer(peer) and {}
        start_job = manager._start_job

        async def start(kind, arguments, peer_id=None, task=None):
            self.assertGreater(manager.available_sessions(), 0, "Too many sessions")
            self.assertIn(peer_id, self.world.trusted, "A session without trust")
            self.assertNotIn(task["id"], self.withdrawn, "A cancelled transfer started")
            engines = [
                engine for number, engine in self.launched if number == task["id"]
            ]
            self.assertFalse(self.world.delivered & set(engines), "A transfer started twice")
            job_id = await start_job(kind, arguments, peer_id, task)
            self.launched.append((job_id, self.world.engines[-1]))
            return job_id

        manager._start_job = start
        await manager.refresh_resume_entries()
        await manager.restore_paused()
        await manager.profiles.load()
        await manager.operations.load()
        self.announce()
        await manager.queue.start()
        await manager.operations.review()

    async def nothing(self, *_):
        pass

    def announce(self):
        for peer in self.world.present:
            self.manager.discovery.observe({
                "name": PEERS[peer], "address": World.address(peer), "peer_id": peer,
                "receiver_available": True, "pairing_available": False,
            })
        self.manager.devices_changed()

    async def play(self):
        for number in range(STEPS):
            if self.random.random() < 0.03:
                await self.restart()
            else:
                # Some actions reach the backend at the same time.
                actions = [self.action() for _ in range(self.random.choice((1, 1, 1, 2, 3)))]
                await asyncio.gather(*(self.act(number, *action) for action in actions))
            await self.settle()
            self.check()
        await self.drain()

    async def act(self, number, name, operation):
        try:
            result = await operation()
        except REFUSED as error:
            result = f"{type(error).__name__}: {error}"
        self.history.append(f"{number}: {name} -> {result}")

    def pick(self, items):
        items = list(items)
        return self.random.choice(items) if items else "missing"

    def action(self):
        """Choose what happens next, with its arguments from the visible state."""
        manager = self.manager
        shown = manager.snapshot()
        choices = [self.send] * 4 + [self.advance_engine] * 9 + [self.fail_engine] * 2 + [
            self.come_or_go, self.change_settings, self.change_trust, self.change_group,
        ]

        def on(name, method, identifier, *arguments):
            async def operation():
                await method(identifier, *arguments)
            choices.append(lambda: (f"{name} {str(identifier)[:6]} {arguments}", operation))

        queue = shown["queue"]
        waiting = [item["id"] for item in queue if item["state"] == "queued"]
        sessions = [session["id"] for session in shown["sessions"]]
        keys = [entry["id"] for entry in shown["resume_entries"]]
        operation = self.pick(shown["operations"])
        if queue:
            task = self.pick(item["id"] for item in queue)
            choices.append(lambda: self.remove(task))
            on("resume queued", manager.resume_queued, task)
        if waiting:
            task = self.pick(waiting)
            on("priority", manager.prioritize_queued, task, self.pick(("high", "normal", "low")))
            on("move", manager.move_queued, task, self.pick(("up", "down", "first")))
            if self.random.random() < 0.1:
                choices.append(self.clear)
        if sessions:
            on("pause", manager.pause_session, self.pick(sessions))
            on("pause", manager.pause_session, self.pick(sessions))
            on("cancel", manager.cancel_session, self.pick(sessions))
        if keys:
            on("resume", manager.resume_transfer, self.pick(keys))
            on("resume", manager.resume_transfer, self.pick(keys))
            on("discard", manager.discard_transfer, self.pick(keys))
        if operation != "missing":
            choices.append(lambda: self.cancel_operation(operation["id"]))
            on("retry", manager.retry_operation, operation["id"], self.pick(operation["recipients"]))
            on("retry", manager.retry_operation, operation["id"], self.pick(operation["recipients"]))
            on("forget operation", manager.remove_operation, operation["id"])
        return self.random.choice(choices)()

    def new_paths(self, count, folder):
        paths = []
        for _ in range(count):
            self.names += 1
            path = self.root / f"{'folder' if folder else 'file'} {self.names}"
            path.mkdir() if folder else path.touch()
            paths.append(str(path))
        return paths

    def send(self):
        trusted = sorted(self.world.trusted)
        recipients = self.random.sample(
            trusted, min(self.random.choice((1, 1, 2, 3)), len(trusted))
        )
        files = self.new_paths(self.random.choice((0, 1, 1, 3)), False)
        folders = self.new_paths(self.random.choice((0, 0, 1)) if files else 1, True)
        priority = self.random.choice((None, "high", "low"))
        return f"send to {[peer[0] for peer in recipients]}", lambda: self.manager.send(
            recipients, files, folders, priority=priority, update=self.random.random() < 0.5
        )

    def advance_engine(self):
        engine = self.pick(self.world.running())

        async def operation():
            if engine != "missing":
                engine.step()

        return "engine step", operation

    def fail_engine(self):
        engine = self.pick(self.world.running())
        kind = self.random.choice(("lost", "lost", "busy", "refused", "crash"))

        async def operation():
            if engine != "missing":
                engine.kill() if kind == "crash" else engine.fail(kind)

        return f"engine {kind}", operation

    def come_or_go(self):
        peer = self.random.choice(sorted(PEERS))

        async def operation():
            self.world.present ^= {peer}
            self.manager.discovery.addresses.clear()
            self.announce()

        return f"device {peer[0]} comes or goes", operation

    def change_settings(self):
        changes = self.random.choice((
            {"max_outgoing_sessions": self.random.randint(1, 4)},
            {"send_limit": self.random.choice((None, 5))},
        ))

        async def operation():
            await self.manager.update_settings(changes)

        return f"settings {changes}", operation

    def change_trust(self):
        peer = self.random.choice(sorted(PEERS))
        trusted = self.world.trusted

        async def operation():
            if peer in trusted:
                await self.manager.change_peer(trusted.pop, peer, fingerprint=peer, revoke=True)
            else:
                await self.manager.change_peer(
                    lambda: trusted.update({peer: PEERS[peer]})
                    or {"fingerprint": peer, "name": PEERS[peer]},
                    fingerprint=peer,
                )

        return f"trust of {peer[0]}", operation

    def change_group(self):
        groups = list(self.manager.profiles.groups)
        members = self.random.sample(sorted(self.world.trusted), min(2, len(self.world.trusted)))

        async def operation():
            if len(groups) > 1:
                await self.manager.delete_group(groups[0])
            else:
                await self.manager.save_group(uuid4().hex, members)

        return "change groups", operation

    def remove(self, task_id):
        async def operation():
            await self.manager.remove_queued(task_id)
            self.withdrawn.add(task_id)

        return f"remove {task_id[:6]}", operation

    def clear(self):
        async def operation():
            waiting = {
                item["id"] for item in self.manager.queue.snapshot() if item["state"] == "queued"
            }
            await self.manager.clear_queue()
            # A transfer that started before this action got its turn keeps running.
            self.withdrawn |= waiting - set(self.manager.processes) - {
                task["id"] for task in self.manager.queue.tasks
            }

        return "clear the queue", operation

    def cancel_operation(self, operation_id):
        async def operation():
            parts = self.manager.operations.find(operation_id)["parts"]
            unfinished = {
                task_id for task_id, part in parts.items() if part["status"] in UNFINISHED
            }
            await self.manager.cancel_operation(operation_id)
            self.withdrawn |= unfinished

        return f"cancel operation {operation_id[:6]}", operation

    async def restart(self):
        """Close the backend, or lose it together with its engines."""
        if self.random.random() < 0.5:
            await self.manager.close()
        else:
            # Nothing more is written, as after a crash.
            names = [name for name in dir(Database) if not name.startswith("_")]
            self.manager.database = Mock(**{
                f"{name}.side_effect": sqlite3.OperationalError("crash") for name in names
            })
            logging.disable()
            await self.manager.close()
            logging.disable(logging.NOTSET)
        self.history.append("restart")
        await self.open()

    async def settle(self):
        """Wait until the backend has processed everything."""
        quiet = 0
        async with asyncio.timeout(20):
            while quiet < 3:
                await asyncio.sleep(0.001)
                manager = self.manager
                running = {
                    job_id for job_id, process in manager.processes.items()
                    if process.returncode is None and process.reading and process.events.empty()
                }
                still = (
                    not manager.queue.changed.is_set() and not manager.lock.locked()
                    and set(manager.tasks) == running and not manager.profiles.saving
                )
                quiet = quiet + 1 if still else 0

    def check(self):
        """Compare what the application knows with what really happens."""
        manager = self.manager
        shown = manager.snapshot()
        tasks = {task["id"]: task for task in manager.queue.returned + manager.queue.tasks}
        self.assertEqual(len(tasks), len(manager.queue.returned + manager.queue.tasks))
        self.assertFalse(set(tasks) & set(manager.processes), "Both waiting and active")
        self.assertEqual(
            {id(process) for process in manager.processes.values()},
            {id(engine) for engine in self.world.running()}, "An engine without an owner",
        )
        self.assertEqual(set(manager.queue.running), set(manager.processes))
        self.assertLessEqual({session["job_id"] for session in shown["sessions"]},
                             set(manager.processes))
        self.assertFalse(self.withdrawn & set(tasks), "A cancelled transfer waits again")
        self.assertLessEqual({task["peer_id"] for task in tasks.values()}, set(self.world.trusted))
        repeated = [item for item, count in self.world.received.items() if count > 1]
        self.assertFalse(repeated, "Received twice")

        # What the next start would read.
        self.assertEqual([task["id"] for task in self.database.load_queue()], list(tasks))
        self.assertEqual(
            {item["id"]: item for item in self.database.load_operations()},
            manager.operations.operations,
        )
        for transfer in shown["transfers"]:
            row = self.database.get_transfer(transfer["id"])
            if row is not None and transfer["status"] != "active":
                self.assertEqual(row["status"], transfer["status"])
        paused = {
            transfer["resume_key"] for transfer in shown["transfers"]
            if transfer["status"] == "paused"
        }
        self.assertLessEqual(paused, set(self.world.saved), "Paused without saved data")

        for task in [*tasks.values(), *manager.queue.running.values()]:
            if task["operation_id"] in manager.operations.operations:
                self.assertIn(task["id"], manager.operations.find(task["operation_id"])["parts"])
        for operation in manager.operations.operations.values():
            unsent = [
                (part["peer_id"], path) for part in operation["parts"].values()
                for path in manager.operations.unsent(part, [])
            ]
            self.assertEqual(len(unsent), len(set(unsent)), operation)
            for task_id, part in operation["parts"].items():
                task = tasks.get(task_id)
                match part["status"]:
                    case "active":
                        self.assertIn(task_id, manager.processes)
                    case "queued":
                        self.assertEqual(task and task["state"], "queued", part)
                    case "paused" if task is None:
                        self.assertTrue(set(part["resume_keys"]) & set(self.world.saved), part)
                    case "paused":
                        self.assertEqual(task["state"], "paused")
                    case _:
                        self.assertNotIn(task_id, tasks)
                        self.assertNotIn(task_id, manager.processes)

    async def drain(self):
        """Everything that waits must end once all devices are there."""
        self.history.append("drain")
        self.world.present = set(PEERS)
        for _ in range(3000):
            self.announce()
            await self.settle()
            self.check()
            running = self.world.running()
            if not running and not any(
                task["state"] == "queued" for task in self.manager.queue.tasks
            ):
                break
            for engine in running:
                engine.step()
            await asyncio.sleep(0.002)
        else:
            self.fail("Some transfers never start")


if __name__ == "__main__":
    unittest.main()
