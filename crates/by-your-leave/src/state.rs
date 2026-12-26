//! Projections: the current state, derived from the log alone (FR-LOG-7).
//!
//! `State` is a cache. The kernel updates it as it appends, and rebuilds it
//! by replay on every start. Both routes must give the same value, and a test
//! holds them to it. It is also the group's memory: roles remember only what
//! is assembled from here and from the log.

use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use crate::log::{Actor, Event, EventId, GoalContext, GoalId, Scope, TaskId};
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
    /// Events that raised a question about a need the orchestrator could
    /// not route (D-112): its failure, or its routing to no goals.
    pub need_asked: BTreeSet<EventId>,
    /// Role invocations per thread (`GoalContext::thread`), retries included.
    pub thread_invocations: BTreeMap<Uuid, u32>,
    /// Actions, by their `action.proposed` event.
    pub actions: BTreeMap<EventId, ActionState>,
    /// Every event of an action's chain, mapped to its `action.proposed`.
    pub action_of: BTreeMap<EventId, EventId>,
    /// Questions roles asked the human, by their `escalation.raised` event.
    pub questions: BTreeMap<EventId, QuestionState>,
    /// Work reviews the kernel passed to the human after repeated failed
    /// checks (D-36), by their `escalation.raised` event.
    pub reviews: BTreeMap<EventId, ReviewState>,
    /// Actions, questions, work and checks per thread, in log order.
    pub steps: BTreeMap<Uuid, Vec<EventId>>,
    /// Per thread, the steps seen (tool, arguments and observation) and
    /// how many in a row have repeated an earlier one (D-122).
    pub repeats: BTreeMap<Uuid, Repeats>,
    /// Work products, by their `work.produced` event: the role and output hash.
    pub works: BTreeMap<EventId, (String, String)>,
    /// The latest work per thread.
    pub latest_work: BTreeMap<Uuid, EventId>,
    /// The latest work anywhere in a goal, its tasks included.
    pub last_work: BTreeMap<GoalId, EventId>,
    /// Checker verdicts, by their `check.passed` / `check.failed` event.
    pub checks: BTreeMap<EventId, CheckState>,
    /// Failed checks per thread.
    pub failed_checks: BTreeMap<Uuid, u32>,
    /// A goal's plan (D-43): its `plan.created` and its tasks in plan order.
    pub plans: BTreeMap<GoalId, (EventId, Vec<TaskId>)>,
    pub tasks: BTreeMap<TaskId, TaskState>,
    /// Timers, by their `timer.set` event.
    pub timers: BTreeMap<EventId, TimerState>,
    /// Configuration warnings already logged.
    pub warnings: BTreeSet<String>,
    /// The commit identity the log last recorded (D-74); `None`: the default.
    pub commit_identity: Option<crate::config::CommitIdentity>,
    /// Policy values a human set: (scope, key) -> value.
    pub policy: BTreeMap<(String, String), Value>,
    /// The reason the kill switch was engaged, while it is.
    pub kill_switch: Option<String>,
    /// The `killswitch.engaged` event, while it is engaged.
    pub kill_switch_event: Option<EventId>,
    /// Owner devices, by name (D-64), revoked ones too.
    pub devices: BTreeMap<String, DeviceState>,
    /// Phones paired with the dashboard (D-104), removed ones too, in the
    /// order they were paired.
    pub phones: Vec<PhoneState>,
    /// Registered tools and their adapter's version.
    pub tools: BTreeMap<String, String>,
    /// Registered tools and their adapter's declared network (D-77);
    /// `None`: not declared.
    pub tool_networks: BTreeMap<String, Option<Vec<String>>>,
    /// Model adapters the log recorded, and their declared network (D-77).
    pub model_adapters: BTreeMap<String, Option<Vec<String>>>,
    /// Registered skills and their version.
    pub skills: BTreeMap<String, String>,
    /// The pack loaded in each scope: its version and default limits.
    pub packs: BTreeMap<String, (String, BTreeMap<String, Value>)>,
    /// The loaded packs the log last recorded as sensitive (D-108).
    pub sensitive_packs: BTreeSet<String>,
    /// Model usage per root goal.
    pub usage: BTreeMap<GoalId, Usage>,
    /// What the orchestrator itself used per root goal (D-116): its budget
    /// counts this, not the whole root goal's use.
    pub orchestrator_usage: BTreeMap<GoalId, Usage>,
    /// What each tool's approved actions add up to, per root goal (D-42).
    pub amounts: BTreeMap<(GoalId, String), u64>,
    /// When each tool's actions were approved, per root goal (rate limits).
    pub approvals: BTreeMap<(GoalId, String), Vec<i64>>,
    /// Skills loaded per thread and role, in order: their `skill.loaded`.
    pub skills_loaded: BTreeMap<(Uuid, String), Vec<EventId>>,
    /// Earlier goals' results loaded into a line of work (D-81, D-86), by
    /// their `result.loaded`: the handle asked for and the goal it names.
    /// Each is also a step of its thread.
    pub results_loaded: BTreeMap<EventId, (String, GoalId)>,
    /// Needs (D-48), by their `task.blocked`.
    pub needs: BTreeMap<EventId, NeedState>,
    /// The orchestrator's routings (D-46), by their `goals.routed`.
    pub routings: BTreeMap<EventId, Routing>,
    /// The routing each goal the orchestrator submitted belongs to.
    pub routed_goal: BTreeMap<GoalId, EventId>,
    /// Use per scope and UTC day (D-47), and per day under `kernel` for
    /// every scope together.
    pub day_usage: BTreeMap<(String, i64), crate::policy::Used>,
    /// The model client whose goal each root goal is (D-56).
    pub root_clients: BTreeMap<GoalId, String>,
    /// When each model client submitted its goals.
    pub client_goals: BTreeMap<String, Vec<i64>>,
    /// Each invocation's latest input (FR-AUD-1): the hash its `role.started`
    /// gives.
    pub inputs: BTreeMap<EventId, String>,
    /// Actions sampled for review (FR-POL-8), by their `review.sampled`.
    pub samples: BTreeMap<EventId, SampleState>,
    /// The `action.proposed` of every sampled action.
    pub sampled_actions: BTreeSet<EventId>,
    /// Knowledge updates (FR-LRN-1), by their `knowledge.proposed`.
    pub proposals: BTreeMap<EventId, ProposalState>,
    /// The accepted updates of each skill not reverted, oldest first, by
    /// their `knowledge.proposed`.
    pub accepted: BTreeMap<String, Vec<EventId>>,
    /// Each `knowledge.accepted`, mapped to its proposal.
    pub acceptances: BTreeMap<EventId, EventId>,
    /// Failed checks a learning goal has been given (FR-LRN-1).
    pub learned_from: BTreeSet<EventId>,
    /// Learning goals, with what each was given: the `learn` of its
    /// `goal.submitted`.
    pub learning: BTreeMap<GoalId, Value>,
    /// Root goals opened to stay open (D-80), by their ID.
    pub open_roots: BTreeMap<GoalId, OpenRoot>,
    /// Each open root's own budgets, where the human set them: (root, key)
    /// -> value. Unset, the installation's default applies.
    pub root_policy: BTreeMap<(GoalId, String), Value>,
    /// Each change of a sample rate (D-61): when, for which scope, whether
    /// the human set it (or the pack loaded it), and the value. An action is
    /// sampled at the rate in force when it was approved.
    pub sample_rates: Vec<(u64, String, bool, Value)>,
    /// The conversation with the chatbot (D-90): every `chat.*` event, in
    /// log order, with its `seq`.
    pub chat: Vec<(u64, EventId)>,
    /// When each chatbot turn started: its first `role.invoked`.
    pub chat_turns: Vec<i64>,
    /// Events the kernel did not start a chatbot turn on (`chat.refused`).
    pub chat_refused: BTreeSet<EventId>,
    /// Goals whose end the chatbot has been told of (D-100).
    pub chat_told: BTreeSet<GoalId>,
    /// `chat.replied` events whose requests have run (`chat.handled`).
    pub chat_handled: BTreeSet<EventId>,
    pub last_seq: u64,
}

/// A sampled action (FR-POL-8).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SampleState {
    /// Its `action.proposed`.
    pub action: EventId,
    pub goal: Option<GoalContext>,
    pub rate: f64,
    /// `sample.reviewed`, with the verdict and note.
    pub reviewed: Option<(EventId, String, Option<String>)>,
}

