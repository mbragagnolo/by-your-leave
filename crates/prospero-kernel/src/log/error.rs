use super::envelope::EventId;

/// Why the log refused an append or could not be read.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("unknown event type `{event_type}` version {version}")]
    UnknownType { event_type: String, version: u32 },

    #[error("payload of `{event_type}` v{version} does not match its schema: {}", errors.join("; "))]
    InvalidPayload {
        event_type: String,
        version: u32,
        errors: Vec<String>,
    },

    #[error("`caused_by` names event {0}, which is not in the log")]
    UnknownCause(EventId),

    #[error("invalid scope `{0}`: a pack name must be non-empty and must not be `kernel`")]
    InvalidScope(String),

    #[error("schema for `{event_type}` v{version} is not a valid JSON Schema: {reason}")]
    BadSchema {
        event_type: String,
        version: u32,
        reason: String,
    },

    #[error(
        "log store was written by a newer format ({found}); this build reads up to {supported}"
    )]
    UnsupportedStoreFormat { found: i64, supported: i64 },

    #[error("stored event at sequence {seq} cannot be read: {reason}")]
    Corrupt { seq: i64, reason: String },

    #[error("log store error: {0}")]
    Store(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl From<rusqlite::Error> for LogError {
    fn from(e: rusqlite::Error) -> Self {
        LogError::Store(Box::new(e))
    }
}
