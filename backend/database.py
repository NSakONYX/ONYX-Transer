import sqlite3
from contextlib import closing
from datetime import UTC, datetime

from .config import (
    DATABASE_PATH,
    DEFAULT_DEVICE_NAME,
    DEFAULT_RECEIVE_DIRECTORY,
    MAX_OUTGOING_SESSIONS,
)

TRANSFER_COLUMNS = (
    "id",
    "job_id",
    "engine_id",
    "filename",
    "direction",
    "peer",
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
)


class Database:
    def __init__(self, path=DATABASE_PATH):
        self.path = path

    def connect(self):
        connection = sqlite3.connect(self.path, timeout=10)

        connection.row_factory = sqlite3.Row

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
                    total_bytes INTEGER NOT NULL,
                    transferred_bytes INTEGER NOT NULL,
                    percentage REAL NOT NULL,
                    speed_bps REAL NOT NULL,
                    eta_seconds REAL,
                    status TEXT NOT NULL,
                    sha256 TEXT,
                    error TEXT,
                    started_at TEXT NOT NULL,
                    finished_at TEXT
                );

                CREATE INDEX IF NOT EXISTS idx_transfers_started_at
                ON transfers(started_at DESC);

                CREATE TABLE IF NOT EXISTS settings (
                    id INTEGER PRIMARY KEY CHECK(id = 1),
                    device_name TEXT NOT NULL,
                    receive_directory TEXT NOT NULL,
                    max_outgoing_sessions INTEGER NOT NULL
                        CHECK(max_outgoing_sessions BETWEEN 1 AND 16)
                );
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

        values = tuple(transfer[column] for column in TRANSFER_COLUMNS)

        with closing(self.connect()) as connection, connection:
            connection.execute(
                f"""
                INSERT INTO transfers ({columns})
                VALUES ({placeholders})
                ON CONFLICT(id) DO UPDATE SET
                    {updates}
                """,
                values,
            )

    def get_history(self, limit=50, offset=0):
        with closing(self.connect()) as connection, connection:
            # Both queries must see the same snapshot during concurrent writes.
            connection.execute("BEGIN")
            rows = connection.execute(
                """
                SELECT *
                FROM transfers
                ORDER BY started_at DESC, id DESC
                LIMIT ? OFFSET ?
            """,
                (limit, offset),
            ).fetchall()

            total = connection.execute("""
                SELECT COUNT(*)
                FROM transfers
            """).fetchone()[0]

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
                    max_outgoing_sessions
                FROM settings
                WHERE id = 1
            """).fetchone()

            return dict(row)

    def update_settings(self, settings):
        with closing(self.connect()) as connection, connection:
            connection.execute(
                """
                UPDATE settings
                SET device_name = ?,
                    receive_directory = ?,
                    max_outgoing_sessions = ?
                WHERE id = 1
            """,
                (
                    settings["device_name"],
                    settings["receive_directory"],
                    settings["max_outgoing_sessions"],
                ),
            )
