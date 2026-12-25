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
)

# Columns that older profiles do not have.
ADDED_COLUMNS = {
    "peer_name": "TEXT",
    "resume_key": "TEXT",
    "file_count": "INTEGER",
    "files_done": "INTEGER",
    "location": "TEXT",
}

# Boolean settings that are on by default, also in profiles from older versions.
SWITCHES = (
    "automatic_discovery",
    "incoming_pairing",
    "incoming_transfers",
    "notifications",
)

# Optional limits in MiB/s. Without a value there is no limit.
LIMITS = ("send_limit", "receive_limit")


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
            """)

            columns = {row["name"] for row in connection.execute("PRAGMA table_info(transfers)")}
            for column, kind in ADDED_COLUMNS.items():
                if column not in columns:
                    connection.execute(f"ALTER TABLE transfers ADD COLUMN {column} {kind}")
            connection.execute("""
                CREATE INDEX IF NOT EXISTS idx_transfers_resume_key
                ON transfers(resume_key) WHERE resume_key IS NOT NULL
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
            for column in LIMITS:
                if column not in settings_columns:
                    connection.execute(f"""
                        ALTER TABLE settings ADD COLUMN {column}
                        INTEGER CHECK({column} BETWEEN 1 AND {MAX_BANDWIDTH})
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
                connection.execute("""
                    DELETE FROM transfers
                    WHERE resume_key = ? AND direction = ? AND total_bytes = ?
                        AND status = 'interrupted'
                """, (key, direction, size))
            elif key and cursor.rowcount == 0:
                connection.execute("""
                    DELETE FROM transfers WHERE id = ? AND status = 'active'
                """, (transfer_id,))
            if key:
                # A transfer is no longer paused once it continues.
                connection.execute("""
                    DELETE FROM transfers
                    WHERE resume_key = ? AND direction = ? AND status = 'paused' AND id <> ?
                """, (key, direction, transfer_id))
            return cursor.rowcount == 1

    def withdraw_transfer(self, transfer_id):
        """Forget a file that was announced but not started."""
        with closing(self.connect()) as connection, connection:
            connection.execute(
                "DELETE FROM transfers WHERE id = ? AND status = 'active'", (transfer_id,)
            )

    def paused_transfers(self):
        with closing(self.connect()) as connection:
            return [dict(row) for row in connection.execute("""
                SELECT * FROM transfers WHERE status = 'paused' ORDER BY started_at, id
            """)]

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

    def get_history(
        self,
        limit=50,
        offset=0,
        *,
        search="",
        direction=None,
        status=None,
        order="desc",
    ):
        clauses = []
        parameters = []
        if term := search.strip().casefold():
            clauses.append(
                "(instr(casefold(filename), ?) > 0 OR "
                "instr(casefold(COALESCE(peer_name, '')), ?) > 0 OR "
                "instr(casefold(peer), ?) > 0)"
            )
            parameters.extend((term, term, term))
        if direction is not None:
            clauses.append("direction = ?")
            parameters.append(direction)
        if status is not None:
            clauses.append("status = ?")
            parameters.append(status)
        where = "WHERE " + " AND ".join(clauses) if clauses else ""
        sort = "ASC" if order == "asc" else "DESC"

        with closing(self.connect()) as connection, connection:
            connection.create_function("casefold", 1, str.casefold, deterministic=True)
            # Both queries must see the same snapshot during concurrent writes.
            connection.execute("BEGIN")
            rows = connection.execute(
                f"""
                SELECT *
                FROM transfers
                {where}
                ORDER BY started_at {sort}, id {sort}
                LIMIT ? OFFSET ?
                """,
                (*parameters, limit, offset),
            ).fetchall()

            total = connection.execute(
                f"SELECT COUNT(*) FROM transfers {where}", parameters
            ).fetchone()[0]

            return {
                "items": [dict(row) for row in rows],
                "total": total,
                "limit": limit,
                "offset": offset,
            }

    def get_settings(self):
        with closing(self.connect()) as connection:
            row = connection.execute("""
                SELECT
                    device_name,
                    receive_directory,
                    max_outgoing_sessions,
                    automatic_discovery,
                    incoming_pairing,
                    incoming_transfers,
                    notifications,
                    send_limit,
                    receive_limit
                FROM settings
                WHERE id = 1
            """).fetchone()

            return dict(row) | {column: bool(row[column]) for column in SWITCHES}

    def update_settings(self, settings):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                """
                UPDATE settings
                SET device_name = ?,
                    receive_directory = ?,
                    max_outgoing_sessions = ?,
                    automatic_discovery = ?,
                    incoming_pairing = ?,
                    incoming_transfers = ?,
                    notifications = ?,
                    send_limit = ?,
                    receive_limit = ?
                WHERE id = 1
            """,
                (
                    settings["device_name"],
                    settings["receive_directory"],
                    settings["max_outgoing_sessions"],
                    settings["automatic_discovery"],
                    settings["incoming_pairing"],
                    settings["incoming_transfers"],
                    settings["notifications"],
                    settings["send_limit"],
                    settings["receive_limit"],
                ),
            )
