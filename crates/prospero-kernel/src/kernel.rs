//! The kernel: hook registry, dispatcher, role runtime host and model gateway.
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

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use crate::config::{Config, RoleConfig};
use crate::gateway;
use crate::log::{Actor, Event, EventId, EventLog, GoalId, LogError, NewEvent, Scope};
use crate::protocol::{
    AdapterCall, AdapterReply, AgentToKernel, Context, KernelToAgent, ModelRequest, RoleSpec,
};
use crate::sandbox::{self, Sandbox};
use crate::state::{GoalStatus, State};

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

/// Commands from outside the kernel. The upward interface (M7) and the
/// console (M3) will send these.
pub enum Command {
    Submit {
        description: String,
        reply: Sender<Result<GoalId, String>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Hook {
    /// A configured role, woken by the event types it subscribes to.
    Role(String),
    /// Run a role invocation (on `role.invoked`).
    RunInvocation,
    /// Retry or give up after a rejected proposal (on `role.output_rejected`).
    Retry,
}

pub struct Kernel {
    log: EventLog,
    config: Config,
    scope: Scope,
    state: State,
    hooks: Vec<(String, Hook)>,
    queue: VecDeque<(EventId, usize)>,
    sandbox: Sandbox,
    options: KernelOptions,
    metrics: Metrics,
    appended: std::collections::HashMap<String, u32>,
    _lock: File,
}

impl Kernel {
    /// Open the kernel on `data_dir`: lock it, open the log, prepare and
    /// verify the agent sandbox, rebuild state by replay, and queue every
    /// event whose handling was not finished.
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

        let mut hooks: Vec<(String, Hook)> = Vec::new();
        for role in &config.roles {
            for t in &role.subscribes {
                hooks.push((t.clone(), Hook::Role(role.name.clone())));
            }
        }
        hooks.push(("role.invoked".into(), Hook::RunInvocation));
        hooks.push(("role.output_rejected".into(), Hook::Retry));

        let events = log.read_all()?;
        let state = State::replay(&events);
        let mut kernel = Kernel {
            scope: config.scope(),
            log,
            config,
            state,
            hooks,
            queue: VecDeque::new(),
            sandbox,
            options,
            metrics: Metrics::default(),
            appended: Default::default(),
            _lock: lock,
        };
        for e in &events {
            kernel.enqueue(e);
        }
        Ok(kernel)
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
            }
        }
        Ok(())
    }

    /// Process work, then block until a command arrives. Returns when every
    /// sender has been dropped. Nothing here wakes on a timer.
    pub fn serve(&mut self, commands: Receiver<Command>) -> Result<(), KernelError> {
        loop {
            self.run_until_idle()?;
            let Ok(command) = commands.recv() else {
                return Ok(());
            };
            self.metrics.wakeups.fetch_add(1, Ordering::SeqCst);
            match command {
                Command::Submit { description, reply } => {
                    let result = self.submit_goal(&description).map_err(|e| e.to_string());
                    let _ = reply.send(result);
                }
            }
        }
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
        match hook {
            Hook::Role(name) => self.state.started.contains(&(event.id, name.clone())),
            Hook::RunInvocation => self
                .state
                .invocations
                .get(&event.id)
                .is_none_or(|i| i.outcome.is_some()),
            Hook::Retry => self.state.handled_rejections.contains(&event.id),
        }
    }

    // -- handlers ----------------------------------------------------------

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
        let context = self.assemble_context(invoked.id)?;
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
        let invoke = KernelToAgent::Invoke {
            role: RoleSpec {
                name: role.name.clone(),
                instructions: role.instructions.clone(),
                output_schema: role.output_schema.clone(),
            },
            context,
        };
        if let Err(e) = agent.send(&invoke) {
            return self.reject(
                invoked,
                &role.name,
                inv.attempt,
                vec![format!("could not reach the agent process: {e}")],
            );
        }

        let mut calls = 0usize;
        let mut model_version = String::new();
        let outcome: Result<Value, Vec<String>> = loop {
            match agent.recv() {
                Some(AgentToKernel::ModelRequest { request }) => {
                    if calls >= self.config.max_model_calls_per_invocation as usize {
                        break Err(vec![format!(
                            "more than {} model calls in one invocation",
                            self.config.max_model_calls_per_invocation
                        )]);
                    }
                    let (reply, version) = self.model_call(invoked, &role, calls, request)?;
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
        agent.finish();

        match outcome.and_then(|output| validate(&role.output_schema, &output).map(|()| output)) {
            Ok(output) => self.accept(invoked, &role, &model_version, &output),
            Err(reasons) => self.reject(invoked, &role.name, inv.attempt, reasons),
        }
    }

    /// The context for an invocation, from the log and projection alone
    /// (FR-ROLE-2). No identifiers or times, so equal histories give equal bytes.
    fn assemble_context(&self, invocation: EventId) -> Result<Context, KernelError> {
        let inv = &self.state.invocations[&invocation];
        let trigger = self.log.get(inv.trigger)?;
        let goal = inv
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .map(|g| g.description.clone());
        Ok(Context {
            goal,
            trigger_type: trigger
                .as_ref()
                .map(|t| t.event_type.clone())
                .unwrap_or_default(),
            trigger_payload: trigger.map(|t| t.payload).unwrap_or(Value::Null),
            previous_rejections: self.state.previous_rejections(invocation),
        })
    }

    /// One model call through the gateway, logged in full (FR-MOD-3). If the
    /// log already holds call number `index` of this invocation with the same
    /// request, its response is returned and no model is called again.
    fn model_call(
        &mut self,
        invoked: &Event,
        role: &RoleConfig,
        index: usize,
        request: ModelRequest,
    ) -> Result<(KernelToAgent, String), KernelError> {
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
            return Ok((reply_from_response_doc(&doc), rec.model_version));
        }

        let adapter = &self.config.adapters[&binding.adapter];
        let command = resolve(&self.options.adapter_dir, &adapter.command);
        self.metrics.model_calls.fetch_add(1, Ordering::SeqCst);
        let reply = gateway::call(
            &command,
            &AdapterCall {
                settings: binding.settings.clone(),
                request,
            },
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
        Ok((reply_from_response_doc(&response_doc), version))
    }

    fn accept(
        &mut self,
        invoked: &Event,
        role: &RoleConfig,
        model_version: &str,
        output: &Value,
    ) -> Result<(), KernelError> {
        let hash = self.log.put_json(output)?;
        let mut payload = json!({ "output": hash });
        if let Some(summary) = output["summary"].as_str().filter(|s| !s.is_empty()) {
            payload["summary"] = json!(summary);
        }
        let model = self.config.models[&role.model].settings["model"]
            .as_str()
            .unwrap_or(&role.model)
            .to_owned();
        let actor = Actor::Role {
            name: role.name.clone(),
            model,
            model_version: if model_version.is_empty() {
                "none".into()
            } else {
                model_version.into()
            },
            skills: vec![],
        };
        let mut new = NewEvent::new("work.produced", invoked.scope.clone(), actor, payload)
            .caused_by(invoked.id);
        new.goal = invoked.goal;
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

    /// The goal's status and, if produced, the work output.
    pub fn goal_result(
        &self,
        goal: GoalId,
    ) -> Result<Option<(GoalStatus, Option<Value>)>, KernelError> {
        let Some(g) = self.state.goals.get(&goal) else {
            return Ok(None);
        };
        let output = match &g.status {
            GoalStatus::Produced { work } => match self.log.get(*work)? {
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

/// An authoritative kernel event caused by `cause`, in the same goal and pack.
fn kernel_event(cause: &Event, event_type: &str, payload: Value) -> NewEvent {
    let mut new =
        NewEvent::new(event_type, cause.scope.clone(), Actor::Kernel, payload).caused_by(cause.id);
    new.goal = cause.goal;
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
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(schema)
        .map_err(|e| vec![format!("output schema is invalid: {e}")])?;
    let errors: Vec<String> = validator
        .iter_errors(output)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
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
