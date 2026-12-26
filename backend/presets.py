"""Saved choices of the user: rules for what a folder leaves out, and whole transfers.

A preset only fills in the form of an ordinary transfer. Everything that applies to a
transfer applies to it as well, above all the approval of the receiver.
"""

import asyncio
import logging
import sqlite3
from copy import deepcopy
from uuid import uuid4

logger = logging.getLogger(__name__)
MAX_PRESETS = 64


class Presets:
    def __init__(self, manager):
        self.manager = manager
        self.presets = {}
        self.lock = asyncio.Lock()

    async def load(self):
        try:
            saved = await asyncio.to_thread(self.manager.database.load_presets)
        except (sqlite3.Error, OSError):
            logger.exception("Failed to read presets")
            return
        self.presets = {preset["id"]: preset for preset in saved}

    async def save(self, kind, name, content, preset_id=None):
        async with self.lock:
            if preset_id is None:
                if sum(preset["kind"] == kind for preset in self.presets.values()) >= MAX_PRESETS:
                    raise RuntimeError(f"There can be up to {MAX_PRESETS} presets.")
                preset_id = uuid4().hex
            elif self.presets.get(preset_id, {}).get("kind") != kind:
                raise LookupError("The preset no longer exists")
            if any(
                preset["kind"] == kind and preset["id"] != preset_id
                and preset["name"].casefold() == name.casefold()
                for preset in self.presets.values()
            ):
                raise RuntimeError("A preset with this name already exists.")
            preset = {"id": preset_id, "kind": kind, "name": name, "content": content}
            await asyncio.to_thread(self.manager.database.save_preset, preset)
            self.presets[preset_id] = preset
        self.manager.notify()
        return preset

    async def delete(self, preset_id):
        async with self.lock:
            if preset_id not in self.presets:
                raise LookupError("The preset no longer exists")
            await asyncio.to_thread(self.manager.database.delete_preset, preset_id)
            del self.presets[preset_id]
        self.manager.notify()

    def snapshot(self):
        return sorted(
            deepcopy(list(self.presets.values())),
            key=lambda preset: (preset["name"].casefold(), preset["id"]),
        )
