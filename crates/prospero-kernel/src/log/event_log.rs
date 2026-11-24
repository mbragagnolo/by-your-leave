use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::catalogue::Catalogue;
use super::envelope::{Event, EventId, NewEvent};
use super::error::LogError;
use super::sqlite::{SqliteStore, Unsequenced};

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
        self.catalogue
            .validate(&new.event_type, new.schema_version, &new.payload)?;
        if let Some(cause) = new.caused_by
            && !self.store.contains(cause)?
        {
            return Err(LogError::UnknownCause(cause));
        }

        let id = EventId::new();
        let time_ms = now_ms();
        let trust = new.actor.trust();
        let actor_json =
            serde_json::to_string(&new.actor).map_err(|e| LogError::Store(e.into()))?;
        let payload_json =
            serde_json::to_string(&new.payload).map_err(|e| LogError::Store(e.into()))?;

        let seq = self.store.append(Unsequenced {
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
            prev_hash: None,
        })?;

        Ok(Event {
            id,
            seq,
            time_ms,
            event_type: new.event_type,
            schema_version: new.schema_version,
            goal: new.goal,
            caused_by: new.caused_by,
            scope: new.scope,
            actor: new.actor,
            trust,
            payload: new.payload,
            prev_hash: None,
        })
    }

    pub fn get(&self, id: EventId) -> Result<Option<Event>, LogError> {
        self.store.get(id)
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
