import json
import sqlite3
from contextlib import closing
from datetime import UTC, datetime

from .config import (
    DATABASE_PATH,
    DEFAULT_DEVICE_NAME,
    DEFAULT_RECEIVE_DIRECTORY,
    MAX_BANDWIDTH,
    MAX_OUTGOING_SESSIONS,
)

TRANSFER_COLUMNS = (
    "id",
    "job_id",
    "engine_id",
    "filename",
    "direction",
    "peer",
    "peer_name",
    "total_bytes",
    "transferred_bytes",
    "percentage",
    "speed_bps",
    "eta_seconds",
    "status",
    "sha256",
    "error",
    "started_at",
    "finished_at",
    "resume_key",
    "file_count",
    "files_done",
    "location",
    "peer_id",
    "operation_id",
    "source",
    "source_modified",
    "offered_name",
    "mode",
    "update_summary",
    "network_bytes",
    "reused_bytes",
    "active_seconds",
    "peak_bps",
    "auto_accepted",
    "steps",
    "queued_seconds",
    "selection",
    "exclusions",
)

# Columns that hold a JSON object.
JSON_COLUMNS = ("update_summary", "steps", "selection", "exclusions")

# Columns that older profiles do not have.
ADDED_COLUMNS = {
    "peer_name": "TEXT",
    "resume_key": "TEXT",
    "file_count": "INTEGER",
    "files_done": "INTEGER",
    "location": "TEXT",
    "peer_id": "TEXT",
    # The transfer to several devices that this one belongs to.
    "operation_id": "TEXT",
    # The path of a sent file or folder on this device, and its modification time.
    "source": "TEXT",
    "source_modified": "REAL",
    # A received folder can be saved under another name than the offered one.
    "offered_name": "TEXT",
    # "update" for a Smart Folder Update.
    "mode": "TEXT",
    "update_summary": "TEXT",
    # File contents that crossed the network, and those copied from local files.
    "network_bytes": "INTEGER",
    "reused_bytes": "INTEGER",
    "active_seconds": "REAL",
    "peak_bps": "REAL",
    "auto_accepted": "INTEGER",
    # How long every step took, as reported by the engine.
    "steps": "TEXT",
    "queued_seconds": "REAL",
    # Counts of a set of which the receiver has accepted only a part.
    "selection": "TEXT",
    # The rules for what a sent folder left out.
    "exclusions": "TEXT",
}

# These are never written together with a transfer.
SEPARATE_COLUMNS = {
    # The last comparison of the received files with their digests.
    "integrity": "TEXT",
}

# What earlier attempts have added to the transfer that continues them. Their own
# rows are deleted. These columns never change when a transfer is saved again.
EARLIER_COLUMNS = {
    "earlier_bytes": "INTEGER NOT NULL DEFAULT 0",
    "earlier_seconds": "REAL NOT NULL DEFAULT 0",
    "earlier_attempts": "INTEGER NOT NULL DEFAULT 0",
}

# Boolean settings that are on by default, also in profiles from older versions.
SWITCHES = (
    "automatic_discovery",
    "incoming_pairing",
    "incoming_transfers",
    "notifications",
)

# Boolean settings that are off until the user turns them on.
OPTIONS = ("minimize_to_tray",)

# Optional limits in MiB/s. Without a value there is no limit.
LIMITS = ("send_limit", "receive_limit")

# Settings with a text as their default value.
CHOICES = {"organize": "none"}

SETTINGS_COLUMNS = (
    "device_name",
    "receive_directory",
    "max_outgoing_sessions",
    *SWITCHES,
    *OPTIONS,
    *LIMITS,
    *CHOICES,
)

PROFILE_COLUMNS = (
    "alias",
    "favorite",
    "receive_directory",
    "organize",
    "auto_accept",
    "auto_accept_limit",
    "priority",
    "address",
    "last_seen",
    "paired_at",
    "folder_updates",
    "link_tests",
)

SORT_COLUMNS = {
    "date": "started_at",
    "size": "total_bytes",
    "name": "casefold(filename)",
    "device": "casefold(COALESCE(peer_name, peer))",
    "duration": "julianday(finished_at) - julianday(started_at)",
}

