//! The human channel (D-32): every operation a human front end can ask of the
//! kernel. A front end (the command line now, a dashboard or web page later)
//! writes one `HumanRequestLine` per line and reads one `HumanResponse` per
//! line; `subscribe` answers with a stream of `event` lines instead.
//!
//! The kernel appends every human event itself. A front end never touches the
//! log.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanRequestLine {
    pub protocol: u32,
    pub request: HumanRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HumanRequest {
    SubmitGoal {
        description: String,
        /// The project the goal applies to (D-40).
        #[serde(default)]
        project: Option<String>,
        /// Run the goal against simulators (FR-ACT-9).
        #[serde(default)]
        simulate: bool,
    },
    /// Undo an executed action through its tool, within its undo window
    /// (FR-ACT-8). `action` is its `action.proposed` event.
    Undo {
        action: String,
    },
    /// Goals, waiting escalations, policy and the kill switch.
    Status,
    /// Every escalation waiting for an answer, with the raw events behind it.
    Escalations,
    /// Answer an escalation. For an action: `approve` or `reject`. For a
    /// question: any text.
    Answer {
        escalation: String,
        answer: String,
        note: Option<String>,
    },
    Policy,
    SetPolicy {
        key: String,
        value: Value,
    },
    EngageKillSwitch {
        reason: String,
    },
    ReleaseKillSwitch {
        reason: String,
    },
    /// Every event of one goal, raw, in log order.
    GoalEvents {
        goal: String,
    },
    /// Every event after `after_seq`, then each new one as it is appended.
    Subscribe {
        after_seq: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HumanResponse {
    Ok { result: Value },
    Error { message: String },
    Event { event: Value },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusView {
    pub goals: Vec<GoalView>,
    pub escalations: Vec<EscalationView>,
    pub policy: PolicyView,
    /// The reason it was engaged, while it is engaged.
    pub kill_switch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalView {
    pub id: String,
    pub description: String,
    /// `submitted`, `working`, `produced`, `completed` or `failed`.
    pub status: String,
    pub detail: Option<String>,
}

/// One decision waiting for the human, with what it rests on (FR-HUM-1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EscalationView {
    /// The event to answer: `action.escalated` or `escalation.raised`.
    pub id: String,
    /// `action`, `question` (from a role) or `review` (work that failed its
    /// checks, D-36).
    pub kind: String,
    pub goal: Option<String>,
    pub role: String,
    pub question: String,
    pub options: Vec<String>,
    pub tool: Option<String>,
    pub arguments: Option<Value>,
    pub class: Option<u8>,
    pub basis: Option<String>,
    /// The raw events from the goal to this escalation, oldest first.
    pub events: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyView {
    pub pack: String,
    /// Actions of this class and above wait for the human.
    pub threshold: u8,
    /// Per root goal: model spend in millionths of a US dollar, model calls,
    /// and actions (D-35).
    pub budget_spend_micros: u64,
    pub budget_model_calls: u64,
    pub budget_actions: u64,
}
