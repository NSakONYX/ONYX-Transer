"""History filters, export and statistics of the local database."""

import csv
import json
import os
import unittest
from datetime import UTC, date, datetime, timedelta
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

from backend.database import Database
from backend.engine_manager import EngineManager
from backend.history_export import check_target, write_history
from backend.tests.test_history_settings import row
from backend.transfer_statistics import day_start, get_statistics, periods

PEER = "a" * 64
MIB = 1024 * 1024
KEY = "s-" + "1" * 32


class StatisticsTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.database = Database(self.root / "history.db")
        self.database.initialize()

    def save(self, number, **changes):
        now = datetime.now(UTC).isoformat()
        entry = row(number, status="completed", started_at=now, finished_at=now)
        self.database.save_transfer(entry | changes)

    def test_a_resumed_transfer_counts_once_with_all_its_network_data(self):
        measured = {"resume_key": KEY, "direction": "send", "peer_id": PEER,
                    "total_bytes": 100 * MIB}
        self.save(1, status="interrupted", network_bytes=30 * MIB, active_seconds=3, **measured)
        self.save(2, status="paused", network_bytes=20 * MIB, active_seconds=2, **measured)
        # Paused transfers count when they have finished.
        self.assertEqual(get_statistics(self.database, "today")["totals"]["network_sent"], 30 * MIB)
        self.save(3, status="active", network_bytes=0, **measured)
        self.save(3, network_bytes=55 * MIB, active_seconds=5, peak_bps=12.0 * MIB, **measured)

        result = get_statistics(self.database, "week")
        totals = result["totals"]
        self.assertEqual((totals["completed"], totals["failed"]), (1, 0))
        self.assertEqual(totals["sent"], 100 * MIB)
        # A few bytes crossed the network twice.
        self.assertEqual(totals["network_sent"], 105 * MIB)
        self.assertAlmostEqual(totals["average_bps"], 105 * MIB / 10)
        self.assertEqual(totals["peak_bps"], 12 * MIB)
        entry, = self.database.get_history()["items"]
        self.assertEqual((entry["attempts"], entry["network_bytes"]), (3, 105 * MIB))
        device, = result["devices"]
        self.assertEqual((device["id"], device["transfers"]), (f"id:{PEER}", 1))
        self.assertEqual(len(result["series"]), 7)
        self.assertEqual(sum(item["sent"] for item in result["series"]), 100 * MIB)

    def test_sizes_network_data_and_local_data_are_separate(self):
        self.save(1, direction="send", total_bytes=1000, network_bytes=100, reused_bytes=900,
                  file_count=7, mode="update", active_seconds=1.0)
        self.save(2, direction="receive", total_bytes=50, network_bytes=50, active_seconds=1.0)
        self.save(3, direction="send", total_bytes=70, network_bytes=20, status="cancelled")
        # An entry from an older version has no measurement.
        self.save(4, direction="send", total_bytes=5)
        old = (datetime.now(UTC) - timedelta(days=400)).isoformat()
        self.save(5, direction="send", total_bytes=9, started_at=old, finished_at=old)
        totals = get_statistics(self.database, "month")["totals"]
        self.assertEqual(
            [totals[key] for key in ("sent", "received", "network_sent", "network_received",
                                     "reused_bytes", "files_sent", "folders_sent", "cancelled",
                                     "unmeasured")],
            [1005, 50, 120, 50, 900, 8, 1, 1, 1],
        )
        everything = get_statistics(self.database, "all")
        self.assertEqual((everything["bucket"], everything["totals"]["sent"]), ("month", 1014))
        self.assertGreaterEqual(len(everything["series"]), 13)

    def test_empty_history_and_periods(self):
        result = get_statistics(self.database, "all")
        self.assertEqual(result["totals"]["completed"], 0)
        self.assertIsNone(result["totals"]["average_bps"])
        self.assertEqual((result["bucket"], len(result["series"])), ("hour", 24))
        self.assertEqual(
            periods(date(2025, 11, 5), date(2026, 2, 1), "month"),
            ["2025-11", "2025-12", "2026-01", "2026-02"],
        )
        for first, last in ((None, None), (date(2026, 1, 2), date(2026, 1, 1))):
            with self.assertRaises(ValueError):
                get_statistics(self.database, "custom", first, last)

    def test_a_custom_period_ends_today_and_can_start_anywhere(self):
        self.save(1, direction="send", total_bytes=5)
        today = datetime.now().astimezone().date()
        result = get_statistics(
            self.database, "custom", today - timedelta(days=2), date(9999, 12, 31)
        )
        self.assertEqual((len(result["series"]), result["totals"]["sent"]), (3, 5))
        later = today + timedelta(days=30)
        result = get_statistics(self.database, "custom", later, later)
        self.assertEqual(result["totals"]["sent"], 0)
        with self.assertRaises(ValueError):
            get_statistics(self.database, "custom", date(1, 1, 1), today)

    def test_history_filters_and_sorting(self):
        self.save(1, peer_id=PEER, total_bytes=5, filename="b.txt")
        self.save(2, peer_id=PEER, total_bytes=9, filename="A.txt", mode="update", file_count=2)
        self.save(3, peer_id=None, peer_name="Old PC", total_bytes=1, filename="c", file_count=1)
        early = "2020-05-05T12:00:00+00:00"
        self.save(4, peer_id=PEER, filename="d", started_at=early, finished_at=early)

        def names(**filters):
            return [item["filename"] for item in self.database.get_history(**filters)["items"]]

        self.assertEqual(names(sort="name", order="asc"), ["A.txt", "b.txt", "c", "d"])
        self.assertEqual(names(sort="size", peer=f"id:{PEER}", since=day_start(date(2021, 1, 1))),
                         ["A.txt", "b.txt"])
        self.assertEqual(names(peer="name:Old PC"), ["c"])
        self.assertEqual(names(mode="update"), ["A.txt"])
        self.assertEqual(names(mode="folder"), ["c"])
        self.assertEqual(names(until=day_start(date(2020, 5, 6))), ["d"])
        # An alias is not stored with the transfers.
        self.assertEqual(len(names(search="studio", aliases=[PEER])), 3)
        self.assertEqual(len(self.database.history_devices()), 2)

    def test_export_is_complete_and_safe_for_spreadsheets(self):
        self.save(1, filename='=HYPERLINK("x"), \u017b\u00f3\u0142\u0107.txt', resume_key=KEY,
                  peer_id=PEER, error="first\nsecond")
        self.save(2, filename="+cmd")
        self.save(3, filename="\uff1dcmd")
        profiles = {PEER: {"alias": "@Studio"}}
        for file_format in ("csv", "json"):
            target = check_target(str(self.root / f"history.{file_format}"), file_format)
            self.assertEqual(
                write_history(self.database.read_history(), target, file_format, profiles), 3
            )
            text = target.read_text(encoding="utf-8")
            self.assertNotIn(KEY, text)
            self.assertNotIn(PEER, text)
        with (self.root / "history.csv").open(encoding="utf-8-sig", newline="") as file:
            rows = list(csv.DictReader(file))
        rows.sort(key=lambda item: item["filename"])
        self.assertEqual(rows[0]["filename"], "'+cmd")
        self.assertEqual(rows[2]["filename"], "'\uff1dcmd")
        self.assertEqual(rows[1]["filename"], '\'=HYPERLINK("x"), \u017b\u00f3\u0142\u0107.txt')
        self.assertEqual((rows[1]["device_alias"], rows[1]["error"]), ("'@Studio", "first\nsecond"))
        exported = json.loads((self.root / "history.json").read_text(encoding="utf-8"))
        self.assertEqual(len(exported["transfers"]), 3)
        self.assertEqual({path.name for path in self.root.glob("tmp*")}, set())
        for path in ("history.csv", str(self.root / "x.txt"), str(self.root / "none" / "x.csv")):
            with self.assertRaises(ValueError):
                check_target(path, "csv")


class HistoryEntryTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.database = Database(self.root / "history.db")
        self.database.initialize()
        self.manager = EngineManager(self.database, self.database.get_settings(), Mock())

    async def test_an_entry_shows_whether_its_source_has_changed(self):
        source = self.root / "sent.txt"
        source.write_text("one")
        modified = source.stat().st_mtime
        self.database.save_transfer(row(
            1, source=str(source), source_modified=modified, total_bytes=3, peer_id=PEER,
        ))
        found = await self.manager.history_source("job:00001")
        self.assertEqual((found["available"], found["changed"]), (True, False))
        source.write_text("two")
        os.utime(source, (modified + 5, modified + 5))
        self.assertTrue((await self.manager.history_source("job:00001"))["changed"])
        source.unlink()
        self.assertFalse((await self.manager.history_source("job:00001"))["available"])

    async def test_deleting_an_entry_keeps_the_received_file(self):
        received = self.root / "received.txt"
        received.write_text("content")
        self.database.save_transfer(row(
            2, status="completed", filename=received.name, location=str(self.root)
        ))
        self.database.save_transfer(row(3, status="paused"))
        await self.manager.delete_history_entry("job:00002")
        self.assertTrue(received.is_file())
        with self.assertRaises(RuntimeError):
            await self.manager.delete_history_entry("job:00003")
        with self.assertRaises(LookupError):
            await self.manager.delete_history_entry("job:00002")


if __name__ == "__main__":
    unittest.main()
