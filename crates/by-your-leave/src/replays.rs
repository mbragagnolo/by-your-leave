//! Where replays are kept (FR-AUD-2): a database beside the log, never the
//! log itself, so a replay's results cannot be mistaken for history. The log
//! holds only that a replay ran (`replay.finished`); the model requests and
//! responses, and what the role proposed, are here.
//!
//! Replays are not history, so this store may forget: the retention period
//! removes old replays as it does old blobs of the log (D-60).

use rusqlite::{Connection, params};
use serde_json::Value;
use std::path::Path;

pub struct ReplayStore {
    conn: Connection,
}

impl ReplayStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS replays (
                 id          TEXT    PRIMARY KEY,
                 invocation  TEXT    NOT NULL,
                 time_ms     INTEGER NOT NULL,
                 record      TEXT    NOT NULL
             ) STRICT;
             CREATE INDEX IF NOT EXISTS replays_invocation ON replays(invocation);
             CREATE TABLE IF NOT EXISTS blobs (
                 hash     TEXT    PRIMARY KEY,
                 time_ms  INTEGER NOT NULL,
                 bytes    BLOB    NOT NULL
             ) STRICT;",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    /// Keep one replay's record and the model exchanges it points to.
    pub fn put(&mut self, record: &Value, blobs: &[(String, Vec<u8>)]) -> Result<(), String> {
        let err = |e: rusqlite::Error| e.to_string();
        let time_ms = record["time_ms"].as_i64().unwrap_or(0);
        let tx = self.conn.transaction().map_err(err)?;
        for (hash, bytes) in blobs {
            tx.execute(
                "INSERT INTO blobs (hash, time_ms, bytes) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(hash) DO NOTHING",
                params![hash, time_ms, bytes],
            )
            .map_err(err)?;
        }
        tx.execute(
            "INSERT INTO replays (id, invocation, time_ms, record) VALUES (?1, ?2, ?3, ?4)",
            params![
                record["id"].as_str().unwrap_or_default(),
                record["invocation"].as_str().unwrap_or_default(),
                time_ms,
                record.to_string(),
            ],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    /// Every replay kept, of one invocation or of all, oldest first.
    pub fn list(&self, invocation: Option<&str>) -> Result<Vec<Value>, String> {
        let err = |e: rusqlite::Error| e.to_string();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT record FROM replays WHERE ?1 IS NULL OR invocation = ?1 \
                 ORDER BY time_ms, id",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map([invocation], |r| r.get::<_, String>(0))
            .map_err(err)?;
        rows.map(|r| {
            r.map_err(err)
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        })
        .collect()
    }

    /// Forget replays and exchanges older than `before_ms` (D-60), and
    /// overwrite them on disk. How many replays went.
    pub fn expire(&mut self, before_ms: i64) -> Result<u64, String> {
        let err = |e: rusqlite::Error| e.to_string();
        self.conn
            .pragma_update(None, "secure_delete", true)
            .map_err(err)?;
        let n = self
            .conn
            .execute("DELETE FROM replays WHERE time_ms < ?1", [before_ms])
            .map_err(err)?;
        self.conn
            .execute("DELETE FROM blobs WHERE time_ms < ?1", [before_ms])
            .map_err(err)?;
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(err)?;
        Ok(n as u64)
    }
}
