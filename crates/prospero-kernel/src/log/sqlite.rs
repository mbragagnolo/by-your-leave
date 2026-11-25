//! SQLite storage for the event log (D-18).
//!
//! The log is one insert-only table. Triggers refuse any UPDATE or DELETE, so
//! even a bug in the kernel, or a hand-written statement on the kernel's own
//! connection, cannot rewrite history (FR-LOG-1). Nothing outside this file
//! knows the store is SQLite.

use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::Path;

use super::envelope::{Event, EventId, GoalContext, GoalId, Scope, TaskId, Trust};
use super::error::LogError;

/// Version of the on-disk layout, kept in `PRAGMA user_version`. Changes to
/// the layout may only add; they never rewrite stored events.
const STORE_FORMAT: i64 = 2;

const CREATE: &str = "
CREATE TABLE IF NOT EXISTS events (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    id             TEXT    NOT NULL UNIQUE,
    time_ms        INTEGER NOT NULL,
    type           TEXT    NOT NULL,
    schema_version INTEGER NOT NULL,
    root_goal_id   TEXT,
    goal_id        TEXT,
    task_id        TEXT,
    caused_by      TEXT    REFERENCES events(id),
    scope          TEXT    NOT NULL,
    actor          TEXT    NOT NULL,
    trust          TEXT    NOT NULL,
    payload        TEXT    NOT NULL,
    prev_hash      TEXT,
    CHECK ((root_goal_id IS NULL) = (goal_id IS NULL)),
    CHECK (task_id IS NULL OR goal_id IS NOT NULL)
) STRICT;

CREATE INDEX IF NOT EXISTS events_caused_by ON events(caused_by);

CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'event log is append-only'); END;

CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'event log is append-only'); END;

