use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::catalogue::Catalogue;
use super::envelope::{Event, EventId, NewEvent};
use super::error::LogError;
use super::sqlite::{ChainError, ChainReport, SqliteStore, Unsequenced};

/// The append-only event log.
///
/// There is no update or delete here, by design (FR-LOG-1). An event is
/// appended only if its type is in the catalogue, its payload matches the
/// schema for its version (FR-LOG-3), and its cause is already in the log
/// (FR-LOG-4). Because a cause must exist before its effect, cause links can
/// never form a cycle.
pub struct EventLog {
    store: SqliteStore,
    catalogue: Catalogue,
}

impl EventLog {
    /// Open the log at `path`, creating it if needed, with the kernel catalogue.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, LogError> {
        Ok(Self {
            store: SqliteStore::open(path.as_ref())?,
            catalogue: Catalogue::kernel()?,
        })
    }

    pub fn catalogue(&self) -> &Catalogue {
        &self.catalogue
    }

    /// Validate and append one event. On refusal nothing is written.
    pub fn append(&mut self, new: NewEvent) -> Result<Event, LogError> {
        self.append_at(new, now_ms())
    }

    /// Validate and append one event at `time_ms`, a time the caller just
    /// read from the clock, so that its payload can state a time from it.
    pub fn append_at(&mut self, new: NewEvent, time_ms: i64) -> Result<Event, LogError> {
        self.catalogue
            .validate(&new.event_type, new.schema_version, &new.payload)?;
        if let Some(cause) = new.caused_by
            && !self.store.contains(cause)?
        {
            return Err(LogError::UnknownCause(cause));
        }

        let id = EventId::new();
        let trust = new.actor.trust();
        let actor_json =
            serde_json::to_string(&new.actor).map_err(|e| LogError::Store(e.into()))?;
        let payload_json =
            serde_json::to_string(&new.payload).map_err(|e| LogError::Store(e.into()))?;

        let appended = self.store.append(Unsequenced {
            id,
            time_ms,
            event_type: &new.event_type,
            schema_version: new.schema_version,
            goal: new.goal,
            caused_by: new.caused_by,
            scope: &new.scope,
            actor_json,
            trust,
            payload_json,
        })?;

        Ok(Event {
            id,
            seq: appended.seq,
            time_ms,
            event_type: new.event_type,
            schema_version: new.schema_version,
            goal: new.goal,
            caused_by: new.caused_by,
            scope: new.scope,
            actor: new.actor,
            trust,
            payload: new.payload,
            prev_hash: Some(appended.prev_hash),
            hash: Some(appended.hash),
        })
    }

    /// Check the hash chain from the first event to the last (FR-LOG-6).
    pub fn verify(&self) -> Result<ChainReport, ChainError> {
        self.store.verify()
    }

    /// The last event's sequence number and hash (B-90).
    pub fn head(&self) -> Result<(u64, String), LogError> {
        self.store.head()
    }

    /// The events `id` caused, in order.
    pub fn effects_of(&self, id: EventId) -> Result<Vec<Event>, LogError> {
        self.store.effects_of(id)
    }

    /// The hash of every stored blob.
    pub fn blob_hashes(&self) -> Result<Vec<String>, LogError> {
        self.store.blob_hashes()
    }

    /// Remove these blobs, recording that they expired (D-60). How many
    /// were removed.
    pub fn expire_blobs(&mut self, hashes: &[String]) -> Result<u64, LogError> {
        self.store.expire_blobs(hashes, now_ms())
    }

    /// Whether a blob expired (D-60).
    pub fn blob_expired(&self, hash: &str) -> Result<bool, LogError> {
        self.store.blob_expired(hash)
    }

    pub fn get(&self, id: EventId) -> Result<Option<Event>, LogError> {
        self.store.get(id)
    }

    /// Store a payload by its content hash and return the hash (lowercase hex
    /// SHA-256). The same bytes are stored once (FR-LOG-5).
    pub fn put_blob(&mut self, bytes: &[u8]) -> Result<String, LogError> {
        use sha2::{Digest, Sha256};
        let hash: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.store.put_blob(&hash, bytes)?;
        Ok(hash)
    }

    /// Store a JSON value. Object keys serialize in sorted order, so equal
    /// values always give the same bytes and the same hash.
    pub fn put_json(&mut self, value: &serde_json::Value) -> Result<String, LogError> {
        let bytes = serde_json::to_vec(value).map_err(|e| LogError::Store(e.into()))?;
        self.put_blob(&bytes)
    }

    pub fn get_blob(&self, hash: &str) -> Result<Option<Vec<u8>>, LogError> {
        self.store.get_blob(hash)
    }

    pub fn get_json(&self, hash: &str) -> Result<Option<serde_json::Value>, LogError> {
        self.get_blob(hash)?
            .map(|b| serde_json::from_slice(&b).map_err(|e| LogError::Store(e.into())))
            .transpose()
    }

    /// Up to `limit` events with sequence greater than `after_seq`, in order.
    pub fn read_after(&self, after_seq: u64, limit: usize) -> Result<Vec<Event>, LogError> {
        self.store.read_after(after_seq, limit)
    }

    /// Every event, in order.
    pub fn read_all(&self) -> Result<Vec<Event>, LogError> {
        self.store.read_after(0, usize::MAX)
    }
}

/// A second, read-only view of the log, for readers on other threads (the
/// human channel's event stream). It cannot append: it has no method to, and
/// its connection is opened read-only.
pub struct LogReader {
    store: SqliteStore,
}

impl LogReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, LogError> {
        Ok(Self {
            store: SqliteStore::open_read_only(path.as_ref())?,
        })
    }

    /// Up to `limit` events with sequence greater than `after_seq`, in order.
    pub fn read_after(&self, after_seq: u64, limit: usize) -> Result<Vec<Event>, LogError> {
        self.store.read_after(after_seq, limit)
    }
}

/// Check the hash chain of the log at `path` without opening it for
/// writing (FR-LOG-6).
pub fn verify(path: impl AsRef<Path>) -> Result<ChainReport, ChainError> {
    let store = SqliteStore::open_read_only(path.as_ref()).map_err(|e| ChainError {
        seq: 0,
        reason: format!("the log cannot be opened: {e}"),
    })?;
    store.verify()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
