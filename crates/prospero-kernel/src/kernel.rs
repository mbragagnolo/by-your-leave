//! The kernel: hook registry, dispatcher, role runtime host, model gateway,
//! action gateway and the human channel's operations.
//!
//! Everything the kernel does is decided from the log. Each hook has a test,
//! "has this event already been handled?", answered from the projection. So
//! after a crash the kernel replays the log, re-queues every event whose
//! handling is incomplete, and carries on: nothing lost, nothing doubled
//! (FR-DSP-2, NFR-REL-1). A model call already in the log is never repeated:
//! a resumed invocation gets the logged response.
//!
//! The dispatcher runs a hook only when a matching event has been appended. When
//! the queue is empty it blocks on its command channel, so an idle kernel does
//! nothing at all (FR-DSP-1, NFR-COST-1).
//!
//! An action goes: `action.proposed` (by a role) -> `action.classified` ->
//! `action.approved` | `action.escalated` | `action.rejected`; an escalation
//! -> `escalation.answered` (by the human) -> approved or rejected; approved ->
//! `action.executed` -> `observation.recorded` (untrusted), or
//! `action.failed`. The outcome wakes the proposing role again.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use crate::clock::Clock;
use crate::config::{Config, RoleConfig};
use crate::gateway::{self, Supervisor};
use crate::human;
use crate::log::{Actor, Event, EventId, EventLog, GoalId, LogError, LogReader, NewEvent, Scope};
use crate::policy::{self, ActionFacts, Decision};
use crate::protocol::human::{
    EscalationView, GoalView, HumanRequest, HumanResponse, PolicyView, StatusView,
};
use crate::protocol::proposal::Proposal;
use crate::protocol::tool::{ToolCall, ToolReply};
use crate::protocol::{
    ActionOutcome, AdapterCall, AdapterReply, AgentToKernel, Context, KernelToAgent, ModelRequest,
    PROTOCOL_VERSION, RoleSpec, Step, ToolSpec,
};
use crate::sandbox::{self, Sandbox};
use crate::services::Services;
use crate::state::{GoalStatus, State};
use crate::tools::Registry;

#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error(transparent)]
    Log(#[from] LogError),
    #[error("{0}")]
    Config(String),
    #[error("agent sandbox: {0}")]
    Sandbox(String),
    #[error("the agent sandbox leaks, so the kernel will not start (NFR-SEC-4). Open routes:\n  {}", .0.join("\n  "))]
    SandboxLeak(Vec<String>),
    #[error("another kernel is already running on {0}")]
    Locked(PathBuf),
    #[error("human channel: {0}")]
    Channel(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Where the kernel finds the binaries it starts.
#[derive(Debug, Clone)]
pub struct KernelOptions {
    pub agent_exe: PathBuf,
    /// Directory against which an adapter `command` without a path resolves.
    pub adapter_dir: PathBuf,
    /// Abort the process at this point. For crash-recovery tests only.
    pub crash: Option<CrashPoint>,
    /// Paths the sandbox is deliberately allowed to read. For the tests that
    /// prove the self-test catches a leak. Never set this in real use.
    pub insecure_test_grants: Vec<PathBuf>,
}

impl KernelOptions {
    /// The agent and adapters sit beside the running executable.
    pub fn beside_current_exe() -> std::io::Result<Self> {
        let dir = std::env::current_exe()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        Ok(Self {
            agent_exe: dir.join(format!("prospero-agent{}", std::env::consts::EXE_SUFFIX)),
            adapter_dir: dir,
            crash: None,
            insecure_test_grants: Vec::new(),
        })
    }
}

/// Abort just before or just after the `nth` append of an event type.
#[derive(Debug, Clone, PartialEq)]
pub struct CrashPoint {
    pub before: bool,
    pub event_type: String,
    pub nth: u32,
}

impl CrashPoint {
    /// Parse `after:<type>:<n>` or `before:<type>:<n>`.
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.splitn(3, ':');
        let when = parts.next()?;
        let event_type = parts.next()?.to_owned();
        let nth = parts.next()?.parse().ok()?;
        Some(Self {
            before: match when {
                "before" => true,
                "after" => false,
                _ => return None,
            },
            event_type,
            nth,
        })
    }
}

/// Counters for observing the kernel from outside, shared across threads.
#[derive(Debug, Clone, Default)]
pub struct Metrics {
    pub hook_invocations: Arc<AtomicU64>,
    /// Calls that actually reached a model adapter.
    pub model_calls: Arc<AtomicU64>,
    /// Times the dispatcher woke up for a command.
    pub wakeups: Arc<AtomicU64>,
}

impl Metrics {
    /// (hook invocations, model calls, wakeups).
    pub fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.hook_invocations.load(Ordering::SeqCst),
            self.model_calls.load(Ordering::SeqCst),
            self.wakeups.load(Ordering::SeqCst),
        )
    }
}

/// Commands to the dispatcher, from the human channel or from code in the
/// same process.
pub enum Command {
    Human {
        request: HumanRequest,
        reply: Sender<HumanResponse>,
    },
    /// A timer has come due, from the clock (FR-DSP-3).
    TimerDue { timer: EventId },
    /// Return from `serve`.
    Shutdown,
}

/// Timer purposes.
const INVOCATION_TIMEOUT: &str = "invocation.timeout";
const ACTION_TIMEOUT: &str = "action.timeout";
const ESCALATION_DEADLINE: &str = "escalation.deadline";

#[derive(Debug, Clone, PartialEq)]
enum Hook {
    /// A configured role, woken by the event types it subscribes to.
    Role(String),
    /// Run a role invocation (on `role.invoked`).
    RunInvocation,
    /// Retry or give up after a rejected proposal (on `role.output_rejected`).
    Retry,
    /// Classify a proposed action (on `action.proposed`).
    Classify,
    /// Ask the policy engine (on `action.classified`).
    Decide,
    /// Run an approved action through its tool (on `action.approved`).
    Execute,
    /// Record what the tool returned as an untrusted observation (on `action.executed`).
    Observe,
    /// Turn the human's answer into approval or rejection (on `escalation.answered`).
    Answer,
    /// Wake the role whose action or question was resolved.
    Continue,
    /// A checker, woken by the work of the role it checks (on `work.produced`).
    Checker(String),
    /// Complete the goal, ask for a revision, or pass the work to the human
    /// (on `check.passed` / `check.failed`).
    Verdict,
    /// Set the deadline of an escalation (on `action.escalated` / `escalation.raised`).
    Deadline,
}

pub struct Kernel {
    // Declared first, so it is dropped first: stop taking requests before
    // anything else goes.
    _channel: Option<human::Server>,
    /// Services the adapters need (D-37). Stopped when the kernel stops.
    services: Services,
    log: EventLog,
    config: Config,
    scope: Scope,
    state: State,
    registry: Registry,
    hooks: Vec<(String, Hook)>,
    queue: VecDeque<(EventId, usize)>,
    sandbox: Sandbox,
    options: KernelOptions,
    metrics: Metrics,
    supervisor: Arc<Supervisor>,
    clock: Clock,
    commands_tx: Sender<Command>,
    commands_rx: Receiver<Command>,
    /// Event streams to front ends. Shared with the channel, which adds to
    /// it without waiting for the dispatcher.
    subscribers: Subscribers,
    appended: std::collections::HashMap<String, u32>,
    _lock: File,
}