CREATE TABLE IF NOT EXISTS blobs (
    hash  TEXT PRIMARY KEY,
    bytes BLOB NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS blobs_no_update BEFORE UPDATE ON blobs
BEGIN SELECT RAISE(ABORT, 'payload store is append-only'); END;

CREATE TRIGGER IF NOT EXISTS blobs_no_delete BEFORE DELETE ON blobs
BEGIN SELECT RAISE(ABORT, 'payload store is append-only'); END;
";

const COLUMNS: &str = "seq, id, time_ms, type, schema_version, root_goal_id, goal_id, task_id, \
                       caused_by, scope, actor, trust, payload, prev_hash";

pub(crate) struct SqliteStore {
    conn: Connection,
}

/// An event with everything but its sequence number, which the store assigns.
pub(crate) struct Unsequenced<'a> {
    pub id: EventId,
    pub time_ms: i64,
    pub event_type: &'a str,
    pub schema_version: u32,
    pub goal: Option<GoalContext>,
    pub caused_by: Option<EventId>,
    pub scope: &'a Scope,
    pub actor_json: String,
    pub trust: Trust,
    pub payload_json: String,
    pub prev_hash: Option<&'a str>,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self, LogError> {
        Self::init(Connection::open(path)?)
    }

    /// A connection that can only read. SQLite itself refuses any write on it.
    pub fn open_read_only(path: &Path) -> Result<Self, LogError> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if found > STORE_FORMAT {
            return Err(LogError::UnsupportedStoreFormat {
                found,
                supported: STORE_FORMAT,
            });
        }
        Ok(Self { conn })
    }

    fn init(conn: Connection) -> Result<Self, LogError> {
        // recursive_triggers makes the REPLACE conflict policy fire the delete
        // trigger instead of silently removing the old row.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA recursive_triggers = ON;",
        )?;
        let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if found > STORE_FORMAT {
            return Err(LogError::UnsupportedStoreFormat {
                found,
                supported: STORE_FORMAT,
            });
        }
        conn.execute_batch(CREATE)?;
        conn.pragma_update(None, "user_version", STORE_FORMAT)?;
        Ok(Self { conn })
    }

    pub fn contains(&self, id: EventId) -> Result<bool, LogError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM events WHERE id = ?1",
                [id.to_string()],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn append(&mut self, e: Unsequenced<'_>) -> Result<u64, LogError> {
        let (root, goal, task) = match e.goal {
            Some(g) => (
                Some(g.root_goal_id.to_string()),
                Some(g.goal_id.to_string()),
                g.task_id.map(|t| t.to_string()),
            ),
            None => (None, None, None),
        };
        self.conn.execute(
            "INSERT INTO events (id, time_ms, type, schema_version, root_goal_id, goal_id, \
             task_id, caused_by, scope, actor, trust, payload, prev_hash) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                e.id.to_string(),
                e.time_ms,
                e.event_type,
                e.schema_version,
                root,
                goal,
                task,
                e.caused_by.map(|c| c.to_string()),
                e.scope.as_str(),
                e.actor_json,
                e.trust.as_str(),
                e.payload_json,
                e.prev_hash,
            ],
        )?;
        Ok(self.conn.last_insert_rowid() as u64)
    }

    /// Store `bytes` under `hash` once. Storing the same content again is a
    /// no-op, so one blob exists however often it is stored (FR-LOG-5).
    pub fn put_blob(&mut self, hash: &str, bytes: &[u8]) -> Result<(), LogError> {
        self.conn.execute(
            "INSERT INTO blobs (hash, bytes) VALUES (?1, ?2) ON CONFLICT(hash) DO NOTHING",
            params![hash, bytes],
        )?;
        Ok(())
    }

    pub fn get_blob(&self, hash: &str) -> Result<Option<Vec<u8>>, LogError> {
        Ok(self
            .conn
            .query_row("SELECT bytes FROM blobs WHERE hash = ?1", [hash], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn get(&self, id: EventId) -> Result<Option<Event>, LogError> {
        let sql = format!("SELECT {COLUMNS} FROM events WHERE id = ?1");
        let raw = self
            .conn
            .query_row(&sql, [id.to_string()], RawRow::from_row)
            .optional()?;
        raw.map(RawRow::into_event).transpose()
    }

    pub fn read_after(&self, after_seq: u64, limit: usize) -> Result<Vec<Event>, LogError> {
        let sql = format!("SELECT {COLUMNS} FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![after_seq as i64, limit], RawRow::from_row)?;
        rows.map(|r| r.map_err(LogError::from).and_then(RawRow::into_event))
            .collect()
    }
}

/// A row as SQLite returns it, before parsing into an `Event`.
struct RawRow {
    seq: i64,
    id: String,
    time_ms: i64,
    event_type: String,
    schema_version: i64,
    root_goal_id: Option<String>,
    goal_id: Option<String>,
    task_id: Option<String>,
    caused_by: Option<String>,
    scope: String,
    actor: String,
    trust: String,
    payload: String,
    prev_hash: Option<String>,
}

impl RawRow {
    fn from_row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            seq: r.get(0)?,
            id: r.get(1)?,
            time_ms: r.get(2)?,
            event_type: r.get(3)?,
            schema_version: r.get(4)?,
            root_goal_id: r.get(5)?,
            goal_id: r.get(6)?,
            task_id: r.get(7)?,
            caused_by: r.get(8)?,
            scope: r.get(9)?,
            actor: r.get(10)?,
            trust: r.get(11)?,
            payload: r.get(12)?,
            prev_hash: r.get(13)?,
        })
    }

    fn into_event(self) -> Result<Event, LogError> {
        let seq = self.seq;
        let corrupt = |reason: String| LogError::Corrupt { seq, reason };
        let uuid = |s: &str| s.parse().map_err(|e: uuid::Error| corrupt(e.to_string()));

        let goal = match (self.root_goal_id, self.goal_id) {
            (Some(root), Some(goal)) => Some(GoalContext {
                root_goal_id: GoalId(uuid(&root)?),
                goal_id: GoalId(uuid(&goal)?),
                task_id: self.task_id.as_deref().map(uuid).transpose()?.map(TaskId),
            }),
            _ => None,
        };
        Ok(Event {
            id: EventId(uuid(&self.id)?),
            seq: u64::try_from(seq).map_err(|e| corrupt(e.to_string()))?,
            time_ms: self.time_ms,
            schema_version: u32::try_from(self.schema_version)
                .map_err(|e| corrupt(e.to_string()))?,
            event_type: self.event_type,
            goal,
            caused_by: self
                .caused_by
                .as_deref()
                .map(uuid)
                .transpose()?
                .map(EventId),
            scope: Scope::try_from(self.scope).map_err(|e| corrupt(e.to_string()))?,
            actor: serde_json::from_str(&self.actor).map_err(|e| corrupt(e.to_string()))?,
            trust: self.trust.parse().map_err(corrupt)?,
            payload: serde_json::from_str(&self.payload).map_err(|e| corrupt(e.to_string()))?,
            prev_hash: self.prev_hash,
        })
    }
}
