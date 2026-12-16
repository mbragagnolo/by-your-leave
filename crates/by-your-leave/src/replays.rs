//! Where replays are kept (FR-AUD-2): a database beside the log, never the
//! log itself, so a replay's results cannot be mistaken for history. The log
//! holds only that a replay ran (`replay.finished`); the model requests and
//! responses, and what the role proposed, are here.
//!
//! Chat replay runs (FR-BOT-4) are kept here too: which turns a run
//! replayed against which candidates, and the replays it made.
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
             CREATE TABLE IF NOT EXISTS runs (
                 id       TEXT    PRIMARY KEY,
                 time_ms  INTEGER NOT NULL,
                 record   TEXT    NOT NULL
             ) STRICT;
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

    /// One replay's record.
    pub fn get(&self, id: &str) -> Result<Option<Value>, String> {
        self.record_of("SELECT record FROM replays WHERE id = ?1", id)
    }

    /// Keep a chat replay run's record (FR-BOT-4), or replace it as the run
    /// goes on.
    pub fn put_run(&mut self, record: &Value) -> Result<(), String> {
        let err = |e: rusqlite::Error| e.to_string();
        let id = record["id"].as_str().unwrap_or_default();
        let text = record.to_string();
        let changed = self
            .conn
            .execute(
                "UPDATE runs SET record = ?2 WHERE id = ?1",
                params![id, text],
            )
            .map_err(err)?;
        if changed == 0 {
            self.conn
                .execute(
                    "INSERT INTO runs (id, time_ms, record) VALUES (?1, ?2, ?3)",
                    params![id, record["time_ms"].as_i64().unwrap_or(0), text],
                )
                .map_err(err)?;
        }
        Ok(())
    }

    /// One chat replay run's record.
    pub fn run(&self, id: &str) -> Result<Option<Value>, String> {
        self.record_of("SELECT record FROM runs WHERE id = ?1", id)
    }

    /// Every chat replay run kept, newest first.
    pub fn runs(&self) -> Result<Vec<Value>, String> {
        let err = |e: rusqlite::Error| e.to_string();
        let mut stmt = self
            .conn
            .prepare("SELECT record FROM runs ORDER BY time_ms DESC, id DESC")
            .map_err(err)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
        rows.map(|r| {
            r.map_err(err)
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        })
        .collect()
    }

    fn record_of(&self, sql: &str, id: &str) -> Result<Option<Value>, String> {
        let text = match self.conn.query_row(sql, [id], |r| r.get::<_, String>(0)) {
            Ok(t) => t,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| e.to_string())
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
            .execute("DELETE FROM runs WHERE time_ms < ?1", [before_ms])
            .map_err(err)?;
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(err)?;
        Ok(n as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store(dir: &tempfile::TempDir) -> ReplayStore {
        ReplayStore::open(&dir.path().join("replays.db")).unwrap()
    }

    #[test]
    fn a_run_is_kept_and_replaced_as_it_goes() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = store(&dir);
        s.put_run(&json!({ "id": "r1", "time_ms": 10, "status": "running" }))
            .unwrap();
        s.put_run(&json!({ "id": "r1", "time_ms": 10, "status": "finished" }))
            .unwrap();
        assert_eq!(s.run("r1").unwrap().unwrap()["status"], "finished");
        assert_eq!(s.runs().unwrap().len(), 1);
        assert_eq!(s.run("nope").unwrap(), None);
    }

    #[test]
    fn runs_are_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = store(&dir);
        for (id, t) in [("a", 1), ("c", 3), ("b", 2)] {
            s.put_run(&json!({ "id": id, "time_ms": t })).unwrap();
        }
        let ids: Vec<Value> = s.runs().unwrap().iter().map(|r| r["id"].clone()).collect();
        assert_eq!(ids, vec![json!("c"), json!("b"), json!("a")]);
    }

    #[test]
    fn a_replay_is_read_by_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = store(&dir);
        s.put(&json!({ "id": "x", "invocation": "i", "time_ms": 5 }), &[])
            .unwrap();
        assert_eq!(s.get("x").unwrap().unwrap()["invocation"], "i");
        assert_eq!(s.get("y").unwrap(), None);
    }

    #[test]
    fn expiry_forgets_old_runs_with_old_replays() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = store(&dir);
        s.put_run(&json!({ "id": "old", "time_ms": 5 })).unwrap();
        s.put_run(&json!({ "id": "new", "time_ms": 50 })).unwrap();
        s.expire(10).unwrap();
        assert_eq!(s.run("old").unwrap(), None);
        assert!(s.run("new").unwrap().is_some());
    }
}
