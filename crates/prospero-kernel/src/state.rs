//! Projections: the current state, derived from the log alone (FR-LOG-7).
//!
//! `State` is a cache. The kernel updates it as it appends, and rebuilds it
//! by replay on every start. Both routes must give the same value, and a test
//! holds them to it. It is also the group's memory: roles remember only what
//! is assembled from here and from the log.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::log::{Event, EventId, GoalContext, GoalId};

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct State {
    pub goals: BTreeMap<GoalId, GoalState>,
    /// Role invocations, by their `role.invoked` event.
    pub invocations: BTreeMap<EventId, Invocation>,
    /// `role.output_rejected` events, mapped to the invocation they rejected.
    pub rejections: BTreeMap<EventId, EventId>,
    /// (trigger event, role) pairs that have had a first invocation.
    pub started: BTreeSet<(EventId, String)>,
    /// Rejections already followed by a retry or a failure.
    pub handled_rejections: BTreeSet<EventId>,
    /// Model usage per root goal.
    pub usage: BTreeMap<GoalId, Usage>,
    pub last_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalState {
    pub description: String,
    pub status: GoalStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GoalStatus {
    Submitted,
    Working,
    Produced { work: EventId },
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Invocation {
    pub role: String,
    pub attempt: u32,
    /// The event that caused this `role.invoked`: the trigger, or the
    /// rejection of the previous attempt.
    pub cause: EventId,
    /// The event that first woke the role.
    pub trigger: EventId,
    pub goal: Option<GoalContext>,
    pub model_calls: Vec<ModelCallRecord>,
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelCallRecord {
    pub event: EventId,
    pub request: String,
    pub response: String,
    pub model_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Accepted {
        event: EventId,
    },
    Rejected {
        event: EventId,
        reasons: Vec<String>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Usage {
    pub model_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

impl State {
    /// Rebuild from events in log order.
    pub fn replay<'a>(events: impl IntoIterator<Item = &'a Event>) -> Self {
        let mut s = State::default();
        for e in events {
            s.apply(e);
        }
        s
    }

    /// Fold one event in. Every field above changes only here.
    pub fn apply(&mut self, e: &Event) {
        self.last_seq = e.seq;
        let p = &e.payload;
        let text = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
        match e.event_type.as_str() {
            "goal.submitted" => {
                if let Some(g) = e.goal {
                    self.goals.insert(
                        g.goal_id,
                        GoalState {
                            description: text("description"),
                            status: GoalStatus::Submitted,
                        },
                    );
                }
            }
            "role.invoked" => {
                let Some(cause) = e.caused_by else { return };
                let role = text("role");
                let attempt = p["attempt"].as_u64().unwrap_or(1) as u32;
                let trigger = match self.rejections.get(&cause) {
                    Some(prev) => {
                        self.handled_rejections.insert(cause);
                        self.invocations.get(prev).map_or(cause, |i| i.trigger)
                    }
                    None => cause,
                };
                if attempt == 1 {
                    self.started.insert((trigger, role.clone()));
                }
                self.invocations.insert(
                    e.id,
                    Invocation {
                        role,
                        attempt,
                        cause,
                        trigger,
                        goal: e.goal,
                        model_calls: Vec::new(),
                        outcome: None,
                    },
                );
                self.set_goal_status(e.goal, GoalStatus::Working, false);
            }
            "model.called" => {
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.model_calls.push(ModelCallRecord {
                        event: e.id,
                        request: text("request"),
                        response: text("response"),
                        model_version: text("model_version"),
                    });
                }
                if let Some(g) = e.goal {
                    let u = self.usage.entry(g.root_goal_id).or_default();
                    u.model_calls += 1;
                    u.input_tokens += p["input_tokens"].as_u64().unwrap_or(0);
                    u.output_tokens += p["output_tokens"].as_u64().unwrap_or(0);
                    u.cost_micros += p["cost_micros"].as_u64().unwrap_or(0);
                }
            }
            "work.produced" => {
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                self.set_goal_status(e.goal, GoalStatus::Produced { work: e.id }, true);
            }
            "role.output_rejected" => {
                if let Some(c) = e.caused_by
                    && let Some(inv) = self.invocations.get_mut(&c)
                {
                    let reasons = p["reasons"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|r| r.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    inv.outcome = Some(Outcome::Rejected {
                        event: e.id,
                        reasons,
                    });
                    self.rejections.insert(e.id, c);
                }
            }
            "goal.failed" => {
                if let Some(c) = e.caused_by
                    && self.rejections.contains_key(&c)
                {
                    self.handled_rejections.insert(c);
                }
                self.set_goal_status(
                    e.goal,
                    GoalStatus::Failed {
                        reason: text("reason"),
                    },
                    true,
                );
            }
            _ => {}
        }
    }

    /// `force` lets a terminal status replace any earlier one; otherwise a
    /// status only moves forward from `Submitted`.
    fn set_goal_status(&mut self, goal: Option<GoalContext>, status: GoalStatus, force: bool) {
        if let Some(g) = goal
            && let Some(state) = self.goals.get_mut(&g.goal_id)
            && (force || state.status == GoalStatus::Submitted)
        {
            state.status = status;
        }
    }

    /// Reasons each earlier attempt of this invocation was rejected, oldest first.
    pub fn previous_rejections(&self, invocation: EventId) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        let mut current = self.invocations.get(&invocation);
        while let Some(inv) = current {
            let Some(prev) = self.rejections.get(&inv.cause) else {
                break;
            };
            let prev_inv = self.invocations.get(prev);
            if let Some(Outcome::Rejected { reasons, .. }) =
                prev_inv.and_then(|i| i.outcome.as_ref())
            {
                out.push(reasons.clone());
            }
            current = prev_inv;
        }
        out.reverse();
        out
    }
}
