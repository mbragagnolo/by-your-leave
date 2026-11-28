//! The event log: the only source of truth (D-2).
//!
//! The log is append-only (FR-LOG-1). Every event carries the common envelope
//! (FR-LOG-3) and records its cause (FR-LOG-4). Nothing in this module can
//! update or delete an event, and the store refuses to do so even when asked
//! directly.

mod catalogue;
mod envelope;
mod error;
mod event_log;
mod sqlite;
mod tree;

pub use catalogue::Catalogue;
pub use envelope::{
    Actor, Event, EventId, GoalContext, GoalId, NewEvent, Scope, SkillVersion, TaskId, Trust,
};
pub use error::LogError;
pub use event_log::{EventLog, LogReader, verify};
pub use sqlite::{ChainError, ChainReport, GENESIS};
pub use tree::CausalTree;