/// A knowledge update the learner proposed (FR-LRN-1, FR-LRN-2).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProposalState {
    pub goal: Option<GoalContext>,
    pub skill: String,
    pub file: String,
    /// The skill's version it starts from.
    pub base_version: String,
    /// The new text, in the payload store.
    pub content: String,
    pub rationale: String,
    pub evidence: Vec<EventId>,
    pub from_observation: bool,
    pub status: KnowledgeStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum KnowledgeStatus {
    Proposed,
    /// Accepted by `knowledge.accepted`, as `version`, over the folder's
    /// version `folder`. It applies while the folder has that version.
    Accepted {
        event: EventId,
        version: String,
        folder: String,
    },
    Rejected {
        event: EventId,
        reason: String,
    },
    /// Accepted, then reverted by `knowledge.reverted`.
    Reverted {
        event: EventId,
        reason: String,
    },
}

/// A task blocked on a need (D-48).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NeedState {
    /// The invocation that proposed it, and its role.
    pub invocation: EventId,
    pub role: String,
    pub goal: Option<GoalContext>,
    pub text: String,
    /// The orchestrator's routing of it, once proposed.
    pub routed: Option<EventId>,
    /// `task.resumed`, with whether it was met and the outcomes.
    pub resumed: Option<(EventId, bool, Value)>,
    pub timed_out: Option<EventId>,
}

/// One proposal of the orchestrator, as the kernel acted on it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Routing {
    /// The goal it was for: one submitted to no pack, or the goal of a need.
    pub goal: Option<GoalContext>,
    /// The need it routes, if it routes one.
    pub need: Option<EventId>,
    /// The goals submitted for it, in order.
    pub goals: Vec<GoalId>,
    /// Each submitted goal by its place in the routing's list (D-79).
    pub items: BTreeMap<usize, GoalId>,
}

/// The UTC day an event time falls on (D-47).
pub fn day_of(time_ms: i64) -> i64 {
    time_ms.div_euclid(86_400_000)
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
    /// What the classifier measured (D-42); 1 when it gave nothing.
    pub amount: u64,
    /// For a check the kernel runs on work (FR-PACK-5): the criterion.
    pub criterion: Option<String>,
    /// The human undid it (FR-ACT-8).
    pub undone: Option<EventId>,
}

impl ActionState {
    /// Run, failed or rejected: nothing more will happen to it.
    pub fn finished(&self) -> bool {
        self.observation.is_some() || self.failed.is_some() || self.rejected.is_some()
    }
}

/// An owner device (D-64): its `device.enrolled` event, its public key
/// (DER `SubjectPublicKeyInfo`, hex) and the key's fingerprint.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeviceState {
    pub enrolled: EventId,
    pub public_key: String,
    pub key: String,
    pub revoked: Option<EventId>,
}

/// A phone paired with the dashboard (D-104), from its `phone.paired` event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhoneState {
    pub paired: EventId,
    pub name: String,
    pub paired_at: i64,
    pub code_hash: String,
    /// Its `phone.claimed` event and the hash of the session token.
    pub claimed: Option<(EventId, String)>,
    pub removed: Option<EventId>,
}

