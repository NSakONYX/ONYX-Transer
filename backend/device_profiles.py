import asyncio
import logging
import sqlite3
from datetime import UTC, datetime, timedelta
from uuid import uuid4

logger = logging.getLogger(__name__)
PRIORITIES = ("high", "normal", "low")
MAX_GROUPS = 64
GIB = 1024 ** 3
DEFAULT_ACCEPT_LIMIT = GIB
# A device announces itself every few seconds. The saved time needs less precision.
SEEN_INTERVAL = timedelta(minutes=5)
NEW_PROFILE = {
    "alias": None,
    "favorite": False,
    "receive_directory": None,
    "organize": "none",
    "auto_accept": False,
    "auto_accept_limit": None,
    "priority": "normal",
    "address": None,
    "last_seen": None,
    "paired_at": None,
    # Whether the device supports Smart Folder Update, if that is known.
    "folder_updates": None,
    # Whether the device can start speed tests: "ask", "always" or "never".
    "link_tests": "ask",
}


class DeviceProfiles:
    """What the user has chosen for paired devices, and groups of them.

    Everything belongs to the cryptographic identity of a device, never to its name or
    address. It stays on this computer and does not affect trust. Removing trust deletes
    it, so a device that is paired again starts without any earlier permission.
    """

    def __init__(self, manager):
        self.manager = manager
        self.profiles = {}
        self.groups = {}
        # The names from pairing by fingerprint. They stay unverified labels.
        self.names = {}
        self.saving = set()
        # Database writes must not overtake each other.
        self.lock = asyncio.Lock()

    async def load(self):
        database = self.manager.database
        try:
            peers = await asyncio.to_thread(self.manager.security.list_peers)
        except (OSError, ValueError):
            logger.exception("Failed to read the paired devices")
            return
        self.names = {peer["fingerprint"]: peer["name"] for peer in peers}
        profiles = await asyncio.to_thread(database.load_profiles)
        self.groups = await asyncio.to_thread(database.load_groups)
        members = {member for group in self.groups.values() for member in group["members"]}
        # An older version can have removed trust without knowing about profiles.
        for fingerprint in (profiles.keys() | members) - self.names.keys():
            await self.forget(fingerprint)
            profiles.pop(fingerprint, None)
        self.profiles = profiles

    async def close(self):
        await asyncio.gather(*self.saving, return_exceptions=True)

    def get(self, fingerprint):
        return self.profiles.get(fingerprint, NEW_PROFILE)

    def label(self, fingerprint):
        return self.get(fingerprint)["alias"] or self.names.get(fingerprint)

    def with_alias(self, term):
        """Return the devices whose alias contains a search term."""
        term = term.strip().casefold()
        return [
            fingerprint for fingerprint, profile in self.profiles.items()
            if term and profile["alias"] and term in profile["alias"].casefold()
        ]

    async def paired(self, fingerprint, name):
        """Start a new profile. Nothing carries over from an earlier pairing."""
        self.names[fingerprint] = name
        self.profiles[fingerprint] = NEW_PROFILE | {"paired_at": datetime.now(UTC).isoformat()}
        await self._save(fingerprint)

    async def forget(self, fingerprint):
        self.names.pop(fingerprint, None)
        self.profiles.pop(fingerprint, None)
        for group in self.groups.values():
            if fingerprint in group["members"]:
                group["members"] = [item for item in group["members"] if item != fingerprint]
        try:
            async with self.lock:
                await asyncio.to_thread(self.manager.database.delete_profile, fingerprint)
        except (sqlite3.Error, OSError):
            # The next start deletes what belongs to devices without trust.
            logger.exception("Failed to delete a device profile")

    async def update(self, fingerprint, changes):
        async with self.lock:
            profile = self.get(fingerprint) | changes
            if profile["auto_accept"] and profile["auto_accept_limit"] is None:
                profile["auto_accept_limit"] = changes["auto_accept_limit"] = DEFAULT_ACCEPT_LIMIT
            await asyncio.to_thread(self.manager.database.save_profile, fingerprint, profile)
            # The address can have changed in the meantime.
            self.profiles[fingerprint] = self.get(fingerprint) | changes
        self.manager.notify()
        return self.profiles[fingerprint]

    async def save_group(self, name, members, group_id=None):
        if group_id is None:
            if len(self.groups) >= MAX_GROUPS:
                raise RuntimeError(f"There can be up to {MAX_GROUPS} groups.")
            group_id = uuid4().hex
        elif group_id not in self.groups:
            raise LookupError("The group no longer exists")
        if any(
            group["name"].casefold() == name.casefold() and group["id"] != group_id
            for group in self.groups.values()
        ):
            raise RuntimeError("A group with this name already exists.")
        members = list(dict.fromkeys(members))
        if unknown := [member for member in members if member not in self.names]:
            raise ValueError(f"Device is not paired: {unknown[0][:12]}")
        group = {"id": group_id, "name": name, "members": members}
        await asyncio.to_thread(self.manager.database.save_group, group)
        self.groups[group_id] = group
        self.manager.notify()
        return group

    async def delete_group(self, group_id):
        if group_id not in self.groups:
            raise LookupError("The group no longer exists")
        await asyncio.to_thread(self.manager.database.delete_group, group_id)
        del self.groups[group_id]
        self.manager.notify()

    def seen(self, fingerprint, address=None, folder_updates=None):
        """Remember where a paired device was last reachable."""
        if fingerprint not in self.names:
            return
        now = datetime.now(UTC)
        profile = self.get(fingerprint)
        changes = {}
        if address is not None and address != profile["address"]:
            changes["address"] = address
        if folder_updates is not None and folder_updates != profile["folder_updates"]:
            changes["folder_updates"] = folder_updates
        if (
            not changes and profile["last_seen"]
            and now - datetime.fromisoformat(profile["last_seen"]) < SEEN_INTERVAL
        ):
            return
        self.profiles[fingerprint] = profile | changes | {"last_seen": now.isoformat()}
        task = asyncio.get_running_loop().create_task(self._save(fingerprint))
        self.saving.add(task)
        task.add_done_callback(self.saving.discard)

    async def _save(self, fingerprint):
        try:
            async with self.lock:
                if profile := self.profiles.get(fingerprint):
                    await asyncio.to_thread(
                        self.manager.database.save_profile, fingerprint, profile
                    )
        except (sqlite3.Error, OSError):
            logger.exception("Failed to save a device profile")

    def snapshot(self):
        return {
            "device_profiles": [
                {"fingerprint": fingerprint, **profile}
                for fingerprint, profile in self.profiles.items()
            ],
            "device_groups": sorted(
                ({**group, "members": list(group["members"])} for group in self.groups.values()),
                key=lambda group: (group["name"].casefold(), group["id"]),
            ),
        }