MODES = {
    "update": "mode = 'update'",
    "folder": "file_count IS NOT NULL AND mode IS NULL",
    "file": "file_count IS NULL",
}

# Times are stored in UTC. The user expects the days of the local calendar.
BUCKETS = {"hour": "%Y-%m-%dT%H", "day": "%Y-%m-%d", "month": "%Y-%m"}

# File contents of all attempts, or nothing for transfers from older versions.
MEASURED = "(network_bytes + earlier_bytes)"


def known_transfer(row):
    """Return a history entry with the data of its earlier attempts included."""
    entry = dict(row)
    earlier = {column: entry.pop(column) for column in EARLIER_COLUMNS}
    entry["attempts"] = earlier["earlier_attempts"] + 1
    if entry["network_bytes"] is not None:
        entry["network_bytes"] += earlier["earlier_bytes"]
    if entry["active_seconds"] is not None:
        entry["active_seconds"] += earlier["earlier_seconds"]
    entry["average_bps"] = (
        entry["network_bytes"] / entry["active_seconds"]
        if entry["network_bytes"] and entry["active_seconds"] else None
    )
    for column in (*JSON_COLUMNS, *SEPARATE_COLUMNS):
        entry[column] = json.loads(entry[column]) if entry[column] else None
    entry["auto_accepted"] = bool(entry["auto_accepted"])
    return entry