impl Kernel {
    /// Open the kernel on `data_dir`: lock it, open the log, prepare and
    /// verify the agent sandbox, load the tool registry, open the human
    /// channel, rebuild state by replay, and queue every event whose handling
    /// was not finished.
    pub fn open(
        data_dir: &Path,
        config: Config,
        options: KernelOptions,
    ) -> Result<Self, KernelError> {
        std::fs::create_dir_all(data_dir)?;
        let lock = lock_dir(data_dir)?;
        let log_path = data_dir.join("log.db");
        let log = EventLog::open(&log_path)?;

        let sandbox = Sandbox::prepare(&options.agent_exe, &data_dir.join("sandbox").join("bin"))
            .map_err(KernelError::Sandbox)?;
        for p in &options.insecure_test_grants {
            sandbox.grant_read(p).map_err(KernelError::Sandbox)?;
        }
        let report =
            sandbox::self_test(&sandbox, &log_path, data_dir).map_err(KernelError::Sandbox)?;
        let open = report.open_routes();
        if !open.is_empty() {
            return Err(KernelError::SandboxLeak(open));
        }

        let services = Services::start(&config.needed_services(), &data_dir.join("services"))
            .map_err(KernelError::Config)?;

        let registry = Registry::load(&config.tool_dirs, &options.adapter_dir)
            .map_err(|e| KernelError::Config(format!("tools: {e}")))?;
        for role in &config.roles {
            for t in &role.tools {
                if registry.get(t).is_none() {
                    return Err(KernelError::Config(format!(
                        "config: role `{}` is granted tool `{t}`, which is not registered",
                        role.name
                    )));
                }
            }
        }

        let mut hooks: Vec<(String, Hook)> = Vec::new();
        for role in &config.roles {
            for t in &role.subscribes {
                hooks.push((t.clone(), Hook::Role(role.name.clone())));
            }
            if role.checks.is_some() {
                hooks.push(("work.produced".into(), Hook::Checker(role.name.clone())));
            }
        }
        for (t, h) in [
            ("role.invoked", Hook::RunInvocation),
            ("role.output_rejected", Hook::Retry),
            ("action.proposed", Hook::Classify),
            ("action.classified", Hook::Decide),
            ("action.approved", Hook::Execute),
            ("action.executed", Hook::Observe),
            ("escalation.answered", Hook::Answer),
            ("observation.recorded", Hook::Continue),
            ("action.failed", Hook::Continue),
            ("action.rejected", Hook::Continue),
            ("escalation.answered", Hook::Continue),
            ("check.passed", Hook::Verdict),
            ("check.failed", Hook::Verdict),
            ("action.escalated", Hook::Deadline),
            ("escalation.raised", Hook::Deadline),
        ] {
            hooks.push((t.into(), h));
        }

        let events = log.read_all()?;
        let state = State::replay(&events);
        let supervisor = Arc::new(Supervisor::default());
        if let Some(reason) = &state.kill_switch {
            supervisor.engage(reason);
        }
        let (commands_tx, commands_rx) = std::sync::mpsc::channel();
        let clock = {
            let tx = std::sync::Mutex::new(commands_tx.clone());
            let sup = supervisor.clone();
            Clock::start(Box::new(move |timer, interrupt| {
                // A process past its deadline is stopped at once, even while
                // the dispatcher is waiting on it; the dispatcher then logs it.
                if let Some(tag) = interrupt {
                    sup.interrupt(tag);
                }
                let _ = tx.lock().unwrap().send(Command::TimerDue { timer });
            }))
        };
        let subscribers = Subscribers::default();
        let channel = human::Server::start(
            &human::pipe_name(data_dir).map_err(KernelError::Channel)?,
            channel_handler(
                commands_tx.clone(),
                supervisor.clone(),
                subscribers.clone(),
                log_path.clone(),
            ),
        )
        .map_err(KernelError::Channel)?;

        let mut kernel = Kernel {
            _channel: Some(channel),
            services,
            scope: config.scope(),
            log,
            config,
            state,
            registry,
            hooks,
            queue: VecDeque::new(),
            sandbox,
            options,
            metrics: Metrics::default(),
            supervisor,
            clock,
            commands_tx,
            commands_rx,
            subscribers,
            appended: Default::default(),
            _lock: lock,
        };
        kernel.register_tools()?;
        kernel.warn_about_config()?;
        // Timers survive restarts: arm every one that has not fired.
        let pending: Vec<(EventId, i64, Option<EventId>)> = kernel
            .state
            .timers
            .iter()
            .filter(|(_, t)| t.fired.is_none())
            .map(|(id, t)| (*id, t.fires_at_ms, interrupt_tag(&t.purpose, t.subject)))
            .collect();
        for (id, at, tag) in pending {
            kernel.clock.arm(id, at, tag);
        }
        for e in &events {
            kernel.enqueue(e);
        }
        Ok(kernel)
    }

    /// FR-ROLE-7: a checker on the same model as the role it checks shares its
    /// blind spots. Allowed, but logged.
    fn warn_about_config(&mut self) -> Result<(), KernelError> {
        let mut warnings = Vec::new();
        for c in &self.config.roles {
            let Some(checked) = &c.checks else { continue };
            let Some(doer) = self.config.role(checked) else {
                continue;
            };
            let (adapter, model) = self.config.model_identity(&c.model);
            if (adapter.clone(), model.clone()) == self.config.model_identity(&doer.model) {
                warnings.push(format!(
                    "checker `{}` runs on the same model as `{}` ({adapter}: {model}), so it \
                     shares its blind spots (D-13)",
                    c.name, doer.name
                ));
            }
        }
        for message in warnings {
            if !self.state.warnings.contains(&message) {
                self.append(NewEvent::new(
                    "config.warning",
                    self.scope.clone(),
                    Actor::Kernel,
                    json!({ "code": "checker_same_model", "message": message }),
                ))?;
            }
        }
        Ok(())
    }

    /// Whether the goal is over: completed, failed, or produced with no
    /// checker to pass.
    pub fn goal_finished(&self, goal: GoalId) -> bool {
        match self.state.goals.get(&goal).map(|g| &g.status) {
            Some(GoalStatus::Completed { .. } | GoalStatus::Failed { .. }) => true,
            Some(GoalStatus::Produced { work }) => {
                let author = self.state.works.get(work).map(|w| w.0.as_str());
                author.is_none_or(|a| self.config.checkers_of(a).next().is_none())
            }
            _ => false,
        }
    }

    /// Set a timer for `subject`, once, and arm the clock.
    fn set_timer(
        &mut self,
        subject: &Event,
        purpose: &str,
        delay_s: u64,
    ) -> Result<(), KernelError> {
        if self.state.timer_for(subject.id, purpose).is_some() {
            return Ok(());
        }
        let fires_at = self.clock.after(delay_s.saturating_mul(1000));
        let timer = self.append(kernel_event(
            subject,
            "timer.set",
            json!({
                "timer_id": uuid::Uuid::now_v7().to_string(),
                "fires_at_ms": fires_at,
                "purpose": purpose,
            }),
        ))?;
        self.clock
            .arm(timer.id, fires_at, interrupt_tag(purpose, Some(subject.id)));
        Ok(())
    }

    /// The timer that stopped `subject` has fired: log it and the timeout.
    fn log_timeout(&mut self, subject: EventId, purpose: &str) -> Result<(), KernelError> {
        let Some((set_id, t)) = self.state.timer_for(subject, purpose) else {
            return Ok(());
        };
        if t.fired.is_some() {
            return Ok(());
        }
        let timer_id = t.timer_id.clone();
        let Some(set) = self.log.get(set_id)? else {
            return Ok(());
        };
        let fired = self.append(kernel_event(
            &set,
            "timer.fired",
            json!({ "timer_id": timer_id }),
        ))?;
        self.append(kernel_event(
            &fired,
            "task.timed_out",
            json!({ "timer_id": timer_id }),
        ))?;
        Ok(())
    }

