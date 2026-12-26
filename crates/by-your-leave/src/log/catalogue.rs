//! The kernel event catalogue (`ARCHITECTURE.md` section 5.2) and its payload
//! schemas (P-4: JSON Schema, draft 2020-12).
//!
//! Each schema lives in `schemas/kernel/<type>/<version>.json` and is compiled
//! into the kernel, so validation never reads a file or the network.

use jsonschema::{Draft, Validator};
use serde_json::Value;
use std::collections::BTreeMap;

use super::error::LogError;

macro_rules! kernel_schemas {
    ($( ($ty:literal, $v:literal) ),* $(,)?) => {
        &[ $( ($ty, $v, include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"), "/schemas/kernel/", $ty, "/", $v, ".json"
        ))) ),* ]
    };
}

/// Every kernel event type and schema version, with its schema text.
pub(crate) const KERNEL_SCHEMAS: &[(&str, u32, &str)] = kernel_schemas![
    // Goals
    ("goal.submitted", 1),
    ("goal.submitted", 2),
    ("goal.submitted", 3),
    ("goal.submitted", 4),
    ("goal.submitted", 5),
    ("goal.submitted", 6),
    ("goal.submitted", 7),
    ("goal.submitted", 8),
    ("goal.submitted", 9),
    ("goal.submitted", 10),
    ("goal.submitted", 11),
    ("goal.completed", 1),
    ("goal.failed", 1),
    ("goal.cancelled", 1),
    ("goal.closed", 1),
    ("goal.reopened", 1),
    // Planning
    ("plan.created", 1),
    ("task.assigned", 1),
    ("task.completed", 1),
    ("task.failed", 1),
    ("task.reopened", 1),
    ("task.blocked", 1),
    ("task.resumed", 1),
    ("task.resumed", 2),
    ("task.resumed", 3),
    ("task.timed_out", 1),
    ("goals.routed", 1),
    ("goals.routed", 2),
    // Roles
    ("role.invoked", 1),
    ("role.output_rejected", 1),
    ("role.started", 1),
    ("skill.loaded", 1),
    ("result.loaded", 1),
    ("model.called", 1),
    ("model.called", 2),
    // Work
    ("work.produced", 1),
    ("check.passed", 1),
    ("check.failed", 1),
    // Actions
    ("action.proposed", 1),
    ("action.proposed", 2),
    ("action.classified", 1),
    ("action.classified", 2),
    ("action.approved", 1),
    ("action.approved", 2),
    ("action.rejected", 1),
    ("action.escalated", 1),
    ("action.executed", 1),
    ("action.executed", 2),
    ("action.failed", 1),
    ("action.failed", 2),
    ("action.undone", 1),
    ("action.undone", 2),
    ("action.undone", 3),
    ("project.synced", 1),
    ("tool_sandbox.changed", 1),
    ("tool_sandbox.changed", 2),
    ("commit_identity.changed", 1),
    ("observation.recorded", 1),
    // Sampled review (FR-POL-8)
    ("review.sampled", 1),
    ("sample.reviewed", 1),
    // Human
    ("escalation.raised", 1),
    ("escalation.raised", 2),
    ("escalation.raised", 3),
    ("escalation.raised", 4),
    ("escalation.raised", 5),
    ("escalation.raised", 6),
    ("escalation.answered", 1),
    ("escalation.answered", 2),
    ("policy.changed", 1),
    ("policy.changed", 2),
    ("policy.changed", 3),
    ("killswitch.engaged", 1),
    ("killswitch.released", 1),
    ("killswitch.released", 2),
    // Owner devices and signatures (chat stage B, D-64 to D-67)
    ("device.enrolled", 1),
    ("device.revoked", 1),
    ("authority.refused", 1),
    // Phones paired with the dashboard (D-104)
    ("phone.paired", 1),
    ("phone.claimed", 1),
    ("phone.unpaired", 1),
    // Model clients (D-56)
    ("client.refused", 1),
    // The chatbot (D-90, D-100)
    ("chat.said", 1),
    ("chat.replied", 1),
    ("chat.handled", 1),
    ("chat.goal_finished", 1),
    ("chat.refused", 1),
    ("chat.failed", 1),
    // Learning
    ("knowledge.proposed", 1),
    ("knowledge.proposed", 2),
    ("knowledge.accepted", 1),
    ("knowledge.accepted", 2),
    ("knowledge.accepted", 3),
    ("knowledge.rejected", 1),
    ("knowledge.rejected", 2),
    ("knowledge.reverted", 1),
    ("knowledge.reverted", 2),
    // Audit (FR-AUD-2, D-60)
    ("replay.finished", 1),
    ("retention.applied", 1),
    // Time
    ("timer.set", 1),
    ("timer.fired", 1),
    // Setup
    ("pack.loaded", 1),
    ("pack.loaded", 2),
    ("pack.loaded", 3),
    ("pack.removed", 1),
    ("pack.removed", 2),
    ("tool.registered", 1),
    ("tool.registered", 2),
    ("model_adapter.registered", 1),
    ("model_adapter.registered", 2),
    ("skill.registered", 1),
    ("config.warning", 1),
];

/// The known event types and a compiled validator for each schema version.
pub struct Catalogue {
    validators: BTreeMap<(String, u32), Validator>,
}

impl Catalogue {
    /// The kernel catalogue. Fails only if a bundled schema is broken.
    pub fn kernel() -> Result<Self, LogError> {
        let mut validators = BTreeMap::new();
        for &(event_type, version, text) in KERNEL_SCHEMAS {
            let bad = |reason: String| LogError::BadSchema {
                event_type: event_type.to_owned(),
                version,
                reason,
            };
            let schema: Value = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
            let validator = jsonschema::options()
                .with_draft(Draft::Draft202012)
                .should_validate_formats(true)
                .build(&schema)
                .map_err(|e| bad(e.to_string()))?;
            validators.insert((event_type.to_owned(), version), validator);
        }
        Ok(Self { validators })
    }

    /// Every (type, schema version) pair in the catalogue.
    pub fn types(&self) -> impl Iterator<Item = (&str, u32)> {
        self.validators.keys().map(|(t, v)| (t.as_str(), *v))
    }

    pub fn contains(&self, event_type: &str, version: u32) -> bool {
        self.validators
            .contains_key(&(event_type.to_owned(), version))
    }

    /// Check a payload against the schema for its type and version.
    pub fn validate(
        &self,
        event_type: &str,
        version: u32,
        payload: &Value,
    ) -> Result<(), LogError> {
        let validator = self
            .validators
            .get(&(event_type.to_owned(), version))
            .ok_or_else(|| LogError::UnknownType {
                event_type: event_type.to_owned(),
                version,
            })?;
        let errors: Vec<String> = validator
            .iter_errors(payload)
            .map(|e| format!("{}: {}", e.instance_path(), e))
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(LogError::InvalidPayload {
                event_type: event_type.to_owned(),
                version,
                errors,
            })
        }
    }
}
