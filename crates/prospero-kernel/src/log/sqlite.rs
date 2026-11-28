//! SQLite storage for the event log (D-18).
//!
//! The log is one insert-only table. Triggers refuse any UPDATE or DELETE, so
//! even a bug in the kernel, or a hand-written statement on the kernel's own
//! connection, cannot rewrite history (FR-LOG-1). Nothing outside this file
//! knows the store is SQLite.
//!
//! Each event carries the hash of the one before it and its own hash over
//! its content and that link (FR-LOG-6), so an event altered or removed by
//! anything that gets round the triggers is found by `verify`. A blob may be
//! removed only once its hash is recorded in `blob_expiry` (D-60).

use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::Path;

use super::envelope::{Event, EventId, GoalContext, GoalId, Scope, TaskId, Trust};
use super::error::LogError;

/// Version of the on-disk layout, kept in `PRAGMA user_version`. Changes to
/// the layout may only add; they never rewrite stored events.
const STORE_FORMAT: i64 = 3;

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

-- Each event's own hash (FR-LOG-6), kept beside the event so the events
-- table keeps the layout it has always had.
CREATE TABLE IF NOT EXISTS event_hashes (
    seq   INTEGER PRIMARY KEY REFERENCES events(seq),
    hash  TEXT    NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS event_hashes_no_update BEFORE UPDATE ON event_hashes
BEGIN SELECT RAISE(ABORT, 'event log is append-only'); END;

CREATE TRIGGER IF NOT EXISTS event_hashes_no_delete BEFORE DELETE ON event_hashes
BEGIN SELECT RAISE(ABORT, 'event log is append-only'); END;

CREATE TABLE IF NOT EXISTS blobs (
    hash  TEXT PRIMARY KEY,
    bytes BLOB NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS blobs_no_update BEFORE UPDATE ON blobs
BEGIN SELECT RAISE(ABORT, 'payload store is append-only'); END;

CREATE TABLE IF NOT EXISTS blob_expiry (
    hash     TEXT    PRIMARY KEY,
    time_ms  INTEGER NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS blob_expiry_no_update BEFORE UPDATE ON blob_expiry
BEGIN SELECT RAISE(ABORT, 'the record of expired payloads is append-only'); END;

CREATE TRIGGER IF NOT EXISTS blob_expiry_no_delete BEFORE DELETE ON blob_expiry
BEGIN SELECT RAISE(ABORT, 'the record of expired payloads is append-only'); END;
";

/// Format 2 refused every delete of a blob. From format 3 a blob may go once
/// its expiry is recorded (D-60).
const BLOBS_NO_DELETE: &str = "
DROP TRIGGER IF EXISTS blobs_no_delete;
CREATE TRIGGER blobs_no_delete BEFORE DELETE ON blobs
WHEN NOT EXISTS (SELECT 1 FROM blob_expiry WHERE hash = OLD.hash)
BEGIN SELECT RAISE(ABORT, 'payload store is append-only'); END;
";

/// `prev_hash` of the first event in a log.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const COLUMNS: &str = "e.seq, e.id, e.time_ms, e.type, e.schema_version, e.root_goal_id, \
                       e.goal_id, e.task_id, e.caused_by, e.scope, e.actor, e.trust, e.payload, \
                       e.prev_hash, h.hash";

/// Every event, with its own hash where it has one.
const FROM: &str = "events e LEFT JOIN event_hashes h ON h.seq = e.seq";

pub(crate) struct SqliteStore {
    conn: Connection,
    /// The hash of the last event: the next one's `prev_hash`.
    head: String,
}

/// What `verify` found in a log that holds together.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ChainReport {
    pub events: u64,
    /// The first event that carries the hash of the one before it. Events
    /// before it were written before M8 and are not covered.
    pub chained_from: Option<u64>,
    /// The hash of the last event.
    pub head: String,
    /// How many owner-device signatures were checked (FR-AUTH-5, D-66).
    pub signatures: u64,
}

/// Where a log stops holding together (FR-LOG-6).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("event {seq}: {reason}")]
pub struct ChainError {
    pub seq: u64,
    pub reason: String,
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
}

/// An appended event's place in the chain.
pub(crate) struct Appended {
    pub seq: u64,
    pub prev_hash: String,
    pub hash: String,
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
        if found < STORE_FORMAT {
            return Err(LogError::Store(
                format!(
                    "the log store is in an older format ({found}); the kernel brings it to \
                     format {STORE_FORMAT} when it next opens it"
                )
                .into(),
            ));
        }
        // A reader never appends, so it needs no head.
        Ok(Self {
            conn,
            head: String::new(),
        })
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
        // Layout changes only add (FR-LOG-1): from format 3, a table of each
        // event's own hash, and a delete trigger that lets an expired blob go.
        if found < 3 {
            conn.execute_batch(BLOBS_NO_DELETE)?;
        }
        conn.pragma_update(None, "user_version", STORE_FORMAT)?;
        let head = head_of(&conn)?;
        Ok(Self { conn, head })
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

    pub fn append(&mut self, e: Unsequenced<'_>) -> Result<Appended, LogError> {
        let (root, goal, task) = match e.goal {
            Some(g) => (
                Some(g.root_goal_id.to_string()),
                Some(g.goal_id.to_string()),
                g.task_id.map(|t| t.to_string()),
            ),
            None => (None, None, None),
        };
        let mut row = RawRow {
            seq: 0,
            id: e.id.to_string(),
            time_ms: e.time_ms,
            event_type: e.event_type.to_owned(),
            schema_version: i64::from(e.schema_version),
            root_goal_id: root,
            goal_id: goal,
            task_id: task,
            caused_by: e.caused_by.map(|c| c.to_string()),
            scope: e.scope.as_str().to_owned(),
            actor: e.actor_json,
            trust: e.trust.as_str().to_owned(),
            payload: e.payload_json,
            prev_hash: Some(self.head.clone()),
            hash: None,
        };
        let hash = row.content_hash();
        row.hash = Some(hash.clone());
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO events (id, time_ms, type, schema_version, root_goal_id, goal_id, \
             task_id, caused_by, scope, actor, trust, payload, prev_hash) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                row.id,
                row.time_ms,
                row.event_type,
                row.schema_version,
                row.root_goal_id,
                row.goal_id,
                row.task_id,
                row.caused_by,
                row.scope,
                row.actor,
                row.trust,
                row.payload,
                row.prev_hash,
            ],
        )?;
        let seq = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO event_hashes (seq, hash) VALUES (?1, ?2)",
            params![seq, hash],
        )?;
        tx.commit()?;
        let prev_hash = std::mem::replace(&mut self.head, hash.clone());
        Ok(Appended {
            seq: seq as u64,
            prev_hash,
            hash,
        })
    }

    /// Check every event against its own hash and the one before it
    /// (FR-LOG-6). Events written before M8 carry no hash; the first event
    /// after them carries the hash of the last of them.
    pub fn verify(&self) -> Result<ChainReport, ChainError> {
        let unreadable = |e: rusqlite::Error| ChainError {
            seq: 0,
            reason: format!("the log cannot be read: {e}"),
        };
        let sql = format!("SELECT {COLUMNS} FROM {FROM} ORDER BY e.seq");
        let mut stmt = self.conn.prepare(&sql).map_err(unreadable)?;
        let rows = stmt.query_map([], RawRow::from_row).map_err(unreadable)?;
        let mut before: Option<String> = None;
        let mut chained_from = None;
        let mut events = 0;
        let mut audit = crate::signing::Audit::default();
        for row in rows {
            let row = row.map_err(unreadable)?;
            let seq = row.seq as u64;
            let computed = row.content_hash();
            // Each signature against the devices the log has enrolled by
            // then, and the log as it was when it was prepared (FR-AUTH-5,
            // B-90).
            if row.payload.contains("\"signed\"") || row.event_type.starts_with("device.") {
                let payload: serde_json::Value =
                    serde_json::from_str(&row.payload).map_err(|e| ChainError {
                        seq,
                        reason: format!("its payload is not JSON: {e}"),
                    })?;
                audit
                    .event(&row.event_type, &payload)
                    .map_err(|reason| ChainError { seq, reason })?;
            }
            audit.seen(seq, &computed);
            match (&row.hash, &row.prev_hash) {
                (Some(h), Some(p)) => {
                    if *h != computed {
                        return Err(ChainError {
                            seq,
                            reason: "its content does not match its hash: it was altered".into(),
                        });
                    }
                    let follows = match &before {
                        Some(b) => p == b,
                        None => p == GENESIS,
                    };
                    if !follows {
                        return Err(ChainError {
                            seq,
                            reason: "it does not follow the event before it: an event before \
                                     it was altered or removed"
                                .into(),
                        });
                    }
                    chained_from.get_or_insert(seq);
                }
                _ if chained_from.is_some() => {
                    return Err(ChainError {
                        seq,
                        reason: "it carries no hash, though the events before it do: it was \
                                 altered or put in"
                            .into(),
                    });
                }
                _ => {}
            }
            before = Some(computed);
            events += 1;
        }
        Ok(ChainReport {
            events,
            chained_from,
            head: before.unwrap_or_else(|| GENESIS.to_owned()),
            signatures: audit.signatures,
        })
    }

    /// The last event's sequence number and hash: the head of the log, or
    /// 0 and `GENESIS` while it is empty.
    pub fn head(&self) -> Result<(u64, String), LogError> {
        let seq: Option<i64> = self
            .conn
            .query_row("SELECT MAX(seq) FROM events", [], |r| r.get(0))?;
        Ok((seq.unwrap_or(0) as u64, self.head.clone()))
    }

    /// The hash of every blob in the store.
    pub fn blob_hashes(&self) -> Result<Vec<String>, LogError> {
        let mut stmt = self.conn.prepare("SELECT hash FROM blobs")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Record each blob's expiry, then remove it, overwriting its bytes on
    /// disk (D-60). Returns how many were removed.
    pub fn expire_blobs(&mut self, hashes: &[String], time_ms: i64) -> Result<u64, LogError> {
        self.conn.pragma_update(None, "secure_delete", true)?;
        let tx = self.conn.transaction()?;
        let mut removed = 0;
        for h in hashes {
            tx.execute(
                "INSERT INTO blob_expiry (hash, time_ms) VALUES (?1, ?2) \
                 ON CONFLICT(hash) DO NOTHING",
                params![h, time_ms],
            )?;
            removed += tx.execute("DELETE FROM blobs WHERE hash = ?1", [h])? as u64;
        }
        tx.commit()?;
        // The write-ahead file may still hold the removed pages.
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(removed)
    }

    /// Whether a blob was expired (D-60).
    pub fn blob_expired(&self, hash: &str) -> Result<bool, LogError> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM blob_expiry WHERE hash = ?1")?
            .exists([hash])?)
    }

    /// The events caused by `id`, in order.
    pub fn effects_of(&self, id: EventId) -> Result<Vec<Event>, LogError> {
        let sql = format!("SELECT {COLUMNS} FROM {FROM} WHERE e.caused_by = ?1 ORDER BY e.seq");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([id.to_string()], RawRow::from_row)?;
        rows.map(|r| r.map_err(LogError::from).and_then(RawRow::into_event))
            .collect()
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
        let sql = format!("SELECT {COLUMNS} FROM {FROM} WHERE e.id = ?1");
        let raw = self
            .conn
            .query_row(&sql, [id.to_string()], RawRow::from_row)
            .optional()?;
        raw.map(RawRow::into_event).transpose()
    }

    pub fn read_after(&self, after_seq: u64, limit: usize) -> Result<Vec<Event>, LogError> {
        let sql = format!("SELECT {COLUMNS} FROM {FROM} WHERE e.seq > ?1 ORDER BY e.seq LIMIT ?2");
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
    hash: Option<String>,
}

/// The hash of the last event, or `GENESIS` for an empty log. An event from
/// before M8 has no stored hash, so it is computed from its content.
fn head_of(conn: &Connection) -> Result<String, LogError> {
    let sql = format!("SELECT {COLUMNS} FROM {FROM} ORDER BY e.seq DESC LIMIT 1");
    let last = conn.query_row(&sql, [], RawRow::from_row).optional()?;
    Ok(match last {
        Some(row) => row.hash.clone().unwrap_or_else(|| row.content_hash()),
        None => GENESIS.to_owned(),
    })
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
            hash: r.get(14)?,
        })
    }

    /// SHA-256 over the event as stored, its link to the one before
    /// included and its sequence number left out: the links order the
    /// events.
    fn content_hash(&self) -> String {
        use sha2::{Digest, Sha256};
        let fields = serde_json::json!([
            self.id,
            self.time_ms,
            self.event_type,
            self.schema_version,
            self.root_goal_id,
            self.goal_id,
            self.task_id,
            self.caused_by,
            self.scope,
            self.actor,
            self.trust,
            self.payload,
            self.prev_hash,
        ]);
        Sha256::digest(fields.to_string().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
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
            hash: self.hash,
        })
    }
}