    /// Log each registered tool once per adapter version.
    fn register_tools(&mut self) -> Result<(), KernelError> {
        let tools: Vec<(String, String)> = self
            .registry
            .tools
            .values()
            .map(|t| {
                (
                    t.name.clone(),
                    self.registry.adapters[&t.adapter].version.clone(),
                )
            })
            .collect();
        for (name, version) in tools {
            if self.state.tools.get(&name) != Some(&version) {
                self.append(NewEvent::new(
                    "tool.registered",
                    Scope::Kernel,
                    Actor::Kernel,
                    json!({ "name": name, "version": version }),
                ))?;
            }
        }
        Ok(())
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn log(&self) -> &EventLog {
        &self.log
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics.clone()
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// (name, process id) of each service this kernel started (D-37).
    pub fn services_started(&self) -> Vec<(String, u32)> {
        self.services.started()
    }

    /// A sender for commands to this kernel, for code in the same process.
    pub fn commands(&self) -> Sender<Command> {
        self.commands_tx.clone()
    }

    /// Append a goal from the goal-setter.
    pub fn submit_goal(&mut self, description: &str) -> Result<GoalId, KernelError> {
        let goal = GoalId::new();
        self.append(
            NewEvent::new(
                "goal.submitted",
                self.scope.clone(),
                Actor::Human,
                json!({ "description": description }),
            )
            .in_goal(goal, goal),
        )?;
        Ok(goal)
    }

    /// Handle queued events until there are none.
    pub fn run_until_idle(&mut self) -> Result<(), KernelError> {
        while let Some((id, hook)) = self.queue.pop_front() {
            let Some(event) = self.log.get(id)? else {
                continue;
            };
            if self.handled(&self.hooks[hook].1, &event) {
                continue;
            }
            self.metrics.hook_invocations.fetch_add(1, Ordering::SeqCst);
            match self.hooks[hook].1.clone() {
                Hook::Role(name) => self.start_role(&name, &event)?,
                Hook::RunInvocation => self.run_invocation(&event)?,
                Hook::Retry => self.retry(&event)?,
                Hook::Classify => self.classify(&event)?,
                Hook::Decide => self.decide(&event)?,
                Hook::Execute => self.execute(&event)?,
                Hook::Observe => self.observe(&event)?,
                Hook::Answer => self.apply_answer(&event)?,
                Hook::Continue => self.continue_role(&event)?,
                Hook::Checker(name) => self.start_role(&name, &event)?,
                Hook::Verdict => self.verdict(&event)?,
                Hook::Deadline => {
                    let after = self.config.deadlines.escalation_s;
                    self.set_timer(&event, ESCALATION_DEADLINE, after)?
                }
            }
        }
        Ok(())
    }

    /// Process work, then block until a command arrives. After each round of
    /// work, `stop` decides whether to return. Nothing here wakes on a timer.
    pub fn serve(&mut self, mut stop: impl FnMut(&Kernel) -> bool) -> Result<(), KernelError> {
        loop {
            self.run_until_idle()?;
            if stop(self) {
                return Ok(());
            }
            let Ok(command) = self.commands_rx.recv() else {
                return Ok(());
            };
            self.metrics.wakeups.fetch_add(1, Ordering::SeqCst);
            match command {
                Command::Human { request, reply } => {
                    let response = self.handle_human(request);
                    let _ = reply.send(response);
                }
                Command::TimerDue { timer } => self.timer_due(timer)?,
                Command::Shutdown => return Ok(()),
            }
        }
    }

    /// A timer from the clock. Deadlines of invocations and actions were
    /// handled where the work stopped; an escalation's deadline is handled
    /// here (D-36). A timer whose subject is settled does nothing.
    fn timer_due(&mut self, timer: EventId) -> Result<(), KernelError> {
        let Some(t) = self.state.timers.get(&timer).cloned() else {
            return Ok(());
        };
        if t.fired.is_some() || t.purpose != ESCALATION_DEADLINE {
            return Ok(());
        }
        let Some(subject) = t.subject else {
            return Ok(());
        };
        let s = &self.state;
        let action = s
            .actions
            .iter()
            .find(|(_, a)| a.escalated == Some(subject))
            .map(|(id, a)| (*id, a.answered.is_some() || a.rejected.is_some()));
        let waiting = match action {
            Some((_, settled)) => !settled,
            None => {
                s.questions
                    .get(&subject)
                    .is_some_and(|q| q.answered.is_none())
                    || s.reviews
                        .get(&subject)
                        .is_some_and(|r| r.answered.is_none())
            }
        };
        if !waiting {
            return Ok(());
        }
        let Some(set) = self.log.get(timer)? else {
            return Ok(());
        };
        let fired = self.append(kernel_event(
            &set,
            "timer.fired",
            json!({ "timer_id": t.timer_id }),
        ))?;
        let hours = self.config.deadlines.escalation_s as f64 / 3600.0;
        let reason = format!("no answer from the human within {hours} hours (D-36)");
        if action.is_some() {
            self.append(kernel_event(
                &fired,
                "action.rejected",
                json!({ "by": "policy", "reason": reason }),
            ))?;
        } else {
            self.append(kernel_event(
                &fired,
                "goal.failed",
                json!({ "reason": reason }),
            ))?;
        }
        Ok(())
    }

    // -- dispatch ----------------------------------------------------------

    fn append(&mut self, new: NewEvent) -> Result<Event, KernelError> {
        let n = self.appended.entry(new.event_type.clone()).or_default();
        *n += 1;
        let n = *n;
        self.maybe_crash(true, &new.event_type, n);
        let event = self.log.append(new)?;
        self.state.apply(&event);
        self.maybe_crash(false, &event.event_type, n);
        self.enqueue(&event);
        self.subscribers.publish(&event);
        Ok(event)
    }

    fn maybe_crash(&self, before: bool, event_type: &str, n: u32) {
        if let Some(c) = &self.options.crash
            && c.before == before
            && c.event_type == event_type
            && c.nth == n
        {
            std::process::abort();
        }
    }

    fn enqueue(&mut self, event: &Event) {
        if event.scope != self.scope {
            return;
        }
        for (i, (event_type, _)) in self.hooks.iter().enumerate() {
            if *event_type == event.event_type {
                self.queue.push_back((event.id, i));
            }
        }
    }

    /// Whether `hook` has already handled `event`, judged from the log alone.
    fn handled(&self, hook: &Hook, event: &Event) -> bool {
        let s = &self.state;
        let action = || s.action_of.get(&event.id).and_then(|a| s.actions.get(a));
        match hook {
            Hook::Role(name) => s.started.contains(&(event.id, name.clone())),
            Hook::RunInvocation => s.invocations.get(&event.id).is_none_or(|i| {
                i.outcome.is_some()
                    || i.goal
                        .and_then(|g| s.goals.get(&g.goal_id))
                        .is_some_and(|g| matches!(g.status, GoalStatus::Failed { .. }))
            }),
            Hook::Retry => s.handled_rejections.contains(&event.id),
            Hook::Classify => action().is_none_or(|a| a.classified.is_some()),
            Hook::Decide => action().is_none_or(|a| {
                a.approved.is_some() || a.rejected.is_some() || a.escalated.is_some()
            }),
            // While the kill switch is engaged an approved action waits; it is
            // queued again on release.
            Hook::Execute => {
                self.supervisor.is_engaged()
                    || action().is_none_or(|a| a.executed.is_some() || a.failed.is_some())
            }
            Hook::Observe => action().is_none_or(|a| a.observation.is_some()),
            Hook::Answer => match action() {
                Some(a) => a.approved.is_some() || a.rejected.is_some(),
                None => !event.caused_by.is_some_and(|c| {
                    s.reviews.contains_key(&c)
                        && event
                            .goal
                            .and_then(|g| s.goals.get(&g.goal_id))
                            .is_some_and(|g| !g.status.is_final())
                }),
            },
            Hook::Continue => {
                s.consumed.contains(&event.id)
                    || (event.event_type == "escalation.answered"
                        && !event
                            .caused_by
                            .is_some_and(|c| s.questions.contains_key(&c)))
            }
            Hook::Checker(name) => {
                let checked = self.config.role(name).and_then(|r| r.checks.as_deref());
                let author = s.works.get(&event.id).map(|w| w.0.as_str());
                author != checked || s.started.contains(&(event.id, name.clone()))
            }
            Hook::Verdict => s.checks.get(&event.id).is_none_or(|c| c.followed),
            Hook::Deadline => {
                // Only a role's question, a review or an action escalation.
                let relevant = event.event_type == "action.escalated"
                    || s.questions.contains_key(&event.id)
                    || s.reviews.contains_key(&event.id);
                !relevant || s.timer_for(event.id, ESCALATION_DEADLINE).is_some()
            }
        }
    }

    fn hook_index(&self, hook: &Hook) -> usize {
        self.hooks
            .iter()
            .position(|(_, h)| h == hook)
            .expect("kernel hook is registered")
    }

    // -- roles -------------------------------------------------------------

    fn start_role(&mut self, role: &str, trigger: &Event) -> Result<(), KernelError> {
        self.append(kernel_event(
            trigger,
            "role.invoked",
            json!({ "role": role, "attempt": 1 }),
        ))?;
        Ok(())
    }

    fn retry(&mut self, rejection: &Event) -> Result<(), KernelError> {
        let Some(inv) = rejection
            .caused_by
            .and_then(|c| self.state.invocations.get(&c))
            .cloned()
        else {
            return Ok(());
        };
        if inv.attempt < self.config.max_attempts {
            self.append(kernel_event(
                rejection,
                "role.invoked",
                json!({ "role": inv.role, "attempt": inv.attempt + 1 }),
            ))?;
        } else {
            let last = rejection.payload["reasons"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            let reason = format!(
                "role `{}` was rejected {} times; last reasons: {last}",
                inv.role, inv.attempt
            );
            self.append(kernel_event(
                rejection,
                "goal.failed",
                json!({ "reason": reason }),
            ))?;
        }
        Ok(())
    }

    /// Wake the role whose action or question has been resolved, unless the
    /// goal is finished or has used up its invocations.
    fn continue_role(&mut self, event: &Event) -> Result<(), KernelError> {
        let s = &self.state;
        let (role, goal) = if event.event_type == "escalation.answered" {
            match event.caused_by.and_then(|c| s.questions.get(&c)) {
                Some(q) => (q.role.clone(), q.goal),
                None => return Ok(()),
            }
        } else {
            match s.action_of.get(&event.id).and_then(|a| s.actions.get(a)) {
                Some(a) => (a.role.clone(), a.goal),
                None => return Ok(()),
            }
        };
        let Some(goal) = goal else { return Ok(()) };
        if self.goal_finished(goal.goal_id) {
            return Ok(());
        }
        self.invoke_again(event, &role, goal)
    }

    /// Invoke `role` again toward `goal`, caused by `event`, unless the goal
    /// has used up its invocations or a budget.
    fn invoke_again(
        &mut self,
        event: &Event,
        role: &str,
        goal: crate::log::GoalContext,
    ) -> Result<(), KernelError> {
        let s = &self.state;
        let used = s.goal_invocations.get(&goal.goal_id).copied().unwrap_or(0);
        let budgets = s.budgets(self.scope.as_str());
        let spent = s.used(goal.root_goal_id);
        let stop = if used >= self.config.max_invocations_per_goal {
            Some(format!(
                "the goal used its {} role invocations without finishing",
                self.config.max_invocations_per_goal
            ))
        } else {
            policy::model_call_refused(spent, budgets)
                .or_else(|| policy::action_refused(spent, budgets))
                .map(|r| format!("stopped: {r}"))
        };
        if let Some(reason) = stop {
            self.append(kernel_event(
                event,
                "goal.failed",
                json!({ "reason": reason }),
            ))?;
        } else {
            self.append(kernel_event(
                event,
                "role.invoked",
                json!({ "role": role, "attempt": 1 }),
            ))?;
        }
        Ok(())
    }

    /// Run one role invocation in a fresh sandboxed agent process.
    fn run_invocation(&mut self, invoked: &Event) -> Result<(), KernelError> {
        let inv = self.state.invocations[&invoked.id].clone();
        let Some(role) = self.config.role(&inv.role).cloned() else {
            return self.reject(
                invoked,
                &inv.role,
                inv.attempt,
                vec![format!("role `{}` is not configured", inv.role)],
            );
        };
        let context = self.assemble_context(invoked.id, &role)?;
        let deadline = self.config.deadlines.invocation_s;
        self.set_timer(invoked, INVOCATION_TIMEOUT, deadline)?;
        let mut agent = match self.sandbox.spawn() {
            Ok(a) => a,
            Err(e) => {
                return self.reject(
                    invoked,
                    &role.name,
                    inv.attempt,
                    vec![format!("could not start the agent process: {e}")],
                );
            }
        };
        let tools = role
            .tools
            .iter()
            .filter_map(|t| self.registry.get(t))
            .map(|t| ToolSpec {
                name: t.name.clone(),
                description: t.description.clone(),
                input_schema: t.input_schema.clone(),
            })
            .collect();
        let invoke = KernelToAgent::Invoke {
            protocol: PROTOCOL_VERSION,
            role: RoleSpec {
                name: role.name.clone(),
                instructions: role.instructions.clone(),
                output_schema: role.work_schema(),
                tools,
            },
            context,
        };
        let supervisor = self.supervisor.clone();
        let guard = supervisor.watch_agent(invoked.id, agent.killer());
        if let Err(e) = agent.send(&invoke) {
            drop(guard);
            return self.reject(
                invoked,
                &role.name,
                inv.attempt,
                vec![format!("could not reach the agent process: {e}")],
            );
        }

        let mut calls = 0usize;
        let mut model_version = String::new();
        let mut refused = None;
        let outcome: Result<Value, Vec<String>> = loop {
            match agent.recv() {
                Some(AgentToKernel::ModelRequest { request }) => {
                    if calls >= self.config.max_model_calls_per_invocation as usize {
                        break Err(vec![format!(
                            "more than {} model calls in one invocation",
                            self.config.max_model_calls_per_invocation
                        )]);
                    }
                    let Some((reply, version)) = self.model_call(invoked, &role, calls, request)?
                    else {
                        refused = self.call_refusal(invoked);
                        break Err(vec!["a budget refused the model call".into()]);
                    };
                    if !version.is_empty() {
                        model_version = version;
                    }
                    calls += 1;
                    if agent.send(&reply).is_err() {
                        break Err(vec!["the agent process stopped during a model call".into()]);
                    }
                }
                Some(AgentToKernel::Proposal { output }) => break Ok(output),
                Some(AgentToKernel::NoProposal { reason }) => break Err(vec![reason]),
                Some(AgentToKernel::ProbeResults { .. }) | None => {
                    break Err(vec!["the agent process ended without a proposal".into()]);
                }
            }
        };
        drop(guard);
        agent.finish();

        if let Some(reason) = refused {
            // FR-MOD-5: the call was refused before it was made, and why is logged.
            self.append(kernel_event(
                invoked,
                "goal.failed",
                json!({ "reason": format!("model call refused: {reason}") }),
            ))?;
            return Ok(());
        }
        if self.supervisor.timed_out(invoked.id) {
            self.log_timeout(invoked.id, INVOCATION_TIMEOUT)?;
            return self.reject(
                invoked,
                &role.name,
                inv.attempt,
                vec![format!(
                    "the invocation did not finish within its {} s deadline",
                    self.config.deadlines.invocation_s
                )],
            );
        }

        let proposal = outcome.and_then(|o| Proposal::parse(&o).map_err(|e| vec![e]));
        let actor = self.role_actor(&role, &model_version);
        match proposal {
            Ok(Proposal::Work(output)) => match validate(&role.work_schema(), &output) {
                Ok(()) if role.checks.is_some() => self.record_verdict(invoked, actor, &output),
                Ok(()) => self.accept(invoked, actor, &output),
                Err(reasons) => self.reject(invoked, &role.name, inv.attempt, reasons),
            },
            Ok(Proposal::Action { tool, arguments }) => {
                self.append(role_event(
                    invoked,
                    actor,
                    "action.proposed",
                    json!({ "tool": tool, "arguments": arguments }),
                ))?;
                Ok(())
            }
            Ok(Proposal::Question { text, options }) => {
                self.append(role_event(
                    invoked,
                    actor,
                    "escalation.raised",
                    json!({ "question": text, "options": options }),
                ))?;
                Ok(())
            }
            Err(reasons) => self.reject(invoked, &role.name, inv.attempt, reasons),
        }
    }

    fn role_actor(&self, role: &RoleConfig, model_version: &str) -> Actor {
        let model = self.config.models[&role.model].settings["model"]
            .as_str()
            .unwrap_or(&role.model)
            .to_owned();
        Actor::Role {
            name: role.name.clone(),
            model,
            model_version: if model_version.is_empty() {
                "none".into()
            } else {
                model_version.into()
            },
            skills: vec![],
        }
    }

    /// The context for an invocation, from the log and projection alone
    /// (FR-ROLE-2). No identifiers or times, so equal histories give equal bytes.
    fn assemble_context(
        &self,
        invocation: EventId,
        role: &RoleConfig,
    ) -> Result<Context, KernelError> {
        let inv = &self.state.invocations[&invocation];
        let trigger = self.log.get(inv.trigger)?;
        let goal = inv
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .map(|g| g.description.clone());
        let mut history = Vec::new();
        let steps = inv
            .goal
            .and_then(|g| self.state.steps.get(&g.goal_id))
            .cloned()
            .unwrap_or_default();
        for id in steps {
            if let Some(a) = self.state.actions.get(&id) {
                let outcome = if let Some((_, hash)) = &a.observation {
                    ActionOutcome::Executed {
                        result: self.log.get_json(hash)?.unwrap_or(Value::Null),
                    }
                } else if let Some((_, error)) = &a.failed {
                    ActionOutcome::Failed {
                        error: error.clone(),
                    }
                } else if let Some((_, by, reason)) = &a.rejected {
                    ActionOutcome::Rejected {
                        by: by.clone(),
                        reason: reason.clone(),
                    }
                } else {
                    ActionOutcome::Waiting
                };
                history.push(Step::Action {
                    tool: a.tool.clone(),
                    arguments: a.arguments.clone(),
                    outcome,
                });
            } else if let Some(q) = self.state.questions.get(&id) {
                history.push(Step::Question {
                    text: q.text.clone(),
                    options: q.options.clone(),
                    answer: q.answered.as_ref().map(|(_, a)| a.clone()),
                });
            } else if let Some((author, hash)) = self.state.works.get(&id) {
                history.push(Step::Work {
                    role: author.clone(),
                    output: self.log.get_json(hash)?.unwrap_or(Value::Null),
                });
            } else if let Some(c) = self.state.checks.get(&id) {
                history.push(Step::Check {
                    checker: c.checker.clone(),
                    passed: c.passed,
                    reasons: c.reasons.clone(),
                });
            }
        }
        // A checker is given the work to check: the goal's latest.
        let work = match role.checks {
            Some(_) => match inv
                .goal
                .and_then(|g| self.state.latest_work.get(&g.goal_id))
                .and_then(|w| self.state.works.get(w))
            {
                Some((_, hash)) => self.log.get_json(hash)?,
                None => None,
            },
            None => None,
        };
        Ok(Context {
            goal,
            trigger_type: trigger
                .as_ref()
                .map(|t| t.event_type.clone())
                .unwrap_or_default(),
            trigger_payload: trigger.map(|t| t.payload).unwrap_or(Value::Null),
            previous_rejections: self.state.previous_rejections(invocation),
            history,
            work,
        })
    }

    /// Why a budget refuses the next model call of this invocation's goal.
    fn call_refusal(&self, invoked: &Event) -> Option<String> {
        let goal = invoked.goal?;
        policy::model_call_refused(
            self.state.used(goal.root_goal_id),
            self.state.budgets(self.scope.as_str()),
        )
    }

    /// One model call through the gateway, logged in full (FR-MOD-3). If the
    /// log already holds call number `index` of this invocation with the same
    /// request, its response is returned and no model is called again.
    /// `None`: a budget refuses the call (FR-MOD-5), and it is not made.
    fn model_call(
        &mut self,
        invoked: &Event,
        role: &RoleConfig,
        index: usize,
        request: ModelRequest,
    ) -> Result<Option<(KernelToAgent, String)>, KernelError> {
        let binding = self.config.models[&role.model].clone();
        let request_doc = json!({
            "adapter": binding.adapter,
            "settings": binding.settings,
            "request": request,
        });
        let request_hash = self.log.put_json(&request_doc)?;

        let recorded = self.state.invocations[&invoked.id]
            .model_calls
            .get(index)
            .cloned();
        if let Some(rec) = recorded
            && rec.request == request_hash
            && let Some(doc) = self.log.get_json(&rec.response)?
        {
            return Ok(Some((reply_from_response_doc(&doc), rec.model_version)));
        }
        if self.call_refusal(invoked).is_some() {
            return Ok(None);
        }

        let adapter = &self.config.adapters[&binding.adapter];
        let command = resolve(&self.options.adapter_dir, &adapter.command);
        self.metrics.model_calls.fetch_add(1, Ordering::SeqCst);
        let reply = gateway::call(
            &command,
            &AdapterCall {
                protocol: PROTOCOL_VERSION,
                settings: binding.settings.clone(),
                request,
            },
            &self.supervisor,
            invoked.id,
        );
        let model = binding.settings["model"]
            .as_str()
            .unwrap_or(&role.model)
            .to_owned();
        let (response_doc, mut payload, version) = match &reply {
            AdapterReply::Ok { exchange } => {
                let r = &exchange.response;
                (
                    json!({
                        "provider_request": exchange.provider_request,
                        "provider_response": exchange.provider_response,
                        "response": r,
                    }),
                    json!({
                        "model_version": r.model_version,
                        "input_tokens": r.input_tokens,
                        "output_tokens": r.output_tokens,
                        "cost_micros": binding.price.cost_micros(r.input_tokens, r.output_tokens),
                        "latency_ms": exchange.latency_ms,
                    }),
                    r.model_version.clone(),
                )
            }
            AdapterReply::Error { error } => (
                json!({
                    "provider_request": error.provider_request,
                    "provider_response": error.provider_response,
                    "error": error,
                }),
                json!({
                    "model_version": "none",
                    "input_tokens": 0,
                    "output_tokens": 0,
                    "cost_micros": 0,
                    "latency_ms": error.latency_ms,
                    "error": format!("{}: {}", error.kind, error.message),
                }),
                String::new(),
            ),
        };
        let response_hash = self.log.put_json(&response_doc)?;
        payload["model"] = json!(model);
        payload["request"] = json!(request_hash);
        payload["response"] = json!(response_hash);
        self.append(kernel_event(invoked, "model.called", payload))?;
        Ok(Some((reply_from_response_doc(&response_doc), version)))
    }

    fn accept(&mut self, invoked: &Event, actor: Actor, output: &Value) -> Result<(), KernelError> {
        let hash = self.log.put_json(output)?;
        let mut payload = json!({ "output": hash });
        if let Some(summary) = output["summary"].as_str().filter(|s| !s.is_empty()) {
            payload["summary"] = json!(summary);
        }
        self.append(role_event(invoked, actor, "work.produced", payload))?;
        Ok(())
    }

    /// A checker's verdict (FR-ROLE-7): `check.passed` or `check.failed`, from
    /// the checker, as a proposal like any other role output.
    fn record_verdict(
        &mut self,
        invoked: &Event,
        actor: Actor,
        verdict: &Value,
    ) -> Result<(), KernelError> {
        let checker = match &actor {
            Actor::Role { name, .. } => name.clone(),
            _ => String::new(),
        };
        let (event_type, payload) = if verdict["passed"] == true {
            ("check.passed", json!({ "criterion": checker }))
        } else {
            let reasons: Vec<&str> = verdict["reasons"]
                .as_array()
                .map(|a| a.iter().filter_map(|r| r.as_str()).collect())
                .unwrap_or_default();
            let reason = if reasons.is_empty() {
                "the checker gave no reason".to_owned()
            } else {
                reasons.join("; ")
            };
            (
                "check.failed",
                json!({ "criterion": checker, "reason": reason }),
            )
        };
        self.append(role_event(invoked, actor, event_type, payload))?;
        Ok(())
    }

    /// After a verdict: complete the goal, ask the author for a revision, or,
    /// after too many failed checks, pass the work to the human (D-36).
    fn verdict(&mut self, check: &Event) -> Result<(), KernelError> {
        let Some(goal) = check.goal else {
            return Ok(());
        };
        if self
            .state
            .goals
            .get(&goal.goal_id)
            .is_some_and(|g| g.status.is_final())
        {
            return Ok(());
        }
        let work = self.state.latest_work.get(&goal.goal_id).copied();
        let author = work
            .and_then(|w| self.state.works.get(&w))
            .map(|w| w.0.clone())
            .unwrap_or_default();
        if check.event_type == "check.passed" {
            let summary = work
                .and_then(|w| self.log.get(w).ok().flatten())
                .and_then(|w| w.payload["summary"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("work by `{author}` passed its check"));
            self.append(kernel_event(
                check,
                "goal.completed",
                json!({ "summary": summary }),
            ))?;
            return Ok(());
        }
        let failed = self
            .state
            .failed_checks
            .get(&goal.goal_id)
            .copied()
            .unwrap_or(0);
        if failed < self.config.max_failed_checks {
            return self.invoke_again(check, &author, goal);
        }
        let question = format!(
            "The work by `{author}` failed its check {failed} times. Last reasons: {}. \
             Approve it as it is, or reject it?",
            check.payload["reason"].as_str().unwrap_or("none given")
        );
        let mut new = NewEvent::new(
            "escalation.raised",
            check.scope.clone(),
            Actor::Kernel,
            json!({ "question": question, "options": ["approve", "reject"] }),
        )
        .caused_by(check.id);
        new.goal = check.goal;
        self.append(new)?;
        Ok(())
    }

    fn reject(
        &mut self,
        invoked: &Event,
        role: &str,
        attempt: u32,
        reasons: Vec<String>,
    ) -> Result<(), KernelError> {
        self.append(kernel_event(
            invoked,
            "role.output_rejected",
            json!({ "role": role, "attempt": attempt, "reasons": reasons }),
        ))?;
        Ok(())
    }

    // -- the action gateway --------------------------------------------------

    /// Assign the class (FR-ACT-2 to FR-ACT-5). It comes from the tool's
    /// declaration and, where the declaration says so, from the adapter's
    /// reading of the arguments. Never from the role (invariant 7).
    fn classify(&mut self, proposed: &Event) -> Result<(), KernelError> {
        let a = self.state.actions[&proposed.id].clone();
        let (class, basis) = match self.registry.get(&a.tool) {
            None => (3, format!("there is no tool `{}`", a.tool)),
            Some(t) => {
                let errors = argument_errors(&t.input_schema, &a.arguments);
                match t.class {
                    None => (
                        3,
                        format!(
                            "`{}` declares no class, so it is class 3 (FR-ACT-4)",
                            t.name
                        ),
                    ),
                    Some(base) if !errors.is_empty() => (
                        (base + 1).min(3),
                        format!(
                            "the arguments do not match the input schema, so one class above \
                             the declared class {base} (FR-ACT-5)"
                        ),
                    ),
                    Some(base) if !t.class_from_arguments => {
                        (base, format!("declared class of `{}`", t.name))
                    }
                    Some(base) => {
                        let adapter = self.registry.adapters[&t.adapter].clone();
                        let reply = gateway::call_tool(
                            &adapter.command,
                            &ToolCall {
                                protocol: PROTOCOL_VERSION,
                                op: "classify".into(),
                                tool: t.name.clone(),
                                arguments: a.arguments.clone(),
                                settings: self.tool_settings(&adapter.name),
                                approved_class: None,
                                action: None,
                            },
                            &self.supervisor,
                            proposed.id,
                        );
                        match reply {
                            ToolReply::Classified { class, basis } if class <= 3 => {
                                if class >= base {
                                    (class, basis)
                                } else {
                                    (
                                        base,
                                        format!("{basis}; raised to the declared class {base}"),
                                    )
                                }
                            }
                            ToolReply::Error { message } => (
                                (base + 1).min(3),
                                format!(
                                    "the class could not be determined ({message}), so one \
                                     class above the declared class {base} (FR-ACT-5)"
                                ),
                            ),
                            other => (
                                (base + 1).min(3),
                                format!(
                                    "the adapter gave no usable class ({other:?}), so one class \
                                     above the declared class {base} (FR-ACT-5)"
                                ),
                            ),
                        }
                    }
                }
            }
        };
        self.append(kernel_event(
            proposed,
            "action.classified",
            json!({ "class": class, "basis": basis }),
        ))?;
        Ok(())
    }

    /// Ask the policy engine (FR-ACT-6).
    fn decide(&mut self, classified: &Event) -> Result<(), KernelError> {
        let id = self.state.action_of[&classified.id];
        let a = self.state.actions[&id].clone();
        let tool = self.registry.get(&a.tool);
        let facts = ActionFacts {
            tool: &a.tool,
            role: &a.role,
            tool_known: tool.is_some(),
            granted: self
                .config
                .role(&a.role)
                .is_some_and(|r| r.tools.contains(&a.tool)),
            argument_errors: tool
                .map(|t| argument_errors(&t.input_schema, &a.arguments))
                .unwrap_or_default(),
            class: a.classified.as_ref().map_or(3, |c| c.1),
            over_budget: a.goal.and_then(|g| {
                policy::action_refused(
                    self.state.used(g.root_goal_id),
                    self.state.budgets(self.scope.as_str()),
                )
            }),
        };
        let (event_type, payload) =
            match policy::decide(&facts, self.state.threshold(self.scope.as_str())) {
                Decision::Execute => ("action.approved", json!({ "by": "policy" })),
                Decision::Escalate(reason) => ("action.escalated", json!({ "reason": reason })),
                Decision::Reject(reason) => (
                    "action.rejected",
                    json!({ "by": "policy", "reason": reason }),
                ),
            };
        self.append(kernel_event(classified, event_type, payload))?;
        Ok(())
    }

    /// Run an approved action through its tool adapter. Waits while the kill
    /// switch is engaged.
    fn execute(&mut self, approved: &Event) -> Result<(), KernelError> {
        let id = self.state.action_of[&approved.id];
        let a = self.state.actions[&id].clone();
        let Some(adapter) = self.registry.adapter_of(&a.tool).cloned() else {
            self.append(kernel_event(
                approved,
                "action.failed",
                json!({ "error": format!("tool `{}` is no longer registered", a.tool) }),
            ))?;
            return Ok(());
        };
        let deadline = self.config.deadlines.action_s;
        self.set_timer(approved, ACTION_TIMEOUT, deadline)?;
        let started = Instant::now();
        let reply = gateway::call_tool(
            &adapter.command,
            &ToolCall {
                protocol: PROTOCOL_VERSION,
                op: "execute".into(),
                tool: a.tool.clone(),
                arguments: a.arguments.clone(),
                settings: self.tool_settings(&adapter.name),
                approved_class: a.classified.as_ref().map(|c| c.1),
                action: Some(id.to_string()),
            },
            &self.supervisor,
            approved.id,
        );
        let duration_ms = started.elapsed().as_millis() as u64;
        match reply {
            ToolReply::Executed { result } => {
                let output = self.log.put_json(&result)?;
                self.append(kernel_event(
                    approved,
                    "action.executed",
                    json!({ "duration_ms": duration_ms, "output": output }),
                ))?;
            }
            ToolReply::Error { message } => {
                if self.supervisor.timed_out(approved.id) {
                    self.log_timeout(approved.id, ACTION_TIMEOUT)?;
                } else if self.supervisor.is_engaged() {
                    self.log_kill_switch()?;
                }
                self.append(kernel_event(
                    approved,
                    "action.failed",
                    json!({ "error": message }),
                ))?;
            }
            ToolReply::Classified { .. } => {
                self.append(kernel_event(
                    approved,
                    "action.failed",
                    json!({ "error": "the adapter answered an execute request with a class" }),
                ))?;
            }
        }
        Ok(())
    }

    /// What the tool returned enters the log as an untrusted observation, from
    /// the tool (FR-ACT-7, invariant 10).
    fn observe(&mut self, executed: &Event) -> Result<(), KernelError> {
        let id = self.state.action_of[&executed.id];
        let tool = self.state.actions[&id].tool.clone();
        let mut new = NewEvent::new(
            "observation.recorded",
            executed.scope.clone(),
            Actor::Tool { name: tool },
            json!({ "content": executed.payload["output"] }),
        )
        .caused_by(executed.id);
        new.goal = executed.goal;
        self.append(new)?;
        Ok(())
    }

    fn apply_answer(&mut self, answered: &Event) -> Result<(), KernelError> {
        let review = answered
            .caused_by
            .is_some_and(|c| self.state.reviews.contains_key(&c));
        if review {
            let note = answered.payload["note"].as_str();
            let (event_type, payload) = match answered.payload["answer"].as_str() {
                Some("approve") => (
                    "goal.completed",
                    json!({ "summary": note.unwrap_or("approved by the human after failed checks") }),
                ),
                _ => (
                    "goal.failed",
                    json!({ "reason": note.unwrap_or("rejected by the human after failed checks") }),
                ),
            };
            self.append(kernel_event(answered, event_type, payload))?;
            return Ok(());
        }
        let (event_type, payload) = match answered.payload["answer"].as_str() {
            Some("approve") => ("action.approved", json!({ "by": "human" })),
            _ => (
                "action.rejected",
                json!({
                    "by": "human",
                    "reason": answered.payload["note"].as_str().unwrap_or("the human rejected it"),
                }),
            ),
        };
        self.append(kernel_event(answered, event_type, payload))?;
        Ok(())
    }

    fn tool_settings(&self, adapter: &str) -> Value {
        self.config
            .tool_settings
            .get(adapter)
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    // -- the human channel's operations (D-32) ------------------------------

    /// One human request. Every human event is appended here, by the kernel.
    pub fn handle_human(&mut self, request: HumanRequest) -> HumanResponse {
        match self.human_op(request) {
            Ok(result) => HumanResponse::Ok { result },
            Err(message) => HumanResponse::Error { message },
        }
    }

    fn human_op(&mut self, request: HumanRequest) -> Result<Value, String> {
        let err = |e: KernelError| e.to_string();
        match request {
            HumanRequest::SubmitGoal { description } => {
                if description.trim().is_empty() {
                    return Err("a goal needs a description".into());
                }
                let goal = self.submit_goal(&description).map_err(err)?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::Status => Ok(to_value(self.status().map_err(err)?)),
            HumanRequest::Escalations => {
                let views = self
                    .state
                    .pending_escalations()
                    .into_iter()
                    .map(|id| self.escalation_view(id))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(err)?;
                Ok(to_value(views))
            }
            HumanRequest::Answer {
                escalation,
                answer,
                note,
            } => self.answer(&escalation, &answer, note).map_err(err),
            HumanRequest::Policy => Ok(to_value(self.policy_view())),
            HumanRequest::SetPolicy { key, value } => {
                policy::check_value(&key, &value)?;
                let old = self
                    .state
                    .policy_value(self.scope.as_str(), &key)
                    .unwrap_or(Value::Null);
                if old == value {
                    return Ok(json!({ "changed": false }));
                }
                self.append(NewEvent::new(
                    "policy.changed",
                    self.scope.clone(),
                    Actor::Human,
                    json!({ "key": key, "old": old, "new": value }),
                ))
                .map_err(err)?;
                Ok(json!({ "changed": true }))
            }
            HumanRequest::EngageKillSwitch { reason } => {
                if reason.trim().is_empty() {
                    return Err("give a reason".into());
                }
                self.supervisor.engage(&reason);
                self.log_kill_switch().map_err(err)?;
                Ok(json!({ "engaged": true }))
            }
            HumanRequest::ReleaseKillSwitch { reason } => {
                if reason.trim().is_empty() {
                    return Err("give a reason".into());
                }
                if self.state.kill_switch.is_none() {
                    self.supervisor.release();
                    return Ok(json!({ "engaged": false }));
                }
                self.append(NewEvent::new(
                    "killswitch.released",
                    Scope::Kernel,
                    Actor::Human,
                    json!({ "reason": reason }),
                ))
                .map_err(err)?;
                self.supervisor.release();
                // Approved actions held by the switch run now.
                let execute = self.hook_index(&Hook::Execute);
                let held: Vec<EventId> = self
                    .state
                    .actions
                    .values()
                    .filter(|a| a.executed.is_none() && a.failed.is_none())
                    .filter_map(|a| a.approved.as_ref().map(|(id, _)| *id))
                    .collect();
                for id in held {
                    self.queue.push_back((id, execute));
                }
                Ok(json!({ "engaged": false }))
            }
            HumanRequest::GoalEvents { goal } => {
                let goal: GoalId = goal.parse().map_err(|_| "not a goal id".to_owned())?;
                let events = self.log.read_all().map_err(|e| e.to_string())?;
                Ok(Value::Array(
                    events
                        .iter()
                        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
                        .map(event_json)
                        .collect(),
                ))
            }
            HumanRequest::Subscribe { .. } => {
                Err("subscribe through the channel, not as a single request".into())
            }
        }
    }

    /// Log the kill switch as engaged, once, with the reason it was engaged for.
    fn log_kill_switch(&mut self) -> Result<(), KernelError> {
        if self.state.kill_switch.is_none() {
            let reason = self
                .supervisor
                .reason()
                .unwrap_or_else(|| "engaged by the human".into());
            self.append(NewEvent::new(
                "killswitch.engaged",
                Scope::Kernel,
                Actor::Human,
                json!({ "reason": reason }),
            ))?;
        }
        Ok(())
    }

    fn answer(
        &mut self,
        escalation: &str,
        answer: &str,
        note: Option<String>,
    ) -> Result<Value, KernelError> {
        let bad = |m: &str| KernelError::Config(m.to_owned());
        let id: EventId = escalation
            .parse()
            .map_err(|_| bad("not an escalation id"))?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Err(bad("the answer is empty"));
        }
        let goal = if let Some(q) = self.state.questions.get(&id) {
            if q.answered.is_some() {
                return Err(bad("that question is already answered"));
            }
            q.goal
        } else if let Some(r) = self.state.reviews.get(&id) {
            if r.answered.is_some() {
                return Err(bad("that review is already answered"));
            }
            if answer != "approve" && answer != "reject" {
                return Err(bad("answer a review with `approve` or `reject`"));
            }
            r.goal
        } else if let Some(a) = self
            .state
            .actions
            .values()
            .find(|a| a.escalated == Some(id))
        {
            if a.answered.is_some() || a.rejected.is_some() {
                return Err(bad("that escalation is already answered"));
            }
            if answer != "approve" && answer != "reject" {
                return Err(bad("answer an action with `approve` or `reject`"));
            }
            a.goal
        } else {
            return Err(bad("no escalation with that id is waiting"));
        };
        let mut payload = json!({ "answer": answer });
        if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
            payload["note"] = json!(n);
        }
        let mut new = NewEvent::new(
            "escalation.answered",
            self.scope.clone(),
            Actor::Human,
            payload,
        )
        .caused_by(id);
        new.goal = goal;
        let e = self.append(new)?;
        Ok(json!({ "answered": e.id.to_string() }))
    }

    fn policy_view(&self) -> PolicyView {
        let budgets = self.state.budgets(self.scope.as_str());
        PolicyView {
            pack: self.scope.as_str().to_owned(),
            threshold: self.state.threshold(self.scope.as_str()),
            budget_spend_micros: budgets.spend_micros,
            budget_model_calls: budgets.model_calls,
            budget_actions: budgets.actions,
        }
    }

    pub fn status(&self) -> Result<StatusView, KernelError> {
        let goals = self
            .state
            .goals
            .iter()
            .map(|(id, g)| {
                let (status, detail) = match &g.status {
                    GoalStatus::Submitted => ("submitted", None),
                    GoalStatus::Working => ("working", None),
                    GoalStatus::Produced { work } => ("produced", Some(work.to_string())),
                    GoalStatus::Completed { work } => ("completed", work.map(|w| w.to_string())),
                    GoalStatus::Failed { reason } => ("failed", Some(reason.clone())),
                };
                GoalView {
                    id: id.to_string(),
                    description: g.description.clone(),
                    status: status.into(),
                    detail,
                }
            })
            .collect();
        let escalations = self
            .state
            .pending_escalations()
            .into_iter()
            .map(|id| self.escalation_view(id))
            .collect::<Result<_, _>>()?;
        Ok(StatusView {
            goals,
            escalations,
            policy: self.policy_view(),
            kill_switch: self.state.kill_switch.clone(),
        })
    }

    /// An escalation with what it rests on: the proposed action, its class
    /// and basis, and the raw events from the goal to it (FR-HUM-1).
    pub fn escalation_view(&self, id: EventId) -> Result<EscalationView, KernelError> {
        let mut events = Vec::new();
        let mut cursor = Some(id);
        while let Some(c) = cursor {
            let Some(e) = self.log.get(c)? else { break };
            cursor = e.caused_by;
            if e.event_type == "role.invoked"
                && let Some(inv) = self.state.invocations.get(&e.id)
            {
                for call in &inv.model_calls {
                    if let Some(m) = self.log.get(call.event)? {
                        events.push(m);
                    }
                }
            }
            events.push(e);
        }
        events.sort_by_key(|e| e.seq);
        let events: Vec<Value> = events.iter().map(event_json).collect();

        if let Some(r) = self.state.reviews.get(&id) {
            return Ok(EscalationView {
                id: id.to_string(),
                kind: "review".into(),
                goal: r.goal.map(|g| g.goal_id.to_string()),
                role: "kernel".into(),
                question: r.question.clone(),
                options: vec!["approve".into(), "reject".into()],
                tool: None,
                arguments: None,
                class: None,
                basis: None,
                events,
            });
        }
        if let Some(q) = self.state.questions.get(&id) {
            return Ok(EscalationView {
                id: id.to_string(),
                kind: "question".into(),
                goal: q.goal.map(|g| g.goal_id.to_string()),
                role: q.role.clone(),
                question: q.text.clone(),
                options: q.options.clone(),
                tool: None,
                arguments: None,
                class: None,
                basis: None,
                events,
            });
        }
        let a = self
            .state
            .actions
            .values()
            .find(|a| a.escalated == Some(id))
            .ok_or_else(|| KernelError::Config("no such escalation".into()))?;
        let (class, basis) = a
            .classified
            .as_ref()
            .map(|(_, c, b)| (Some(*c), Some(b.clone())))
            .unwrap_or((None, None));
        Ok(EscalationView {
            id: id.to_string(),
            kind: "action".into(),
            goal: a.goal.map(|g| g.goal_id.to_string()),
            role: a.role.clone(),
            question: format!(
                "Role `{}` asks to use `{}` (class {}). Approve?",
                a.role,
                a.tool,
                class.unwrap_or(3)
            ),
            options: vec!["approve".into(), "reject".into()],
            tool: Some(a.tool.clone()),
            arguments: Some(a.arguments.clone()),
            class,
            basis,
            events,
        })
    }

    /// The goal's status and, if produced, the work output.
    pub fn goal_result(
        &self,
        goal: GoalId,
    ) -> Result<Option<(GoalStatus, Option<Value>)>, KernelError> {
        let Some(g) = self.state.goals.get(&goal) else {
            return Ok(None);
        };
        let output = match &g.status {
            GoalStatus::Produced { work }
            | GoalStatus::Completed {
                work: Some(work), ..
            } => match self.log.get(*work)? {
                Some(e) => match e.payload["output"].as_str() {
                    Some(h) => self.log.get_json(h)?,
                    None => None,
                },
                None => None,
            },
            _ => None,
        };
        Ok(Some((g.status.clone(), output)))
    }
}

/// Live event streams, one sender per subscribed front end.
#[derive(Clone, Default)]
struct Subscribers(Arc<std::sync::Mutex<Vec<Sender<Event>>>>);

impl Subscribers {
    fn add(&self) -> Receiver<Event> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.0.lock().unwrap().push(tx);
        rx
    }

    fn publish(&self, event: &Event) {
        let mut subs = self.0.lock().unwrap();
        if !subs.is_empty() {
            subs.retain(|s| s.send(event.clone()).is_ok());
        }
    }
}

/// How the human channel's threads reach the kernel. Two requests do not wait
/// for the dispatcher, which may be busy with a long model call or tool run:
/// the kill switch is engaged right here, so it takes effect at once
/// (FR-POL-7), and an event stream reads the log through its own read-only
/// connection.
fn channel_handler(
    commands: Sender<Command>,
    kill: Arc<Supervisor>,
    subscribers: Subscribers,
    log_path: PathBuf,
) -> Arc<human::Handler> {
    let commands = std::sync::Mutex::new(commands);
    Arc::new(
        move |request: HumanRequest, send: &mut dyn FnMut(&HumanResponse) -> bool| {
            let tx = commands.lock().unwrap().clone();
            if let HumanRequest::EngageKillSwitch { reason } = &request
                && !reason.trim().is_empty()
            {
                kill.engage(reason);
            }
            let stopped = || HumanResponse::Error {
                message: "the kernel has stopped".into(),
            };
            match request {
                HumanRequest::Subscribe { after_seq } => {
                    // Listen first, then read what is already there, so no
                    // event falls in between; skip what was read twice.
                    let live = subscribers.add();
                    let backlog = match LogReader::open(&log_path)
                        .and_then(|r| r.read_after(after_seq, usize::MAX))
                    {
                        Ok(b) => b,
                        Err(e) => {
                            send(&HumanResponse::Error {
                                message: e.to_string(),
                            });
                            return;
                        }
                    };
                    let mut last = after_seq;
                    for e in &backlog {
                        last = e.seq;
                        if !send(&HumanResponse::Event {
                            event: event_json(e),
                        }) {
                            return;
                        }
                    }
                    for e in live {
                        if e.seq > last
                            && !send(&HumanResponse::Event {
                                event: event_json(&e),
                            })
                        {
                            return;
                        }
                    }
                }
                request => {
                    let (reply, response) = std::sync::mpsc::channel();
                    let r = if tx.send(Command::Human { request, reply }).is_ok() {
                        response.recv().unwrap_or_else(|_| stopped())
                    } else {
                        stopped()
                    };
                    send(&r);
                }
            }
        },
    )
}

/// The work a timer stops when it fires: an invocation or an action past its
/// deadline. Escalation deadlines stop nothing; the dispatcher acts on them.
fn interrupt_tag(purpose: &str, subject: Option<EventId>) -> Option<EventId> {
    match purpose {
        INVOCATION_TIMEOUT | ACTION_TIMEOUT => subject,
        _ => None,
    }
}

fn to_value(v: impl serde::Serialize) -> Value {
    serde_json::to_value(v).expect("serialize view")
}

fn event_json(e: &Event) -> Value {
    serde_json::to_value(e).expect("serialize event")
}

/// An authoritative kernel event caused by `cause`, in the same goal and pack.
fn kernel_event(cause: &Event, event_type: &str, payload: Value) -> NewEvent {
    let mut new =
        NewEvent::new(event_type, cause.scope.clone(), Actor::Kernel, payload).caused_by(cause.id);
    new.goal = cause.goal;
    new
}

/// A role's accepted proposal, caused by its invocation.
fn role_event(invoked: &Event, actor: Actor, event_type: &str, payload: Value) -> NewEvent {
    let mut new =
        NewEvent::new(event_type, invoked.scope.clone(), actor, payload).caused_by(invoked.id);
    new.goal = invoked.goal;
    new
}

fn reply_from_response_doc(doc: &Value) -> KernelToAgent {
    match serde_json::from_value(doc["response"].clone()) {
        Ok(response) => KernelToAgent::ModelResponse { response },
        Err(_) => KernelToAgent::ModelError {
            message: doc["error"]["message"]
                .as_str()
                .unwrap_or("model call failed")
                .to_owned(),
        },
    }
}

/// Validate a proposal against the role's output schema (FR-ROLE-4).
fn validate(schema: &Value, output: &Value) -> Result<(), Vec<String>> {
    let errors = argument_errors(schema, output);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Every way `value` fails `schema`.
fn argument_errors(schema: &Value, value: &Value) -> Vec<String> {
    match jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(schema)
    {
        Ok(v) => v
            .iter_errors(value)
            .map(|e| format!("{}: {e}", e.instance_path()))
            .collect(),
        Err(e) => vec![format!("the schema is invalid: {e}")],
    }
}

fn resolve(dir: &Path, command: &str) -> PathBuf {
    let p = Path::new(command);
    if p.is_absolute() || p.components().count() > 1 {
        p.to_path_buf()
    } else if p.extension().is_none() {
        dir.join(format!("{command}{}", std::env::consts::EXE_SUFFIX))
    } else {
        dir.join(command)
    }
}

/// One kernel per data folder: hold an exclusive handle on a lock file.
fn lock_dir(data_dir: &Path) -> Result<File, KernelError> {
    let path = data_dir.join("kernel.lock");
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0);
    }
    opts.open(&path)
        .map_err(|_| KernelError::Locked(data_dir.to_owned()))
}