class Database:
    def __init__(self, path=DATABASE_PATH):
        self.path = path

    def connect(self):
        connection = sqlite3.connect(self.path, timeout=10)

        connection.row_factory = sqlite3.Row

        return connection

    def hold(self):
        """Return a connection to keep open while the database is in use.

        SQLite removes its write-ahead log with the last connection. Every saved
        change would otherwise create, copy and delete the log again.
        """
        connection = self.connect()
        # The log is opened by the first query.
        connection.execute("SELECT 1 FROM settings").fetchone()
        return connection

    def initialize(self):
        self.path.parent.mkdir(parents=True, exist_ok=True)

        with closing(self.connect()) as connection, connection:
            connection.execute("PRAGMA journal_mode=WAL")

            connection.executescript("""
                CREATE TABLE IF NOT EXISTS transfers (
                    id TEXT PRIMARY KEY,
                    job_id TEXT NOT NULL,
                    engine_id INTEGER NOT NULL,
                    filename TEXT NOT NULL,
                    direction TEXT NOT NULL,
                    peer TEXT NOT NULL,
                    peer_name TEXT,
                    total_bytes INTEGER NOT NULL,
                    transferred_bytes INTEGER NOT NULL,
                    percentage REAL NOT NULL,
                    speed_bps REAL NOT NULL,
                    eta_seconds REAL,
                    status TEXT NOT NULL,
                    sha256 TEXT,
                    error TEXT,
                    started_at TEXT NOT NULL,
                    finished_at TEXT,
                    resume_key TEXT,
                    file_count INTEGER,
                    files_done INTEGER,
                    location TEXT
                );

                CREATE INDEX IF NOT EXISTS idx_transfers_started_at_id
                ON transfers(started_at DESC, id DESC);

                DROP INDEX IF EXISTS idx_transfers_started_at;

                CREATE TABLE IF NOT EXISTS settings (
                    id INTEGER PRIMARY KEY CHECK(id = 1),
                    device_name TEXT NOT NULL,
                    receive_directory TEXT NOT NULL,
                    max_outgoing_sessions INTEGER NOT NULL
                        CHECK(max_outgoing_sessions BETWEEN 1 AND 16),
                    automatic_discovery INTEGER NOT NULL DEFAULT 1
                        CHECK(automatic_discovery IN (0, 1)),
                    incoming_pairing INTEGER NOT NULL DEFAULT 1
                        CHECK(incoming_pairing IN (0, 1)),
                    incoming_transfers INTEGER NOT NULL DEFAULT 1
                        CHECK(incoming_transfers IN (0, 1)),
                    notifications INTEGER NOT NULL DEFAULT 1
                        CHECK(notifications IN (0, 1))
                );

                CREATE TABLE IF NOT EXISTS queue (
                    position INTEGER PRIMARY KEY,
                    task TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS operations (
                    id TEXT PRIMARY KEY,
                    created_at TEXT NOT NULL,
                    operation TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS device_profiles (
                    fingerprint TEXT PRIMARY KEY,
                    alias TEXT,
                    favorite INTEGER NOT NULL DEFAULT 0 CHECK(favorite IN (0, 1)),
                    receive_directory TEXT,
                    organize TEXT NOT NULL DEFAULT 'none',
                    auto_accept INTEGER NOT NULL DEFAULT 0 CHECK(auto_accept IN (0, 1)),
                    auto_accept_limit INTEGER CHECK(auto_accept_limit > 0),
                    priority TEXT NOT NULL DEFAULT 'normal',
                    address TEXT,
                    last_seen TEXT,
                    paired_at TEXT,
                    folder_updates INTEGER,
                    link_tests TEXT NOT NULL DEFAULT 'ask'
                );

                CREATE TABLE IF NOT EXISTS link_results (
                    fingerprint TEXT PRIMARY KEY,
                    result TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS file_requests (
                    position INTEGER PRIMARY KEY,
                    request TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS presets (
                    id TEXT PRIMARY KEY,
                    preset TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS device_groups (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS device_group_members (
                    group_id TEXT NOT NULL,
                    fingerprint TEXT NOT NULL,
                    PRIMARY KEY (group_id, fingerprint)
                );
            """)

            columns = {row["name"] for row in connection.execute("PRAGMA table_info(transfers)")}
            for column, kind in (ADDED_COLUMNS | EARLIER_COLUMNS | SEPARATE_COLUMNS).items():
                if column not in columns:
                    connection.execute(f"ALTER TABLE transfers ADD COLUMN {column} {kind}")
            connection.execute("""
                CREATE INDEX IF NOT EXISTS idx_transfers_resume_key
                ON transfers(resume_key) WHERE resume_key IS NOT NULL
            """)
            connection.execute("""
                CREATE INDEX IF NOT EXISTS idx_transfers_finished_at
                ON transfers(finished_at)
            """)
            connection.execute("""
                CREATE INDEX IF NOT EXISTS idx_transfers_peer_id
                ON transfers(peer_id, started_at)
            """)

            profile_columns = {
                row["name"] for row in connection.execute("PRAGMA table_info(device_profiles)")
            }
            if "link_tests" not in profile_columns:
                connection.execute("""
                    ALTER TABLE device_profiles ADD COLUMN link_tests TEXT NOT NULL DEFAULT 'ask'
                """)

            settings_columns = {
                row["name"] for row in connection.execute("PRAGMA table_info(settings)")
            }
            for column in SWITCHES:
                if column not in settings_columns:
                    connection.execute(f"""
                        ALTER TABLE settings ADD COLUMN {column}
                        INTEGER NOT NULL DEFAULT 1 CHECK({column} IN (0, 1))
                    """)
            for column in OPTIONS:
                if column not in settings_columns:
                    connection.execute(f"""
                        ALTER TABLE settings ADD COLUMN {column}
                        INTEGER NOT NULL DEFAULT 0 CHECK({column} IN (0, 1))
                    """)
            for column in LIMITS:
                if column not in settings_columns:
                    connection.execute(f"""
                        ALTER TABLE settings ADD COLUMN {column}
                        INTEGER CHECK({column} BETWEEN 1 AND {MAX_BANDWIDTH})
                    """)

            for column, default in CHOICES.items():
                if column not in settings_columns:
                    connection.execute(f"""
                        ALTER TABLE settings ADD COLUMN {column}
                        TEXT NOT NULL DEFAULT '{default}'
                    """)

            connection.execute(
                """
                INSERT OR IGNORE INTO settings (
                    id,
                    device_name,
                    receive_directory,
                    max_outgoing_sessions
                )
                VALUES (1, ?, ?, ?)
            """,
                (
                    DEFAULT_DEVICE_NAME,
                    str(DEFAULT_RECEIVE_DIRECTORY),
                    MAX_OUTGOING_SESSIONS,
                ),
            )

            connection.execute(
                """
                UPDATE transfers
                SET status = 'interrupted',
                    error = 'Application closed during transfer',
                    finished_at = ?
                WHERE status = 'active'
            """,
                (datetime.now(UTC).isoformat(),),
            )

    def save_transfer(self, transfer):
        columns = ", ".join(TRANSFER_COLUMNS)

        placeholders = ", ".join("?" for _ in TRANSFER_COLUMNS)

        updates = ", ".join(
            f"{column} = excluded.{column}"
            for column in TRANSFER_COLUMNS
            if column != "id"
        )

        transfer = transfer | {
            column: json.dumps(transfer[column]) if transfer.get(column) else None
            for column in JSON_COLUMNS
        }
        values = tuple(
            transfer.get(column) if column in ADDED_COLUMNS else transfer[column]
            for column in TRANSFER_COLUMNS
        )
        key = transfer.get("resume_key")
        transfer_id = transfer["id"]
        direction = transfer["direction"]
        size = transfer["total_bytes"]

        with closing(self.connect()) as connection, connection:
            cursor = connection.execute(
                f"""
                INSERT INTO transfers ({columns})
                SELECT {placeholders}
                WHERE NOT EXISTS (
                    SELECT 1 FROM transfers
                    WHERE resume_key = ? AND direction = ? AND total_bytes = ?
                        AND status = 'completed' AND id <> ?
                )
                ON CONFLICT(id) DO UPDATE SET
                    {updates}
                WHERE transfers.status = 'active'
                """,
                (*values, key, direction, size, transfer_id),
            )
            if key and cursor.rowcount == 1 and transfer["status"] == "completed":
                self._absorb(
                    connection, transfer_id, "status = 'interrupted' AND total_bytes = ?",
                    (key, direction, size),
                )
            elif key and cursor.rowcount == 0:
                connection.execute("""
                    DELETE FROM transfers WHERE id = ? AND status = 'active'
                """, (transfer_id,))
            if key:
                # A transfer is no longer paused once it continues.
                self._absorb(
                    connection, transfer_id, "status = 'paused' AND id <> ?",
                    (key, direction, transfer_id),
                )
            return cursor.rowcount == 1

    @staticmethod
    def _absorb(connection, transfer_id, condition, parameters):
        """Replace earlier attempts by the transfer that continues them.

        Their data did cross the network, so it still counts, but only once.
        """
        earlier = f"resume_key = ? AND direction = ? AND {condition}"
        count, size, seconds = connection.execute(f"""
            SELECT
                COUNT(*) + TOTAL(earlier_attempts),
                TOTAL(COALESCE(network_bytes, 0) + earlier_bytes),
                TOTAL(COALESCE(active_seconds, 0) + earlier_seconds)
            FROM transfers WHERE {earlier}
        """, parameters).fetchone()
        if count:
            connection.execute("""
                UPDATE transfers SET
                    earlier_attempts = earlier_attempts + ?,
                    earlier_bytes = earlier_bytes + ?,
                    earlier_seconds = earlier_seconds + ?
                WHERE id = ?
            """, (int(count), int(size), seconds, transfer_id))
            connection.execute(f"DELETE FROM transfers WHERE {earlier}", parameters)

    def withdraw_transfer(self, transfer_id):
        """Forget a file that was announced but not started."""
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "DELETE FROM transfers WHERE id = ? AND status = 'active'", (transfer_id,)
            )

    def paused_transfers(self):
        with closing(self.connect()) as connection:
            return [known_transfer(row) for row in connection.execute("""
                SELECT * FROM transfers WHERE status = 'paused' ORDER BY started_at, id
            """)]

    def last_attempt(self, key):
        """Return the latest entry of an outgoing transfer that can be resumed."""
        with closing(self.connect()) as connection:
            row = connection.execute("""
                SELECT * FROM transfers WHERE resume_key = ? AND direction = 'send'
                ORDER BY started_at DESC, id DESC LIMIT 1
            """, (key,)).fetchone()
            return known_transfer(row) if row else None

    def attempts(self, task_id):
        """Return the history of one outgoing transfer, which can have several files."""
        with closing(self.connect()) as connection:
            # Entries are named after their task, followed by a colon and a number.
            return [dict(row) for row in connection.execute("""
                SELECT filename, status, resume_key FROM transfers
                WHERE id > ? || ':' AND id < ? || ';' AND direction = 'send'
            """, (task_id, task_id))]

    def end_pause(self, transfer_id, status, error):
        """Record the outcome of a paused transfer that cannot continue."""
        with closing(self.connect()) as connection, connection:
            connection.execute("""
                UPDATE transfers SET status = ?, error = ?
                WHERE id = ? AND status = 'paused'
            """, (status, error, transfer_id))

    def load_queue(self):
        with closing(self.connect()) as connection:
            return [
                json.loads(row["task"])
                for row in connection.execute("SELECT task FROM queue ORDER BY position")
            ]

    def save_queue(self, tasks):
        with closing(self.connect()) as connection, connection:
            connection.execute("DELETE FROM queue")
            connection.executemany(
                "INSERT INTO queue (position, task) VALUES (?, ?)",
                [(position, json.dumps(task)) for position, task in enumerate(tasks)],
            )

    def completed_outgoing_keys(self, keys):
        placeholders = ", ".join("?" for _ in keys)
        with closing(self.connect()) as connection:
            return {row["resume_key"] for row in connection.execute(f"""
                SELECT resume_key FROM transfers
                WHERE direction = 'send' AND status = 'completed'
                    AND resume_key IN ({placeholders})
            """, keys)}

    def get_received(self, transfer_id):
        """Return where a received file or folder was saved, if that is known."""
        with closing(self.connect()) as connection:
            row = connection.execute("""
                SELECT filename, location FROM transfers
                WHERE id = ? AND direction = 'receive' AND status = 'completed'
                    AND location IS NOT NULL
            """, (transfer_id,)).fetchone()
            return dict(row) if row else None

    @staticmethod
    def _history_filter(
        *,
        search="",
        aliases=(),
        direction=None,
        status=None,
        peer=None,
        mode=None,
        since=None,
        until=None,
    ):
        clauses = []
        parameters = []
        if term := search.strip().casefold():
            # The aliases of devices are not stored with their transfers.
            placeholders = ", ".join("?" for _ in aliases)
            clauses.append(
                "(instr(casefold(filename), ?) > 0 OR "
                "instr(casefold(COALESCE(peer_name, '')), ?) > 0 OR "
                "instr(casefold(peer), ?) > 0 OR "
                f"peer_id IN ({placeholders}))"
            )
            parameters.extend((term, term, term, *aliases))
        if direction is not None:
            clauses.append("direction = ?")
            parameters.append(direction)
        if status is not None:
            clauses.append("status = ?")
            parameters.append(status)
        if peer is not None:
            kind, _, value = peer.partition(":")
            if kind == "id":
                clauses.append("peer_id = ?")
            else:
                # Older transfers were recorded without an identity.
                clauses.append("peer_id IS NULL AND COALESCE(peer_name, peer) = ?")
            parameters.append(value)
        if mode is not None:
            clauses.append(MODES[mode])
        if since is not None:
            clauses.append("started_at >= ?")
            parameters.append(since)
        if until is not None:
            clauses.append("started_at < ?")
            parameters.append(until)
        return ("WHERE " + " AND ".join(clauses) if clauses else ""), parameters

    def get_history(self, limit=50, offset=0, *, sort="date", order="desc", **filters):
        where, parameters = self._history_filter(**filters)
        column = SORT_COLUMNS[sort]
        direction = "ASC" if order == "asc" else "DESC"

        with closing(self.connect()) as connection, connection:
            connection.create_function("casefold", 1, str.casefold, deterministic=True)
            # Both queries must see the same snapshot during concurrent writes.
            connection.execute("BEGIN")
            rows = connection.execute(
                f"""
                SELECT *
                FROM transfers
                {where}
                ORDER BY {column} {direction}, id {direction}
                LIMIT ? OFFSET ?
                """,
                (*parameters, limit, offset),
            ).fetchall()

            total = connection.execute(
                f"SELECT COUNT(*) FROM transfers {where}", parameters
            ).fetchone()[0]

            return {
                "items": [known_transfer(row) for row in rows],
                "total": total,
                "limit": limit,
                "offset": offset,
            }

    def read_history(self, **filters):
        """Yield all matching entries without holding them in memory together."""
        where, parameters = self._history_filter(**filters)
        with closing(self.connect()) as connection:
            connection.create_function("casefold", 1, str.casefold, deterministic=True)
            for row in connection.execute(
                f"SELECT * FROM transfers {where} ORDER BY started_at DESC, id DESC", parameters
            ):
                yield known_transfer(row)

    def get_transfer(self, transfer_id):
        with closing(self.connect()) as connection:
            row = connection.execute(
                "SELECT * FROM transfers WHERE id = ?", (transfer_id,)
            ).fetchone()
            return known_transfer(row) if row else None

    def delete_transfer(self, transfer_id):
        """Delete only the entry. A transfer that can still continue keeps its own."""
        with closing(self.connect()) as connection, connection:
            return connection.execute("""
                DELETE FROM transfers WHERE id = ? AND status NOT IN ('active', 'paused')
            """, (transfer_id,)).rowcount == 1

    def history_devices(self):
        """Return every device in the history under the name that it had last."""
        with closing(self.connect()) as connection:
            # SQLite takes the other columns from the row with the maximum.
            return [
                {"id": f"id:{row['peer_id']}" if row["peer_id"] else f"name:{row['name']}",
                 "peer_id": row["peer_id"], "name": row["name"]}
                for row in connection.execute("""
                    SELECT peer_id, COALESCE(peer_name, peer) AS name, MAX(started_at)
                    FROM transfers
                    GROUP BY COALESCE(peer_id, 'name:' || COALESCE(peer_name, peer))
                    ORDER BY MAX(started_at) DESC
                """)
            ]

    def received_folders(self, peer_id, name):
        """Return where earlier versions of a folder from one device were saved."""
        with closing(self.connect()) as connection:
            return [dict(row) for row in connection.execute("""
                SELECT filename, location, total_bytes, file_count, finished_at
                FROM transfers
                WHERE direction = 'receive' AND status = 'completed' AND peer_id = ?
                    AND file_count IS NOT NULL AND location IS NOT NULL
                    AND COALESCE(offered_name, filename) = ?
                ORDER BY finished_at DESC LIMIT 32
            """, (peer_id, name))]

    def first_transfer_time(self):
        with closing(self.connect()) as connection:
            return connection.execute("""
                SELECT MIN(finished_at) FROM transfers WHERE status NOT IN ('active', 'paused')
            """).fetchone()[0]

    def get_statistics(self, since=None, until=None, bucket="day"):
        """Summarize the finished transfers of a period.

        A completed transfer counts with its full size. Network data includes every
        attempt. A paused or active transfer counts once it has finished.
        """
        clauses = ["status NOT IN ('active', 'paused')"]
        parameters = []
        if since is not None:
            clauses.append("finished_at >= ?")
            parameters.append(since)
        if until is not None:
            clauses.append("finished_at < ?")
            parameters.append(until)
        source = f"FROM transfers WHERE {' AND '.join(clauses)}"
        completed = "status = 'completed'"
        sums = f"""
            TOTAL(CASE WHEN {completed} AND direction = 'send' THEN total_bytes END) AS sent,
            TOTAL(CASE WHEN {completed} AND direction = 'receive' THEN total_bytes END)
                AS received,
            COUNT(CASE WHEN {completed} THEN 1 END) AS completed,
            COUNT(CASE WHEN status IN ('failed', 'interrupted') THEN 1 END) AS failed,
            COUNT(CASE WHEN status = 'cancelled' THEN 1 END) AS cancelled
        """
        speeds = f"""
            TOTAL(CASE WHEN active_seconds > 0 THEN {MEASURED} END)
                / NULLIF(TOTAL(CASE WHEN active_seconds > 0
                    THEN active_seconds + earlier_seconds END), 0) AS average_bps,
            MAX(peak_bps) AS peak_bps
        """
        with closing(self.connect()) as connection, connection:
            connection.execute("BEGIN")
            totals = connection.execute(f"""
                SELECT {sums}, {speeds},
                    TOTAL(CASE WHEN {completed} AND direction = 'send'
                        THEN COALESCE(file_count, 1) END) AS files_sent,
                    COUNT(CASE WHEN {completed} AND direction = 'send'
                        AND file_count IS NOT NULL THEN 1 END) AS folders_sent,
                    TOTAL(CASE WHEN direction = 'send' THEN {MEASURED} END) AS network_sent,
                    TOTAL(CASE WHEN direction = 'receive' THEN {MEASURED} END)
                        AS network_received,
                    TOTAL(CASE WHEN {completed} THEN reused_bytes END) AS reused_bytes,
                    COUNT(CASE WHEN network_bytes IS NULL THEN 1 END) AS unmeasured
                {source}
            """, parameters).fetchone()
            series = connection.execute(f"""
                SELECT strftime('{BUCKETS[bucket]}', finished_at, 'localtime') AS period, {sums}
                {source} GROUP BY period ORDER BY period
            """, parameters).fetchall()
            devices = connection.execute(f"""
                SELECT peer_id, COALESCE(peer_name, peer) AS name,
                    MAX(finished_at) AS last_activity, {sums},
                    COUNT(*) AS transfers,
                    TOTAL(CASE WHEN active_seconds > 0 THEN {MEASURED} END)
                        / NULLIF(TOTAL(CASE WHEN active_seconds > 0
                            THEN active_seconds + earlier_seconds END), 0) AS average_bps
                {source}
                GROUP BY COALESCE(peer_id, 'name:' || COALESCE(peer_name, peer))
                ORDER BY sent + received DESC, last_activity DESC
            """, parameters).fetchall()
        whole = ("sent", "received", "files_sent", "network_sent", "network_received",
                 "reused_bytes")

        def count(row):
            return {
                key: int(value) if key in whole else value for key, value in dict(row).items()
            }

        return {
            "totals": count(totals),
            "series": [count(row) for row in series],
            "devices": [
                count(row)
                | {"id": f"id:{row['peer_id']}" if row["peer_id"] else f"name:{row['name']}"}
                for row in devices
            ],
        }

    def load_operations(self):
        with closing(self.connect()) as connection:
            return [
                json.loads(row["operation"])
                for row in connection.execute("SELECT operation FROM operations ORDER BY created_at")
            ]

    def save_operation(self, operation):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "INSERT OR REPLACE INTO operations (id, created_at, operation) VALUES (?, ?, ?)",
                (operation["id"], operation["created_at"], json.dumps(operation)),
            )

    def delete_operation(self, operation_id):
        with closing(self.connect()) as connection, connection:
            connection.execute("DELETE FROM operations WHERE id = ?", (operation_id,))

    def load_profiles(self):
        with closing(self.connect()) as connection:
            return {
                row["fingerprint"]: {column: row[column] for column in PROFILE_COLUMNS} | {
                    "favorite": bool(row["favorite"]),
                    "auto_accept": bool(row["auto_accept"]),
                    "folder_updates": (
                        None if row["folder_updates"] is None else bool(row["folder_updates"])
                    ),
                }
                for row in connection.execute("SELECT * FROM device_profiles")
            }

    def save_profile(self, fingerprint, profile):
        columns = ", ".join(PROFILE_COLUMNS)
        placeholders = ", ".join("?" for _ in PROFILE_COLUMNS)
        with closing(self.connect()) as connection, connection:
            connection.execute(
                f"""
                INSERT OR REPLACE INTO device_profiles (fingerprint, {columns})
                VALUES (?, {placeholders})
                """,
                (fingerprint, *(profile[column] for column in PROFILE_COLUMNS)),
            )

    def save_integrity(self, transfer_id, result):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "UPDATE transfers SET integrity = ? WHERE id = ?",
                (json.dumps(result), transfer_id),
            )

    def received_keys(self):
        """Return the keys of all received folders that the history still lists."""
        with closing(self.connect()) as connection:
            return {row["resume_key"] for row in connection.execute("""
                SELECT resume_key FROM transfers
                WHERE direction = 'receive' AND file_count IS NOT NULL
                    AND resume_key IS NOT NULL
            """)}

    def recent_errors(self, peer_id, limit):
        with closing(self.connect()) as connection:
            return [dict(row) for row in connection.execute("""
                SELECT finished_at, status, error FROM transfers
                WHERE peer_id = ? AND error IS NOT NULL
                    AND status IN ('failed', 'interrupted')
                ORDER BY finished_at DESC LIMIT ?
            """, (peer_id, limit))]

    def load_link_results(self):
        with closing(self.connect()) as connection:
            return {
                row["fingerprint"]: json.loads(row["result"])
                for row in connection.execute("SELECT * FROM link_results")
            }

    def save_link_result(self, result):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "INSERT OR REPLACE INTO link_results (fingerprint, result) VALUES (?, ?)",
                (result["peer_id"], json.dumps(result)),
            )

    def load_file_requests(self):
        with closing(self.connect()) as connection:
            return [
                json.loads(row["request"]) for row in
                connection.execute("SELECT request FROM file_requests ORDER BY position")
            ]

    def save_file_requests(self, requests):
        with closing(self.connect()) as connection, connection:
            connection.execute("DELETE FROM file_requests")
            connection.executemany(
                "INSERT INTO file_requests (position, request) VALUES (?, ?)",
                [(position, json.dumps(item)) for position, item in enumerate(requests)],
            )

    def load_presets(self):
        with closing(self.connect()) as connection:
            return [
                json.loads(row["preset"]) for row in connection.execute("SELECT preset FROM presets")
            ]

    def save_preset(self, preset):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "INSERT OR REPLACE INTO presets (id, preset) VALUES (?, ?)",
                (preset["id"], json.dumps(preset)),
            )

    def delete_preset(self, preset_id):
        with closing(self.connect()) as connection, connection:
            connection.execute("DELETE FROM presets WHERE id = ?", (preset_id,))

    def delete_profile(self, fingerprint):
        """Forget everything that was chosen for a device that is no longer trusted."""
        with closing(self.connect()) as connection, connection:
            for table in ("device_profiles", "device_group_members", "link_results"):
                connection.execute(f"DELETE FROM {table} WHERE fingerprint = ?", (fingerprint,))

    def load_groups(self):
        with closing(self.connect()) as connection:
            groups = {
                row["id"]: {"id": row["id"], "name": row["name"], "members": []}
                for row in connection.execute("SELECT id, name FROM device_groups")
            }
            for row in connection.execute(
                "SELECT group_id, fingerprint FROM device_group_members ORDER BY rowid"
            ):
                if row["group_id"] in groups:
                    groups[row["group_id"]]["members"].append(row["fingerprint"])
            return groups

    def save_group(self, group):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "INSERT OR REPLACE INTO device_groups (id, name) VALUES (?, ?)",
                (group["id"], group["name"]),
            )
            connection.execute(
                "DELETE FROM device_group_members WHERE group_id = ?", (group["id"],)
            )
            connection.executemany(
                "INSERT INTO device_group_members (group_id, fingerprint) VALUES (?, ?)",
                [(group["id"], fingerprint) for fingerprint in group["members"]],
            )

    def delete_group(self, group_id):
        with closing(self.connect()) as connection, connection:
            connection.execute("DELETE FROM device_group_members WHERE group_id = ?", (group_id,))
            connection.execute("DELETE FROM device_groups WHERE id = ?", (group_id,))

    def get_settings(self):
        with closing(self.connect()) as connection:
            row = connection.execute(
                f"SELECT {', '.join(SETTINGS_COLUMNS)} FROM settings WHERE id = 1"
            ).fetchone()

            return dict(row) | {column: bool(row[column]) for column in (*SWITCHES, *OPTIONS)}

    def update_settings(self, settings):
        updates = ", ".join(f"{column} = ?" for column in SETTINGS_COLUMNS)
        with closing(self.connect()) as connection, connection:
            connection.execute(
                f"UPDATE settings SET {updates} WHERE id = 1",
                tuple(settings[column] for column in SETTINGS_COLUMNS),
            )
