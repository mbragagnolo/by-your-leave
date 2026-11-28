//! The event envelope (`ARCHITECTURE.md` section 5.1).
//!
//! The envelope is the hardest decision to change, because the log cannot be
//! rewritten. Payloads evolve through versioned schemas; the envelope does not.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

use super::error::LogError;

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// A new time-ordered (UUIDv7) identifier.
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }
    };
}

id_type!(
    /// Unique identifier of an event.
    EventId
);
id_type!(
    /// Identifier of a goal or sub-goal.
    GoalId
);
id_type!(
    /// Identifier of a task within a goal.
    TaskId
);

/// The pack under which an event occurred, or the kernel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Scope {
    Kernel,
    Pack(String),
}

impl Scope {
    const KERNEL: &'static str = "kernel";

    /// A pack scope. The name `kernel` is reserved.
    pub fn pack(name: impl Into<String>) -> Result<Self, LogError> {
        let name = name.into();
        if name.is_empty() || name == Self::KERNEL {
            return Err(LogError::InvalidScope(name));
        }
        Ok(Scope::Pack(name))
    }

    pub fn as_str(&self) -> &str {
        match self {
            Scope::Kernel => Self::KERNEL,
            Scope::Pack(name) => name,
        }
    }
}

impl From<Scope> for String {
    fn from(s: Scope) -> String {
        s.as_str().to_owned()
    }
}

impl TryFrom<String> for Scope {
    type Error = LogError;
    fn try_from(s: String) -> Result<Self, LogError> {
        if s == Scope::KERNEL {
            Ok(Scope::Kernel)
        } else {
            Scope::pack(s)
        }
    }
}

/// A skill and the version of it that was in a role's context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillVersion {
    pub name: String,
    pub version: String,
}

/// Who produced an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    Human,
    Orchestrator,
    Kernel,
    Role {
        name: String,
        model: String,
        model_version: String,
        skills: Vec<SkillVersion>,
    },
    Tool {
        name: String,
    },
    /// A model client on the client channel, such as a chat (D-56). A
    /// goal-setter with the orchestrator's authority (FR-AUTH-10): never the
    /// human's.
    Client {
        name: String,
    },
}

impl Actor {
    /// Trust follows from who produced the event and is never supplied by the
    /// caller, so nothing can label its own output as authoritative (D-14).
    /// A model client's goals are a goal-setter's, like the orchestrator's.
    pub fn trust(&self) -> Trust {
        match self {
            Actor::Human | Actor::Orchestrator | Actor::Kernel | Actor::Client { .. } => {
                Trust::Authoritative
            }
            Actor::Role { .. } => Trust::Proposal,
            Actor::Tool { .. } => Trust::Observation,
        }
    }
}

/// How much authority an event carries (D-14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// From the goal-setter, the human or the kernel.
    Authoritative,
    /// An accepted role output.
    Proposal,
    /// From the environment. Untrusted data.
    Observation,
}

impl Trust {
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::Authoritative => "authoritative",
            Trust::Proposal => "proposal",
            Trust::Observation => "observation",
        }
    }
}

impl FromStr for Trust {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "authoritative" => Ok(Trust::Authoritative),
            "proposal" => Ok(Trust::Proposal),
            "observation" => Ok(Trust::Observation),
            other => Err(format!("unknown trust `{other}`")),
        }
    }
}

/// Where an event sits in the goal tree. A goal always has a root goal, and a
/// task always belongs to a goal; the type makes any other shape unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalContext {
    pub root_goal_id: GoalId,
    pub goal_id: GoalId,
    pub task_id: Option<TaskId>,
}

impl GoalContext {
    /// The line of work an event belongs to: its task, or its goal when it
    /// is in no task. History, retries and checks are counted per thread.
    pub fn thread(&self) -> Uuid {
        match self.task_id {
            Some(t) => t.0,
            None => self.goal_id.0,
        }
    }
}

/// An event as submitted for appending. The log assigns the identifier,
/// sequence, time, trust and previous hash.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub event_type: String,
    pub schema_version: u32,
    pub goal: Option<GoalContext>,
    pub caused_by: Option<EventId>,
    pub scope: Scope,
    pub actor: Actor,
    pub payload: Value,
}

impl NewEvent {
    /// A new event at schema version 1, with no goal and no cause.
    pub fn new(event_type: impl Into<String>, scope: Scope, actor: Actor, payload: Value) -> Self {
        Self {
            event_type: event_type.into(),
            schema_version: 1,
            goal: None,
            caused_by: None,
            scope,
            actor,
            payload,
        }
    }

    pub fn schema_version(mut self, version: u32) -> Self {
        self.schema_version = version;
        self
    }

    pub fn caused_by(mut self, cause: EventId) -> Self {
        self.caused_by = Some(cause);
        self
    }

    pub fn in_goal(mut self, root_goal_id: GoalId, goal_id: GoalId) -> Self {
        self.goal = Some(GoalContext {
            root_goal_id,
            goal_id,
            task_id: None,
        });
        self
    }

    pub fn in_task(mut self, root_goal_id: GoalId, goal_id: GoalId, task_id: TaskId) -> Self {
        self.goal = Some(GoalContext {
            root_goal_id,
            goal_id,
            task_id: Some(task_id),
        });
        self
    }
}

/// An event as stored in the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    /// Position in the log, strictly increasing.
    pub seq: u64,
    /// When the kernel appended it, in milliseconds since the Unix epoch.
    pub time_ms: i64,
    pub event_type: String,
    pub schema_version: u32,
    pub goal: Option<GoalContext>,
    pub caused_by: Option<EventId>,
    pub scope: Scope,
    pub actor: Actor,
    pub trust: Trust,
    pub payload: Value,
    /// Hash of the previous event (FR-LOG-6). `None` only for events written
    /// before M8.
    pub prev_hash: Option<String>,
    /// Hash of this event's content and `prev_hash`. `None` only for events
    /// written before M8.
    #[serde(default)]
    pub hash: Option<String>,
}