impl PhoneState {
    /// Paired and not removed: its name is taken.
    pub fn active(&self) -> bool {
        self.removed.is_none()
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
    /// The note given with the answer, if any (D-115).
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReviewState {
    pub goal: Option<GoalContext>,
    pub work: Option<EventId>,
    pub question: String,
    /// Words another party wrote that the kernel quotes, kept out of its
    /// own question (D-96): a checker's reasons, a task's failure.
    pub quoted: Vec<String>,
    /// The answers it takes.
    pub options: Vec<String>,
    /// For the question about a failed task: that task.
    pub failed_task: Option<TaskId>,
    /// For work a budget stopped (B-84): the role to invoke again on
    /// `continue`, and why it stopped.
    pub hold: Option<(String, String)>,
    /// The hold is for a role that kept repeating itself (D-122), not a
    /// budget.
    pub repeat: bool,
    /// For an approved action held because the tool sandbox is unavailable
    /// (P-26): the action, by its `action.proposed`.
    pub sandbox: Option<EventId>,
    /// For a need the orchestrator could not route (D-112): the need, by
    /// its `task.blocked`.
    pub need: Option<EventId>,
    /// For the orchestrator's work a budget stopped: the need it was
    /// routing, which its invocation on `continue` routes (D-116).
    pub held_need: Option<EventId>,
    pub answered: Option<(EventId, String)>,
}

/// A thread's steps, for spotting a role that repeats itself (D-122).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Repeats {
    /// Each step seen: its tool, arguments and observation, as one key.
    pub seen: BTreeSet<String>,
    /// How many steps in a row each repeated an earlier one.
    pub run: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckState {
    pub checker: String,
    pub passed: bool,
    pub reasons: Vec<String>,
    /// What happened next: a revision, a review or completion.
    pub followed: bool,
}

/// One item of a plan, as a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskState {
    pub goal: GoalContext,
    /// The planner's name for the item.
    pub item: String,
    pub role: String,
    pub brief: String,
    /// Items that must be completed first.
    pub after: Vec<String>,
    /// Fields the pack adds to an item.
    pub fields: Value,
    pub assigned: Option<EventId>,
    pub completed: Option<EventId>,
    /// Failed, until the human has it retried.
    pub failed: Option<EventId>,
}

impl TaskState {
    /// Assigned and not yet completed: its role is at work, or a question
    /// about it waits for the human.
    pub fn open(&self) -> bool {
        self.assigned.is_some() && self.completed.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimerState {
    pub timer_id: String,
    pub fires_at_ms: i64,
    pub purpose: String,
    /// The event the timer watches: its cause.
    pub subject: Option<EventId>,
    pub fired: Option<EventId>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GoalState {
    /// The pack it runs under: its events' scope (M6).
    pub pack: String,
    pub description: String,
    pub status: GoalStatus,
    /// The project the goal applies to (D-40).
    pub project: Option<String>,
    /// Run against simulators instead of the real environment (FR-ACT-9).
    pub simulate: bool,
    /// The goal that caused it, for a goal the orchestrator submitted
    /// (FR-UP-4).
    pub parent: Option<GoalId>,
    /// Its distance from the root goal (FR-UP-5): 0 for the goal-setter's.
    pub depth: u32,
    /// The model client that submitted it, if one did (D-56).
    pub client: Option<String>,
    /// The open root it is filed under (D-80). It is a root of its own.
    pub under: Option<GoalId>,
}

/// A root goal opened to stay open (D-80).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OpenRoot {
    /// Closed: it takes no new goal.
    pub closed: bool,
    /// The goals filed under it, in log order.
    pub filed: Vec<GoalId>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GoalStatus {
    Submitted,
    Working,
    /// Work handed in. The end of the goal unless a checker is configured.
    Produced {
        work: EventId,
    },
    /// Checked and accepted (`goal.completed`).
    Completed {
        work: Option<EventId>,
    },
    Failed {
        reason: String,
    },
}

impl GoalStatus {
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            GoalStatus::Completed { .. } | GoalStatus::Failed { .. }
        )
    }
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
    /// Actions approved to run.
    pub actions: u64,
    pub model_calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

impl State {
    /// The need an orchestrator's invocation triggered by `trigger` routes:
    /// the need itself (D-48), the human's `retry` of one (D-112), or the
    /// human's `continue` after a budget stopped its routing (D-116).
    pub fn need_of_trigger(&self, trigger: EventId) -> Option<EventId> {
        if self.needs.contains_key(&trigger) {
            return Some(trigger);
        }
        self.reviews
            .values()
            .find(|r| r.answered.as_ref().is_some_and(|(a, _)| *a == trigger))
            .and_then(|r| r.need.or(r.held_need))
    }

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
                            pack: e.scope.as_str().to_owned(),
                            description: text("description"),
                            status: GoalStatus::Submitted,
                            project: p["project"].as_str().map(str::to_owned),
                            simulate: p["simulate"] == true,
                            parent: p["parent"].as_str().and_then(|s| s.parse().ok()),
                            depth: p["depth"].as_u64().unwrap_or(0) as u32,
                            client: match &e.actor {
                                Actor::Client { name } => Some(name.clone()),
                                _ => None,
                            },
                            under: p["under"].as_str().and_then(|s| s.parse().ok()),
                        },
                    );
                    if p["open"] == true {
                        self.open_roots.insert(g.goal_id, OpenRoot::default());
                        self.set_root_budgets(g.goal_id, &p["budgets"]);
                    }
                    if let Some(root) = p["under"]
                        .as_str()
                        .and_then(|s| s.parse().ok())
                        .and_then(|r| self.open_roots.get_mut(&r))
                    {
                        root.filed.push(g.goal_id);
                    }
                    if let Actor::Client { name } = &e.actor {
                        self.client_goals
                            .entry(name.clone())
                            .or_default()
                            .push(e.time_ms);
                        if g.root_goal_id == g.goal_id {
                            self.root_clients.insert(g.goal_id, name.clone());
                        }
                    }
                    if let Some(r) = e.caused_by.and_then(|c| self.routings.get_mut(&c)) {
                        // A routing with no order submits its goals in
                        // their order, all at once (D-79).
                        let item = p["item"]
                            .as_u64()
                            .and_then(|i| usize::try_from(i).ok())
                            .unwrap_or(r.goals.len());
                        r.items.insert(item, g.goal_id);
                        r.goals.push(g.goal_id);
                        self.routed_goal.insert(g.goal_id, e.caused_by.unwrap());
                    }
                    if p["learn"].is_object() {
                        for f in p["learn"]["failures"].as_array().into_iter().flatten() {
                            if let Some(id) = f["event"].as_str().and_then(|s| s.parse().ok()) {
                                self.learned_from.insert(id);
                            }
                        }
                        self.learning.insert(g.goal_id, p["learn"].clone());
                    }
                }
            }
            "goals.routed" => {
                let need = e
                    .caused_by
                    .and_then(|c| self.invocations.get(&c))
                    .and_then(|i| self.need_of_trigger(i.trigger));
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                if let Some(n) = need.and_then(|n| self.needs.get_mut(&n)) {
                    n.routed = Some(e.id);
                }
                self.routings.insert(
                    e.id,
                    Routing {
                        goal: e.goal,
                        need,
                        goals: Vec::new(),
                        items: BTreeMap::new(),
                    },
                );
            }
            "task.blocked" => {
                if let Some(c) = e.caused_by {
                    let role = self.invocations.get(&c).map(|i| i.role.clone());
                    if let Some(inv) = self.invocations.get_mut(&c) {
                        inv.outcome = Some(Outcome::Accepted { event: e.id });
                    }
                    self.needs.insert(
                        e.id,
                        NeedState {
                            invocation: c,
                            role: role.unwrap_or_default(),
                            goal: e.goal,
                            text: text("need"),
                            routed: None,
                            resumed: None,
                            timed_out: None,
                        },
                    );
                }
                if let Some(g) = e.goal {
                    self.steps.entry(g.thread()).or_default().push(e.id);
                }
            }
            "task.resumed" => {
                let blocked = p["blocked"]
                    .as_str()
                    .and_then(|s| s.parse::<EventId>().ok());
                if let Some(n) = blocked.and_then(|b| self.needs.get_mut(&b)) {
                    n.resumed = Some((e.id, p["met"] == true, p.clone()));
                }
            }
            "role.invoked" => {
                let Some(cause) = e.caused_by else { return };
                self.consumed.insert(cause);
                if let Some(c) = self.checks.get_mut(&cause) {
                    c.followed = true;
                }
                if let Some(g) = e.goal {
                    *self.thread_invocations.entry(g.thread()).or_default() += 1;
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
                // A failed task the human has retried is under way again.
                if let Some(t) = e.goal.and_then(|g| g.task_id)
                    && let Some(task) = self.tasks.get_mut(&t)
                {
                    task.failed = None;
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
                    let orchestrator = e.scope.as_str() == crate::config::ORCHESTRATOR;
                    for u in [
                        Some(self.usage.entry(g.root_goal_id).or_default()),
                        orchestrator
                            .then(|| self.orchestrator_usage.entry(g.root_goal_id).or_default()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        u.model_calls += 1;
                        u.input_tokens += p["input_tokens"].as_u64().unwrap_or(0);
                        u.output_tokens += p["output_tokens"].as_u64().unwrap_or(0);
                        u.cost_micros += p["cost_micros"].as_u64().unwrap_or(0);
                    }
                }
                let cost = p["cost_micros"].as_u64().unwrap_or(0);
                for d in self.days_of(e) {
                    d.model_calls += 1;
                    d.spend_micros += cost;
                }
            }
            "work.produced" => {
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                let role = match &e.actor {
                    Actor::Role { name, .. } => name.clone(),
                    _ => String::new(),
                };
                self.works.insert(e.id, (role, text("output")));
                if let Some(g) = e.goal {
                    self.latest_work.insert(g.thread(), e.id);
                    self.last_work.insert(g.goal_id, e.id);
                    self.steps.entry(g.thread()).or_default().push(e.id);
                    // Work in a task is not the goal's result.
                    if g.task_id.is_none() {
                        self.set_goal_status(e.goal, GoalStatus::Produced { work: e.id }, true);
                    }
                }
            }
            "plan.created" => {
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                let Some(g) = e.goal else { return };
                let mut order = Vec::new();
                for item in p["items"].as_array().into_iter().flatten() {
                    let Some(task) = item["task_id"].as_str().and_then(|t| t.parse().ok()) else {
                        continue;
                    };
                    let task = TaskId(task);
                    let s = |k: &str| item[k].as_str().unwrap_or_default().to_owned();
                    self.tasks.insert(
                        task,
                        TaskState {
                            goal: GoalContext {
                                task_id: Some(task),
                                ..g
                            },
                            item: s("id"),
                            role: s("role"),
                            brief: s("brief"),
                            after: item["after"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|x| x.as_str().map(str::to_owned))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            fields: item["fields"].clone(),
                            assigned: None,
                            completed: None,
                            failed: None,
                        },
                    );
                    order.push(task);
                }
                self.plans.insert(g.goal_id, (e.id, order));
            }
            "task.assigned" | "task.completed" => {
                let Some(t) = e.goal.and_then(|g| g.task_id) else {
                    return;
                };
                if let Some(c) = e.caused_by
                    && e.event_type == "task.completed"
                {
                    self.consumed.insert(c);
                }
                if let Some(c) = e.caused_by.and_then(|c| self.checks.get_mut(&c)) {
                    c.followed = true;
                }
                if let Some(task) = self.tasks.get_mut(&t) {
                    if e.event_type == "task.assigned" {
                        task.assigned = Some(e.id);
                    } else {
                        task.completed = Some(e.id);
                    }
                }
            }
            "check.passed" | "check.failed" => {
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                }
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                let passed = e.event_type == "check.passed";
                let reasons = if passed {
                    Vec::new()
                } else {
                    text("reason")
                        .split("; ")
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                };
                self.checks.insert(
                    e.id,
                    CheckState {
                        checker: text("criterion"),
                        passed,
                        reasons,
                        followed: false,
                    },
                );
                if let Some(g) = e.goal {
                    self.steps.entry(g.thread()).or_default().push(e.id);
                    if !passed {
                        *self.failed_checks.entry(g.thread()).or_default() += 1;
                        self.set_goal_status(e.goal, GoalStatus::Working, true);
                    }
                }
            }
            "goal.completed" => {
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                }
                if let Some(c) = e.caused_by.and_then(|c| self.checks.get_mut(&c)) {
                    c.followed = true;
                }
                let work = e.goal.and_then(|g| self.last_work.get(&g.goal_id).copied());
                self.set_goal_status(e.goal, GoalStatus::Completed { work }, true);
            }
            "timer.set" => {
                if let Some(c) = e.caused_by
                    && let Some(&a) = self.action_of.get(&c)
                {
                    self.action_of.insert(e.id, a);
                }
                self.timers.insert(
                    e.id,
                    TimerState {
                        timer_id: text("timer_id"),
                        fires_at_ms: p["fires_at_ms"].as_i64().unwrap_or(0),
                        purpose: text("purpose"),
                        subject: e.caused_by,
                        fired: None,
                    },
                );
            }
            "timer.fired" | "task.timed_out" => {
                if let Some(c) = e.caused_by {
                    if let Some(&a) = self.action_of.get(&c) {
                        self.action_of.insert(e.id, a);
                    }
                    if let Some(t) = self.timers.get_mut(&c) {
                        t.fired = Some(e.id);
                    }
                    // A need past its deadline (D-48).
                    // `task.timed_out` follows the `timer.fired` of its timer.
                    let subject = self
                        .timers
                        .values()
                        .find(|t| t.fired == Some(c))
                        .and_then(|t| t.subject);
                    if e.event_type == "task.timed_out"
                        && let Some(n) = subject.and_then(|s| self.needs.get_mut(&s))
                    {
                        n.timed_out = Some(e.id);
                    }
                }
            }
            "config.warning" => {
                self.warnings.insert(text("message"));
            }
            "commit_identity.changed" => {
                self.commit_identity = Some(crate::config::CommitIdentity {
                    name: text("name"),
                    email: text("email"),
                });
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
            "task.failed" => {
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                    if let Some(check) = self.checks.get_mut(&c) {
                        check.followed = true;
                    }
                    if self.rejections.contains_key(&c) {
                        self.handled_rejections.insert(c);
                    }
                }
                if let Some(t) = e.goal.and_then(|g| g.task_id)
                    && let Some(task) = self.tasks.get_mut(&t)
                {
                    task.failed = Some(e.id);
                }
            }
            "task.reopened" => {
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                    if let Some(check) = self.checks.get_mut(&c) {
                        check.followed = true;
                    }
                }
                let Some(g) = e.goal else { return };
                let Some(t) = g.task_id else { return };
                // The task sent back is under way again at once: its role is
                // invoked by this event, so it is not assigned anew.
                if let Some(task) = self.tasks.get_mut(&t) {
                    task.assigned = Some(e.id);
                    task.completed = None;
                    task.failed = None;
                }
                self.failed_checks.remove(&t.0);
                // The tasks after it are no longer done; each is assigned
                // again once the items it comes after are. A human's rework
                // starts their count of failed checks afresh; a pack's route
                // keeps it, so the loop stops at `max_failed_checks`.
                let fresh = text("by") == "human";
                let reopens: Vec<&str> = p["reopens"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                    .unwrap_or_default();
                let order = self
                    .plans
                    .get(&g.goal_id)
                    .map(|(_, o)| o.clone())
                    .unwrap_or_default();
                for id in order {
                    let Some(task) = self.tasks.get_mut(&id) else {
                        continue;
                    };
                    if !reopens.contains(&task.item.as_str()) {
                        continue;
                    }
                    task.assigned = None;
                    task.completed = None;
                    task.failed = None;
                    if fresh {
                        self.failed_checks.remove(&id.0);
                    }
                }
            }
            "goal.failed" => {
                if let Some(c) = e.caused_by {
                    self.consumed.insert(c);
                    if let Some(check) = self.checks.get_mut(&c) {
                        check.followed = true;
                    }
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
                let criterion = p["criterion"].as_str().map(str::to_owned);
                let role = if criterion.is_some() {
                    // A check the kernel runs, caused by the work or by the
                    // check before it.
                    if let Some(c) = self.checks.get_mut(&inv_id) {
                        c.followed = true;
                    }
                    "kernel".to_owned()
                } else {
                    let Some(inv) = self.invocations.get_mut(&inv_id) else {
                        return;
                    };
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                    inv.role.clone()
                };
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
                        amount: 1,
                        criterion,
                        undone: None,
                    },
                );
                self.action_of.insert(e.id, e.id);
                if let Some(g) = e.goal {
                    self.steps.entry(g.thread()).or_default().push(e.id);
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
                        note: None,
                    },
                );
                if let Some(g) = e.goal {
                    self.steps.entry(g.thread()).or_default().push(e.id);
                }
            }
            "escalation.raised" if matches!(e.actor, Actor::Kernel) => {
                let sandbox = p["sandbox"]["action_event_id"]
                    .as_str()
                    .and_then(|a| a.parse::<EventId>().ok());
                let need = p["need"].as_str().and_then(|n| n.parse::<EventId>().ok());
                if let (Some(c), Some(_)) = (e.caused_by, need) {
                    self.need_asked.insert(c);
                    if self.rejections.contains_key(&c) {
                        self.handled_rejections.insert(c);
                    }
                }
                if let Some(c) = e.caused_by {
                    // A sandbox hold raised on the action itself, its
                    // proposal or its approval: that is not used up, it goes
                    // on once the hold is answered.
                    let on_action = sandbox.is_some() && self.action_of.contains_key(&c);
                    if !on_action {
                        self.consumed.insert(c);
                    }
                }
                // What follows from the hold belongs to its action: its
                // deadline's timer and a rejection when it fires.
                if let Some(a) = sandbox {
                    self.action_of.insert(e.id, a);
                }
                // A repeat hold starts its thread's count again (D-122).
                let repeat = p["hold"]["repeat"] == json!(true);
                if repeat && let Some(g) = e.goal {
                    self.repeats.entry(g.thread()).or_default().run = 0;
                }
                let hold = p["hold"]["role"].as_str().map(|r| {
                    (
                        r.to_owned(),
                        p["hold"]["reason"].as_str().unwrap_or_default().to_owned(),
                    )
                });
                // The orchestrator stopped while routing a need: `continue`
                // invokes it again for that need (D-116). The hold is raised
                // on its invocation, or on an answer that invoked it again.
                let held_need = e
                    .caused_by
                    .filter(|_| hold.is_some() && e.scope.as_str() == crate::config::ORCHESTRATOR)
                    .and_then(|c| {
                        let trigger = self.invocations.get(&c).map_or(c, |i| i.trigger);
                        self.need_of_trigger(trigger)
                    });
                // An invocation a budget stopped before its call: settled.
                if hold.is_some()
                    && let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c))
                {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                if let Some(c) = e.caused_by.and_then(|c| self.checks.get_mut(&c)) {
                    c.followed = true;
                }
                // About a failed task: raised by its failure, or asked again
                // after an answer about it could not be applied.
                let failed_task = e.caused_by.and_then(|c| {
                    self.tasks
                        .iter()
                        .find(|(_, t)| t.failed == Some(c))
                        .map(|(id, _)| *id)
                        .or_else(|| {
                            self.reviews
                                .values()
                                .find(|r| r.answered.as_ref().is_some_and(|(a, _)| *a == c))
                                .and_then(|r| r.failed_task)
                        })
                });
                let options = p["options"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|o| o.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let work = e.goal.and_then(|g| {
                    self.latest_work
                        .get(&g.thread())
                        .or_else(|| self.last_work.get(&g.goal_id))
                        .copied()
                });
                self.reviews.insert(
                    e.id,
                    ReviewState {
                        goal: e.goal,
                        work,
                        question: text("question"),
                        quoted: p["quoted"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|q| q.as_str().map(str::to_owned))
                            .collect(),
                        options,
                        failed_task,
                        hold,
                        repeat,
                        sandbox,
                        need,
                        held_need,
                        answered: None,
                    },
                );
            }
            "escalation.answered" => {
                let Some(c) = e.caused_by else { return };
                if let Some(q) = self.questions.get_mut(&c) {
                    q.answered = Some((e.id, text("answer")));
                    q.note = p["note"].as_str().map(str::to_owned);
                } else if let Some(r) = self.reviews.get_mut(&c) {
                    r.answered = Some((e.id, text("answer")));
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
                // The human's answer to a sandbox hold rejects its action
                // (P-26): the answer belongs to the action from then on.
                if !self.action_of.contains_key(&c)
                    && let Some(a) = self
                        .reviews
                        .values()
                        .find(|r| r.answered.as_ref().is_some_and(|(x, _)| *x == c))
                        .and_then(|r| r.sandbox)
                {
                    self.action_of.insert(c, a);
                }
                let id = e.id;
                let Some(a) = self.action_mut(c, id) else {
                    return;
                };
                match e.event_type.as_str() {
                    "action.classified" => {
                        a.classified =
                            Some((id, p["class"].as_u64().unwrap_or(3) as u8, text("basis")));
                        a.amount = p["amount"].as_u64().unwrap_or(1);
                    }
                    "action.approved" => {
                        a.approved = Some((id, text("by")));
                        if let Some(g) = e.goal {
                            let key = (g.root_goal_id, a.tool.clone());
                            *self.amounts.entry(key.clone()).or_default() += a.amount;
                            self.approvals.entry(key).or_default().push(e.time_ms);
                            self.usage.entry(g.root_goal_id).or_default().actions += 1;
                            if e.scope.as_str() == crate::config::ORCHESTRATOR {
                                self.orchestrator_usage
                                    .entry(g.root_goal_id)
                                    .or_default()
                                    .actions += 1;
                            }
                        }
                        for d in self.days_of(e) {
                            d.actions += 1;
                        }
                    }
                    "action.rejected" => a.rejected = Some((id, text("by"), text("reason"))),
                    "action.escalated" => a.escalated = Some(id),
                    "action.executed" => a.executed = Some(id),
                    "action.failed" => a.failed = Some((id, text("error"))),
                    _ => a.observation = Some((id, text("content"))),
                }
                // A role's step, executed and observed (D-122): does it
                // repeat an earlier step of its thread? A check the kernel
                // runs on work is no role's step.
                if e.event_type == "observation.recorded"
                    && let Some(g) = e.goal
                    && let Some(a) = self.action_of.get(&id).and_then(|a| self.actions.get(a))
                    && a.criterion.is_none()
                {
                    let key = json!([a.tool, a.arguments, text("content")]).to_string();
                    let r = self.repeats.entry(g.thread()).or_default();
                    if r.seen.insert(key) {
                        r.run = 0;
                    } else {
                        r.run += 1;
                    }
                }
            }
            "policy.changed" if p["goal"].is_string() => {
                if let Some(root) = p["goal"].as_str().and_then(|s| s.parse().ok()) {
                    self.root_policy
                        .insert((root, text("key")), p["new"].clone());
                }
            }
            "goal.closed" => {
                if let Some(r) = e.goal.and_then(|g| self.open_roots.get_mut(&g.goal_id)) {
                    r.closed = true;
                }
            }
            "goal.reopened" => {
                if let Some(g) = e.goal {
                    if let Some(r) = self.open_roots.get_mut(&g.goal_id) {
                        r.closed = false;
                    }
                    self.set_root_budgets(g.goal_id, &p["budgets"]);
                }
            }
            "policy.changed" => {
                if text("key") == crate::policy::SAMPLE_RATE {
                    self.sample_rates.push((
                        e.seq,
                        e.scope.as_str().to_owned(),
                        true,
                        p["new"].clone(),
                    ));
                }
                self.policy
                    .insert((e.scope.as_str().to_owned(), text("key")), p["new"].clone());
            }
            "killswitch.engaged" => {
                self.kill_switch = Some(text("reason"));
                self.kill_switch_event = Some(e.id);
            }
            "killswitch.released" => {
                self.kill_switch = None;
                self.kill_switch_event = None;
            }
            "device.enrolled" => {
                self.devices.insert(
                    text("name"),
                    DeviceState {
                        enrolled: e.id,
                        public_key: text("public_key"),
                        key: text("key"),
                        revoked: None,
                    },
                );
            }
            "device.revoked" => {
                if let Some(d) = self.devices.get_mut(&text("name")) {
                    d.revoked = Some(e.id);
                }
            }
            "phone.paired" => self.phones.push(PhoneState {
                paired: e.id,
                name: text("name"),
                paired_at: e.time_ms,
                code_hash: text("code_hash"),
                claimed: None,
                removed: None,
            }),
            "phone.claimed" => {
                if let Some(p) = self.active_phone_mut(&text("name")) {
                    p.claimed = Some((e.id, text("session_hash")));
                }
            }
            "phone.unpaired" => {
                if let Some(p) = self.active_phone_mut(&text("name")) {
                    p.removed = Some(e.id);
                }
            }
            "tool.registered" => {
                // Version 1 named no network: the same as not declared.
                self.tool_networks
                    .insert(text("name"), network_of(&p["network"]));
                self.tools.insert(text("name"), text("version"));
            }
            "model_adapter.registered" => {
                self.model_adapters
                    .insert(text("name"), network_of(&p["network"]));
            }
            "skill.registered" => {
                self.skills.insert(text("name"), text("version"));
            }
            "pack.removed" => {
                self.packs.remove(e.scope.as_str());
                self.sensitive_packs.remove(e.scope.as_str());
            }
            "pack.loaded" => {
                self.sample_rates.push((
                    e.seq,
                    e.scope.as_str().to_owned(),
                    false,
                    p["limits"][crate::policy::SAMPLE_RATE].clone(),
                ));
                let limits = p["limits"]
                    .as_object()
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                    .unwrap_or_default();
                self.packs
                    .insert(e.scope.as_str().to_owned(), (text("version"), limits));
                if p["sensitive"] == true {
                    self.sensitive_packs.insert(e.scope.as_str().to_owned());
                } else {
                    self.sensitive_packs.remove(e.scope.as_str());
                }
            }
            "role.started" => {
                if let Some(c) = e.caused_by {
                    self.inputs.insert(c, text("input"));
                }
            }
            "review.sampled" => {
                let Some(a) = p["action"].as_str().and_then(|a| a.parse().ok()) else {
                    return;
                };
                self.sampled_actions.insert(a);
                self.samples.insert(
                    e.id,
                    SampleState {
                        action: a,
                        goal: e.goal,
                        rate: p["rate"].as_f64().unwrap_or(0.0),
                        reviewed: None,
                    },
                );
            }
            "sample.reviewed" => {
                if let Some(s) = e.caused_by.and_then(|c| self.samples.get_mut(&c)) {
                    s.reviewed =
                        Some((e.id, text("verdict"), p["note"].as_str().map(str::to_owned)));
                }
            }
            "knowledge.proposed" if e.schema_version >= 2 => {
                if let Some(inv) = e.caused_by.and_then(|c| self.invocations.get_mut(&c)) {
                    inv.outcome = Some(Outcome::Accepted { event: e.id });
                }
                let evidence = p["evidence"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str()?.parse().ok())
                    .collect();
                self.proposals.insert(
                    e.id,
                    ProposalState {
                        goal: e.goal,
                        skill: text("skill"),
                        file: text("file"),
                        base_version: text("base_version"),
                        content: text("content"),
                        rationale: text("rationale"),
                        evidence,
                        from_observation: p["from_observation"] == true,
                        status: KnowledgeStatus::Proposed,
                    },
                );
            }
            "knowledge.accepted" => {
                let Some(c) = e.caused_by else { return };
                let folder = self
                    .proposals
                    .get(&c)
                    .and_then(|pr| self.skills.get(&pr.skill))
                    .cloned()
                    .unwrap_or_default();
                if let Some(pr) = self.proposals.get_mut(&c) {
                    pr.status = KnowledgeStatus::Accepted {
                        event: e.id,
                        version: text("new_version"),
                        folder,
                    };
                    self.accepted.entry(pr.skill.clone()).or_default().push(c);
                    self.acceptances.insert(e.id, c);
                }
            }
            "knowledge.rejected" => {
                if let Some(pr) = e.caused_by.and_then(|c| self.proposals.get_mut(&c)) {
                    pr.status = KnowledgeStatus::Rejected {
                        event: e.id,
                        reason: text("reason"),
                    };
                }
            }
            "knowledge.reverted" => {
                let Some(proposal) = e.caused_by.and_then(|c| self.acceptances.get(&c)).copied()
                else {
                    return;
                };
                if let Some(pr) = self.proposals.get_mut(&proposal) {
                    pr.status = KnowledgeStatus::Reverted {
                        event: e.id,
                        reason: text("reason"),
                    };
                    if let Some(stack) = self.accepted.get_mut(&pr.skill) {
                        stack.retain(|id| *id != proposal);
                    }
                }
            }
            "replay.finished" => {
                // A replay's model calls are spent today, by the installation.
                let cost = p["cost_micros"].as_u64().unwrap_or(0);
                let calls = p["calls"].as_u64().unwrap_or(0);
                for d in self.days_of(e) {
                    d.model_calls += calls;
                    d.spend_micros += cost;
                }
            }
            "result.loaded" => {
                let Some(c) = e.caused_by else { return };
                let Some(inv) = self.invocations.get_mut(&c) else {
                    return;
                };
                inv.outcome = Some(Outcome::Accepted { event: e.id });
                let Some(goal) = p["goal"].as_str().and_then(|g| g.parse().ok()) else {
                    return;
                };
                let handle = text("handle");
                self.results_loaded.insert(e.id, (handle, goal));
                if let Some(g) = e.goal {
                    self.steps.entry(g.thread()).or_default().push(e.id);
                }
            }
            "skill.loaded" => {
                let Some(c) = e.caused_by else { return };
                let Some(inv) = self.invocations.get_mut(&c) else {
                    return;
                };
                inv.outcome = Some(Outcome::Accepted { event: e.id });
                if let Some(g) = e.goal {
                    self.skills_loaded
                        .entry((g.thread(), inv.role.clone()))
                        .or_default()
                        .push(e.id);
                }
            }
            "action.undone" => {
                let Some(a) = p["action_event_id"].as_str().and_then(|a| a.parse().ok()) else {
                    return;
                };
                if let Some(a) = self.actions.get_mut(&a) {
                    a.undone = Some(e.id);
                }
            }
            _ => {}
        }
        if e.event_type.starts_with("chat.") {
            self.chat.push((e.seq, e.id));
            // A reply ends the turn's invocation; a failure ends it too, or
            // ends the retries of a rejected one.
            if let Some(c) = e.caused_by {
                match e.event_type.as_str() {
                    "chat.replied" => {
                        if let Some(inv) = self.invocations.get_mut(&c) {
                            inv.outcome = Some(Outcome::Accepted { event: e.id });
                        }
                    }
                    "chat.failed" => {
                        self.consumed.insert(c);
                        if self.rejections.contains_key(&c) {
                            self.handled_rejections.insert(c);
                        }
                        if let Some(inv) = self.invocations.get_mut(&c) {
                            inv.outcome = Some(Outcome::Rejected {
                                event: e.id,
                                reasons: vec![text("reason")],
                            });
                        }
                    }
                    _ => {}
                }
            }
            match e.event_type.as_str() {
                "chat.refused" => {
                    if let Some(c) = e.caused_by {
                        self.chat_refused.insert(c);
                    }
                }
                "chat.goal_finished" => {
                    if let Some(g) = p["goal"].as_str().and_then(|g| g.parse().ok()) {
                        self.chat_told.insert(g);
                    }
                }
                "chat.handled" => {
                    if let Some(c) = e.caused_by {
                        self.chat_handled.insert(c);
                    }
                }
                _ => {}
            }
        }
        if e.event_type == "role.invoked"
            && e.scope.as_str() == crate::config::CHATBOT
            && p["attempt"].as_u64() == Some(1)
            && e.caused_by
                .is_some_and(|c| !self.rejections.contains_key(&c))
        {
            self.chat_turns.push(e.time_ms);
        }
    }

    /// The action whose chain `cause` belongs to; records `id` in that chain.
    /// The action an undo names (D-120): given by its `action.proposed`
    /// event, its `action.approved` one or its `action.executed` one. Any
    /// other event of an action names none.
    pub fn undo_action(&self, id: EventId) -> Option<EventId> {
        if self.actions.contains_key(&id) {
            return Some(id);
        }
        let action = *self.action_of.get(&id)?;
        let a = self.actions.get(&action)?;
        let names = a.approved.as_ref().is_some_and(|(e, _)| *e == id) || a.executed == Some(id);
        names.then_some(action)
    }

    fn action_mut(&mut self, cause: EventId, id: EventId) -> Option<&mut ActionState> {
        let action = *self.action_of.get(&cause)?;
        self.action_of.insert(id, action);
        self.actions.get_mut(&action)
    }

    /// The sample rate in force for a pack just before the event `seq`
    /// (D-61): the human's for the pack, else the pack's own, else the
    /// human's for the installation, else the default.
    pub fn sample_rate_at(&self, scope: &str, seq: u64) -> f64 {
        let latest = |s: &str, human: bool| {
            self.sample_rates
                .iter()
                .rfind(|(q, sc, h, _)| *q < seq && sc == s && *h == human)
                .and_then(|r| r.3.as_f64())
        };
        latest(scope, true)
            .or_else(|| latest(scope, false))
            .or_else(|| latest(Scope::Kernel.as_str(), true))
            .unwrap_or(crate::policy::DEFAULT_SAMPLE_RATE)
    }

    /// Whether an owner device is enrolled: from then on authority
    /// operations are signed (D-65).
    pub fn signing(&self) -> bool {
        self.devices.values().any(|d| d.revoked.is_none())
    }

    /// How long a signed approval of a class 3 action waits in a pack
    /// (D-68): the human's value for the pack, the pack's own, the human's
    /// global value, or the default.
    pub fn class3_delay(&self, scope: &str) -> u64 {
        use crate::policy::{CLASS3_DELAY, DEFAULT_CLASS3_DELAY_S};
        let human = |s: &str| self.policy.get(&(s.to_owned(), CLASS3_DELAY.to_owned()));
        human(scope)
            .or_else(|| self.packs.get(scope).and_then(|(_, l)| l.get(CLASS3_DELAY)))
            .or_else(|| human(Scope::Kernel.as_str()))
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_CLASS3_DELAY_S)
    }

    /// How many days a paired phone may go unused (D-104).
    pub fn phone_idle_days(&self) -> u64 {
        use crate::policy::{DEFAULT_PHONE_IDLE_DAYS, PHONE_IDLE_DAYS};
        self.policy
            .get(&(
                Scope::Kernel.as_str().to_owned(),
                PHONE_IDLE_DAYS.to_owned(),
            ))
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_PHONE_IDLE_DAYS)
    }

    /// How long a challenge prepared for signing stays valid (D-66).
    pub fn challenge_seconds(&self) -> u64 {
        use crate::policy::{DEFAULT_SIGNING_CHALLENGE_S, SIGNING_CHALLENGE};
        self.policy
            .get(&(
                Scope::Kernel.as_str().to_owned(),
                SIGNING_CHALLENGE.to_owned(),
            ))
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_SIGNING_CHALLENGE_S)
    }

    /// Whether an action waits on an unanswered sandbox hold (P-26), by its
    /// proposal or its approval.
    pub fn sandbox_held(&self, event: EventId) -> bool {
        let Some(action) = self.action_of.get(&event) else {
            return false;
        };
        self.reviews
            .values()
            .any(|r| r.sandbox == Some(*action) && r.answered.is_none())
    }

    /// The last answer to a sandbox hold of an action, if any.
    pub fn sandbox_answer(&self, action: EventId) -> Option<EventId> {
        self.reviews
            .values()
            .filter(|r| r.sandbox == Some(action))
            .filter_map(|r| r.answered.as_ref().map(|(a, _)| *a))
            .max()
    }

    /// How long a proof of the tool sandbox holds, in seconds (P-26).
    pub fn tool_sandbox_max_age(&self) -> u64 {
        use crate::policy::{DEFAULT_TOOL_SANDBOX_MAX_AGE_S, TOOL_SANDBOX_MAX_AGE};
        self.policy
            .get(&(
                Scope::Kernel.as_str().to_owned(),
                TOOL_SANDBOX_MAX_AGE.to_owned(),
            ))
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_TOOL_SANDBOX_MAX_AGE_S)
    }

    /// How many steps in a row of `thread` have each repeated an earlier
    /// step of it (D-122), counted again from 0 after a repeat hold.
    pub fn repeat_run(&self, thread: Uuid) -> u64 {
        self.repeats.get(&thread).map_or(0, |r| r.run)
    }

    /// The repeat limit in force for a pack (D-122).
    pub fn repeat_limit(&self, scope: &str) -> u64 {
        self.policy_value(scope, crate::policy::REPEAT_LIMIT)
            .and_then(|v| v.as_u64())
            .unwrap_or(crate::policy::DEFAULT_REPEAT_LIMIT)
    }

    /// The escalation threshold in force for a pack (FR-POL-2).
    pub fn threshold(&self, scope: &str) -> u8 {
        self.policy_value(scope, crate::policy::THRESHOLD)
            .and_then(|v| v.as_u64())
            .map_or(DEFAULT_THRESHOLD, |v| v as u8)
    }

    /// The day counts an event adds to (D-47): its scope's, the model
    /// client's whose goal it serves (D-56), and every scope's together.
    fn days_of(&mut self, e: &Event) -> Vec<&mut crate::policy::Used> {
        let day = day_of(e.time_ms);
        let scope = e.scope.as_str().to_owned();
        let kernel = Scope::Kernel.as_str().to_owned();
        // The chatbot's own turns count against its budget, as the goals it
        // submitted do (D-90).
        let client = e
            .goal
            .and_then(|g| self.root_clients.get(&g.root_goal_id))
            .map(|c| crate::kernel::client_scope(c))
            .or_else(|| {
                (scope == crate::config::CHATBOT)
                    .then(|| crate::kernel::client_scope(crate::config::CHATBOT))
            });
        let mut out = Vec::new();
        // Several entries of one map: take them one at a time.
        self.day_usage.entry((scope.clone(), day)).or_default();
        self.day_usage.entry((kernel.clone(), day)).or_default();
        if let Some(c) = &client {
            self.day_usage.entry((c.clone(), day)).or_default();
        }
        for (k, v) in self.day_usage.iter_mut() {
            if k.1 == day && (k.0 == scope || k.0 == kernel || Some(&k.0) == client.as_ref()) {
                out.push(v);
            }
        }
        out
    }

    /// The model client whose goal `root` is, if one submitted it (D-56).
    pub fn root_client(&self, root: GoalId) -> Option<&str> {
        self.root_clients.get(&root).map(String::as_str)
    }

    /// What a scope, or with `kernel` every scope, has used on a UTC day.
    pub fn day_used(&self, scope: &str, day: i64) -> crate::policy::Used {
        self.day_usage
            .get(&(scope.to_owned(), day))
            .copied()
            .unwrap_or_default()
    }

    /// The daily budgets in force for a scope (D-47): the human's, else the
    /// pack's own, else for `kernel` the global defaults. A pack without one
    /// has no daily limit.
    pub fn day_budgets(&self, scope: &str) -> Option<crate::policy::Budgets> {
        use crate::policy::{DAY_ACTIONS, DAY_CALLS, DAY_SPEND};
        let get = |k: &str| {
            self.policy
                .get(&(scope.to_owned(), k.to_owned()))
                .cloned()
                .or_else(|| self.packs.get(scope).and_then(|(_, l)| l.get(k).cloned()))
                .or_else(|| {
                    (scope == Scope::Kernel.as_str())
                        .then(|| crate::policy::global_default(k))
                        .flatten()
                })
                .and_then(|v| v.as_u64())
        };
        let (s, c, a) = (get(DAY_SPEND), get(DAY_CALLS), get(DAY_ACTIONS));
        if s.is_none() && c.is_none() && a.is_none() {
            return None;
        }
        Some(crate::policy::Budgets {
            spend_micros: s.unwrap_or(u64::MAX),
            model_calls: c.unwrap_or(u64::MAX),
            actions: a.unwrap_or(u64::MAX),
        })
    }

    /// What the root goal has used, for the budgets.
    pub fn used(&self, root_goal: GoalId) -> crate::policy::Used {
        let u = self.usage.get(&root_goal).cloned().unwrap_or_default();
        crate::policy::Used {
            spend_micros: u.cost_micros,
            model_calls: u.model_calls,
            actions: u.actions,
        }
    }

    /// What a scope's budget per root goal counts (D-116): for the
    /// orchestrator, only its own use within the root goal; for a pack, the
    /// whole root goal's.
    pub fn budget_used(&self, root_goal: GoalId, scope: &str) -> crate::policy::Used {
        if scope != crate::config::ORCHESTRATOR {
            return self.used(root_goal);
        }
        let u = self
            .orchestrator_usage
            .get(&root_goal)
            .cloned()
            .unwrap_or_default();
        crate::policy::Used {
            spend_micros: u.cost_micros,
            model_calls: u.model_calls,
            actions: u.actions,
        }
    }

    /// A policy value: what the human set for this scope, or else the
    /// pack's default, or else the kernel's.
    pub fn policy_value(&self, scope: &str, key: &str) -> Option<Value> {
        self.policy
            .get(&(scope.to_owned(), key.to_owned()))
            .cloned()
            .or_else(|| self.packs.get(scope).and_then(|(_, l)| l.get(key).cloned()))
            .or_else(|| crate::policy::default_value(key))
    }

    /// Take in the budgets an opening or a reopening set for `root` (D-80).
    fn set_root_budgets(&mut self, root: GoalId, budgets: &Value) {
        use crate::policy::{BUDGET_ACTIONS, BUDGET_CALLS, BUDGET_SPEND};
        for (field, key) in [
            ("spend_micros", BUDGET_SPEND),
            ("model_calls", BUDGET_CALLS),
            ("actions", BUDGET_ACTIONS),
        ] {
            if let Some(v) = budgets.get(field).filter(|v| v.is_u64()) {
                self.root_policy.insert((root, key.to_owned()), v.clone());
            }
        }
    }

    /// The open root `root` is filed under, if it is filed under one (D-80).
    pub fn open_root_of(&self, root: GoalId) -> Option<GoalId> {
        self.goals.get(&root).and_then(|g| g.under)
    }

    /// One of an open root's own budgets (D-80): what the human set for it,
    /// or else the installation's default.
    pub fn root_budget(&self, root: GoalId, key: &str) -> u64 {
        self.root_policy
            .get(&(root, key.to_owned()))
            .cloned()
            .or_else(|| {
                let default = crate::policy::open_root_default_key(key)?;
                self.policy
                    .get(&(Scope::Kernel.as_str().to_owned(), default.to_owned()))
                    .cloned()
                    .or_else(|| crate::policy::global_default(default))
            })
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    /// An open root's own budgets (D-80).
    pub fn root_budgets(&self, root: GoalId) -> crate::policy::Budgets {
        use crate::policy::{BUDGET_ACTIONS, BUDGET_CALLS, BUDGET_SPEND};
        crate::policy::Budgets {
            spend_micros: self.root_budget(root, BUDGET_SPEND),
            model_calls: self.root_budget(root, BUDGET_CALLS),
            actions: self.root_budget(root, BUDGET_ACTIONS),
        }
    }

    /// What everything filed under an open root has used, over its whole
    /// life (D-80): each filed goal is a root of its own, so its use is
    /// counted under its own ID, with the goals beneath it.
    pub fn root_used(&self, root: GoalId) -> crate::policy::Used {
        let mut total = crate::policy::Used::default();
        for g in self
            .open_roots
            .get(&root)
            .into_iter()
            .flat_map(|r| &r.filed)
        {
            let u = self.used(*g);
            total.spend_micros += u.spend_micros;
            total.model_calls += u.model_calls;
            total.actions += u.actions;
        }
        total
    }

    /// The budgets in force for a pack.
    pub fn budgets(&self, scope: &str) -> crate::policy::Budgets {
        use crate::policy::{BUDGET_ACTIONS, BUDGET_CALLS, BUDGET_SPEND};
        let get = |k| {
            self.policy_value(scope, k)
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
        };
        crate::policy::Budgets {
            spend_micros: get(BUDGET_SPEND),
            model_calls: get(BUDGET_CALLS),
            actions: get(BUDGET_ACTIONS),
        }
    }

    /// The phone of that name that is paired and not removed (D-104).
    pub fn active_phone(&self, name: &str) -> Option<&PhoneState> {
        self.phones.iter().find(|p| p.active() && p.name == name)
    }

    fn active_phone_mut(&mut self, name: &str) -> Option<&mut PhoneState> {
        self.phones
            .iter_mut()
            .find(|p| p.active() && p.name == name)
    }

    /// The timer of `purpose` watching `subject`, if one was set.
    pub fn timer_for(&self, subject: EventId, purpose: &str) -> Option<(EventId, &TimerState)> {
        self.timers
            .iter()
            .find(|(_, t)| t.subject == Some(subject) && t.purpose == purpose)
            .map(|(id, t)| (*id, t))
    }

    /// Escalations waiting for the human: `action.escalated` and
    /// `escalation.raised` events with no answer yet, in log order.
    pub fn pending_escalations(&self) -> Vec<EventId> {
        let mut out: Vec<EventId> = self
            .actions
            .values()
            .filter(|a| a.answered.is_none() && a.rejected.is_none())
            .filter(|a| !self.goal_over(a.goal))
            .filter_map(|a| a.escalated)
            .chain(
                self.questions
                    .iter()
                    .filter(|(_, q)| q.answered.is_none() && !self.goal_over(q.goal))
                    .map(|(id, _)| *id),
            )
            .chain(
                self.reviews
                    .iter()
                    .filter(|(_, r)| r.answered.is_none() && !self.goal_over(r.goal))
                    .map(|(id, _)| *id),
            )
            .collect();
        // UUIDv7 sorts by creation time.
        out.sort();
        out
    }

    /// Whether the goal an escalation belongs to is completed or failed:
    /// nothing waits on it any more.
    fn goal_over(&self, goal: Option<GoalContext>) -> bool {
        goal.and_then(|g| self.goals.get(&g.goal_id))
            .is_some_and(|g| g.status.is_final())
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

/// A `network` declaration as an event carries it (D-77): null is not
/// declared, a list is the declared destinations.
pub fn network_of(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|d| d.as_str().map(str::to_owned))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Trust;
    use serde_json::json;

    fn called(scope: &str, root: GoalId, cost: u64) -> Event {
        Event {
            id: EventId::new(),
            seq: 0,
            time_ms: 0,
            event_type: "model.called".into(),
            schema_version: 1,
            goal: Some(GoalContext {
                root_goal_id: root,
                goal_id: root,
                task_id: None,
            }),
            caused_by: None,
            scope: Scope::pack(scope).unwrap(),
            actor: Actor::Kernel,
            trust: Trust::Authoritative,
            payload: json!({ "cost_micros": cost }),
            prev_hash: None,
            hash: None,
        }
    }

    /// D-116: the orchestrator's budget counts only its own use within a
    /// root goal; a pack's counts the whole root goal's, the orchestrator's
    /// included.
    #[test]
    fn the_orchestrator_s_budget_counts_only_its_own_use_in_a_root_goal() {
        let (root, other) = (GoalId::new(), GoalId::new());
        let events = [
            called("notes", root, 5),
            called("notes", root, 5),
            called(crate::config::ORCHESTRATOR, root, 2),
            called(crate::config::ORCHESTRATOR, other, 7),
        ];
        let s = State::replay(&events);
        let own = s.budget_used(root, crate::config::ORCHESTRATOR);
        assert_eq!((own.model_calls, own.spend_micros), (1, 2));
        let pack = s.budget_used(root, "notes");
        assert_eq!((pack.model_calls, pack.spend_micros), (3, 12));
        assert_eq!(
            s.budget_used(GoalId::new(), crate::config::ORCHESTRATOR)
                .model_calls,
            0
        );
    }

    fn after(cause: Option<EventId>, t: &str, scope: &str, root: GoalId, p: Value) -> Event {
        Event {
            event_type: t.into(),
            caused_by: cause,
            payload: p,
            ..called(scope, root, 0)
        }
    }

    /// D-116: the orchestrator a budget stopped is invoked again on the
    /// human's `continue`; that invocation still routes the need it was
    /// routing, so the role waiting on it is resumed.
    #[test]
    fn continue_on_an_orchestrator_hold_keeps_the_need_it_was_routing() {
        let root = GoalId::new();
        let orch = crate::config::ORCHESTRATOR;
        let goal = after(None, "goal.submitted", "notes", root, json!({}));
        let writer = after(
            Some(goal.id),
            "role.invoked",
            "notes",
            root,
            json!({ "role": "w" }),
        );
        let need = after(
            Some(writer.id),
            "task.blocked",
            "notes",
            root,
            json!({ "need": "a code" }),
        );
        let invoked = after(
            Some(need.id),
            "role.invoked",
            orch,
            root,
            json!({ "role": orch }),
        );
        let held = after(
            Some(invoked.id),
            "escalation.raised",
            orch,
            root,
            json!({ "question": "q", "options": ["continue", "stop"],
                    "hold": { "role": orch, "reason": "the budget" } }),
        );
        let answered = after(
            Some(held.id),
            "escalation.answered",
            orch,
            root,
            json!({ "answer": "continue" }),
        );
        let s = State::replay(&[goal, writer, need.clone(), invoked, held, answered.clone()]);
        assert_eq!(s.need_of_trigger(answered.id), Some(need.id));
    }

    /// D-120: an undo may name an action by its proposal, its approval or
    /// its execution, and by nothing else of it.
    #[test]
    fn an_undo_names_an_action_by_its_proposal_approval_or_execution() {
        let root = GoalId::new();
        let invoked = after(
            Some(EventId::new()),
            "role.invoked",
            "notes",
            root,
            json!({ "role": "writer", "attempt": 1 }),
        );
        let proposed = after(
            Some(invoked.id),
            "action.proposed",
            "notes",
            root,
            json!({ "tool": "t", "arguments": {} }),
        );
        let p = proposed.id;
        let classified = after(
            Some(p),
            "action.classified",
            "notes",
            root,
            json!({ "class": 1, "basis": "b" }),
        );
        let approved = after(
            Some(classified.id),
            "action.approved",
            "notes",
            root,
            json!({ "by": "policy" }),
        );
        let executed = after(
            Some(approved.id),
            "action.executed",
            "notes",
            root,
            json!({}),
        );
        let observed = after(
            Some(executed.id),
            "observation.recorded",
            "notes",
            root,
            json!({ "content": "h" }),
        );
        let ids = (classified.id, approved.id, executed.id, observed.id);
        let s = State::replay(&[invoked, proposed, classified, approved, executed, observed]);
        assert_eq!(s.undo_action(p), Some(p));
        assert_eq!(s.undo_action(ids.1), Some(p));
        assert_eq!(s.undo_action(ids.2), Some(p));
        assert_eq!(s.undo_action(ids.0), None);
        assert_eq!(s.undo_action(ids.3), None);
        assert_eq!(s.undo_action(EventId::new()), None);
    }

    /// D-122: a step repeats when its tool, arguments and observation match
    /// an earlier step of the same thread; a new step ends the run; a
    /// failed action is no step; a repeat hold starts the count again.
    #[test]
    fn a_thread_counts_its_steps_in_a_row_that_repeat_an_earlier_one() {
        let root = GoalId::new();
        let mut events = Vec::new();
        let step = |events: &mut Vec<Event>, tool: &str, seen: Option<&str>| {
            let invoked = after(
                Some(EventId::new()),
                "role.invoked",
                "notes",
                root,
                json!({ "role": "w", "attempt": 1 }),
            );
            let proposed = after(
                Some(invoked.id),
                "action.proposed",
                "notes",
                root,
                json!({ "tool": tool, "arguments": { "a": 1 } }),
            );
            let approved = after(
                Some(proposed.id),
                "action.approved",
                "notes",
                root,
                json!({ "by": "policy" }),
            );
            let executed = after(
                Some(approved.id),
                "action.executed",
                "notes",
                root,
                json!({}),
            );
            let last = match seen {
                Some(h) => after(
                    Some(executed.id),
                    "observation.recorded",
                    "notes",
                    root,
                    json!({ "content": h }),
                ),
                None => after(
                    Some(approved.id),
                    "action.failed",
                    "notes",
                    root,
                    json!({ "error": "x" }),
                ),
            };
            let tail: Vec<Event> = if seen.is_some() {
                vec![executed, last]
            } else {
                vec![last]
            };
            events.extend([invoked, proposed, approved]);
            events.extend(tail);
        };
        let run = |events: &[Event]| State::replay(events).repeat_run(root.0);
        step(&mut events, "a", Some("h1"));
        assert_eq!(run(&events), 0);
        step(&mut events, "a", Some("h1"));
        step(&mut events, "a", Some("h1"));
        assert_eq!(run(&events), 2);
        step(&mut events, "a", None);
        assert_eq!(run(&events), 2, "a failed action is no step");
        step(&mut events, "b", Some("h1"));
        assert_eq!(run(&events), 0, "a new step ends the run");
        step(&mut events, "a", Some("h1"));
        step(&mut events, "b", Some("h1"));
        assert_eq!(run(&events), 2, "alternating counts");
        step(&mut events, "a", Some("h2"));
        assert_eq!(run(&events), 0, "another observation is a new step");
        step(&mut events, "a", Some("h2"));
        assert_eq!(run(&events), 1);
        events.push(after(
            None,
            "escalation.raised",
            "notes",
            root,
            json!({
                "question": "q", "options": ["continue", "stop"],
                "hold": { "role": "w", "reason": "r", "repeat": true },
            }),
        ));
        assert_eq!(run(&events), 0, "a repeat hold starts the count again");
        step(&mut events, "a", Some("h2"));
        assert_eq!(run(&events), 1, "still compared with steps before the hold");
    }
}
