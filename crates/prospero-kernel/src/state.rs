//! Projections: the current state, derived from the log alone (FR-LOG-7).
//!
//! `State` is a cache. The kernel updates it as it appends, and rebuilds it
//! by replay on every start. Both routes must give the same value, and a test
//! holds them to it. It is also the group's memory: roles remember only what
//! is assembled from here and from the log.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

use crate::log::{Actor, Event, EventId, GoalContext, GoalId};
use crate::policy::DEFAULT_THRESHOLD;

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
    /// Events already followed by a `role.invoked` or a `goal.failed`.
    pub consumed: BTreeSet<EventId>,
    /// Role invocations per goal, retries included.
    pub goal_invocations: BTreeMap<GoalId, u32>,
    /// Actions, by their `action.proposed` event.
    pub actions: BTreeMap<EventId, ActionState>,
    /// Every event of an action's chain, mapped to its `action.proposed`.
    pub action_of: BTreeMap<EventId, EventId>,
    /// Questions roles asked the human, by their `escalation.raised` event.
    pub questions: BTreeMap<EventId, QuestionState>,
    /// Actions and questions per goal, in log order.
    pub steps: BTreeMap<GoalId, Vec<EventId>>,
    /// Policy values a human set: (scope, key) -> value.
    pub policy: BTreeMap<(String, String), Value>,
    /// The reason the kill switch was engaged, while it is.
    pub kill_switch: Option<String>,
    /// Registered tools and their adapter's version.
    pub tools: BTreeMap<String, String>,
    /// Model usage per root goal.
    pub usage: BTreeMap<GoalId, Usage>,
    pub last_seq: u64,
}

/// One action, from proposal to outcome. Each field is the event that set it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ActionState {
    pub invocation: EventId,
    pub role: String,
    pub goal: Option<GoalContext>,
    pub tool: String,
    pub arguments: Value,
    pub classified: Option<(EventId, u8, String)>,
    pub escalated: Option<EventId>,
    /// The human's answer to the escalation.
    pub answered: Option<(EventId, String)>,
    /// Approved, and by whom (`policy` or `human`).
    pub approved: Option<(EventId, String)>,
    /// Rejected: by whom and why.
    pub rejected: Option<(EventId, String, String)>,
    pub executed: Option<EventId>,
    /// The observation and the hash of its content.
    pub observation: Option<(EventId, String)>,
    pub failed: Option<(EventId, String)>,
}

impl ActionState {
    /// Run, failed or rejected: nothing more will happen to it.
    pub fn finished(&self) -> bool {
        self.observation.is_some() || self.failed.is_some() || self.rejected.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestionState {
    pub invocation: EventId,
    pub role: String,
    pub goal: Option<GoalContext>,
    pub text: String,
    pub options: Vec<String>,
    pub answered: Option<(EventId, String)>,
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
                self.consumed.insert(cause);
                if let Some(g) = e.goal {
                    *self.goal_invocations.entry(g.goal_id).or_default() += 1;
                }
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
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                    if self.rejections.contains_key(&c) {
                        self.handled_rejections.insert(c);
                    }
                }
                self.set_goal_status(
                    e.goal,
                    GoalStatus::Failed {
                        reason: text("reason"),
                    },
                    true,
                );
            }
            "action.proposed" => {
                let Some(inv_id) = e.caused_by else { return };
                let Some(inv) = self.invocations.get_mut(&inv_id) else {
                    return;
                };
                inv.outcome = Some(Outcome::Accepted { event: e.id });
                let role = inv.role.clone();
                self.actions.insert(
                    e.id,
                    ActionState {
                        invocation: inv_id,
                        role,
                        goal: e.goal,
                        tool: text("tool"),
                        arguments: p["arguments"].clone(),
                        classified: None,
                        escalated: None,
                        answered: None,
                        approved: None,
                        rejected: None,
                        executed: None,
                        observation: None,
                        failed: None,
                    },
                );
                self.action_of.insert(e.id, e.id);
                if let Some(g) = e.goal {
                    self.steps.entry(g.goal_id).or_default().push(e.id);
                }
            }
            "escalation.raised" if matches!(e.actor, Actor::Role { .. }) => {
                let Some(inv_id) = e.caused_by else { return };
                let Some(inv) = self.invocations.get_mut(&inv_id) else {
                    return;
                };
                inv.outcome = Some(Outcome::Accepted { event: e.id });
                let role = inv.role.clone();
                let options = p["options"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|o| o.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                self.questions.insert(
                    e.id,
                    QuestionState {
                        invocation: inv_id,
                        role,
                        goal: e.goal,
                        text: text("question"),
                        options,
                        answered: None,
                    },
                );
                if let Some(g) = e.goal {
                    self.steps.entry(g.goal_id).or_default().push(e.id);
                }
            }
            "escalation.answered" => {
                let Some(c) = e.caused_by else { return };
                if let Some(q) = self.questions.get_mut(&c) {
                    q.answered = Some((e.id, text("answer")));
                } else if let Some(a) = self.action_mut(c, e.id) {
                    a.answered = Some((e.id, text("answer")));
                }
            }
            "action.classified"
            | "action.approved"
            | "action.rejected"
            | "action.escalated"
            | "action.executed"
            | "action.failed"
            | "observation.recorded" => {
                let Some(c) = e.caused_by else { return };
                let id = e.id;
                let Some(a) = self.action_mut(c, id) else {
                    return;
                };
                match e.event_type.as_str() {
                    "action.classified" => {
                        a.classified =
                            Some((id, p["class"].as_u64().unwrap_or(3) as u8, text("basis")))
                    }
                    "action.approved" => a.approved = Some((id, text("by"))),
                    "action.rejected" => a.rejected = Some((id, text("by"), text("reason"))),
                    "action.escalated" => a.escalated = Some(id),
                    "action.executed" => a.executed = Some(id),
                    "action.failed" => a.failed = Some((id, text("error"))),
                    _ => a.observation = Some((id, text("content"))),
                }
            }
            "policy.changed" => {
                self.policy
                    .insert((e.scope.as_str().to_owned(), text("key")), p["new"].clone());
            }
            "killswitch.engaged" => self.kill_switch = Some(text("reason")),
            "killswitch.released" => self.kill_switch = None,
            "tool.registered" => {
                self.tools.insert(text("name"), text("version"));
            }
            _ => {}
        }
    }

    /// The action whose chain `cause` belongs to; records `id` in that chain.
    fn action_mut(&mut self, cause: EventId, id: EventId) -> Option<&mut ActionState> {
        let action = *self.action_of.get(&cause)?;
        self.action_of.insert(id, action);
        self.actions.get_mut(&action)
    }

    /// The escalation threshold in force for a pack (FR-POL-2).
    pub fn threshold(&self, scope: &str) -> u8 {
        self.policy
            .get(&(scope.to_owned(), "threshold".to_owned()))
            .and_then(Value::as_u64)
            .map_or(DEFAULT_THRESHOLD, |v| v as u8)
    }

    /// Escalations waiting for the human: `action.escalated` and
    /// `escalation.raised` events with no answer yet, in log order.
    pub fn pending_escalations(&self) -> Vec<EventId> {
        let mut out: Vec<EventId> = self
            .actions
            .values()
            .filter(|a| a.answered.is_none() && a.rejected.is_none())
            .filter_map(|a| a.escalated)
            .chain(
                self.questions
                    .iter()
                    .filter(|(_, q)| q.answered.is_none())
                    .map(|(id, _)| *id),
            )
            .collect();
        // UUIDv7 sorts by creation time.
        out.sort();
        out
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
