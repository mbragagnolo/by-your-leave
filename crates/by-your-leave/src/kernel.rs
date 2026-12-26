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
//! The dispatcher is the only thread that appends. Work that takes time runs
//! beside it: each agent process has a thread reading its messages, and each
//! model call and tool run has a thread of its own. Each reports back as a
//! command, so several roles can work at once (D-43) while the log still has
//! a single writer.
//!
//! An action goes: `action.proposed` (by a role) -> `action.classified` ->
//! `action.approved` | `action.escalated` | `action.rejected`; an escalation
//! -> `escalation.answered` (by the human) -> approved or rejected; approved ->
//! `action.executed` -> `observation.recorded` (untrusted), or
//! `action.failed`. The outcome wakes the proposing role again.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use crate::clock::Clock;
use crate::config::{CHATBOT, Config, ORCHESTRATOR, Pack, RoleConfig};
use crate::container::{HostVersioning, ToolSandbox, VersioningGuard};
use crate::gateway::{self, AgentGuard, Supervisor};
use crate::human;
use crate::log::{Actor, Event, EventId, EventLog, GoalId, LogError, LogReader, NewEvent, Scope};
use crate::policy::{self, ActionFacts, Decision};
use crate::protocol::human::{
    AdapterView, DayView, EscalationView, GoalView, HumanRequest, HumanResponse, PackView,
    PolicyView, StatusView, ToolSandboxView,
};
use crate::protocol::proposal::Proposal;
use crate::protocol::tool::{ToolCall, ToolReply};
use crate::protocol::{
    ActionOutcome, AdapterCall, AdapterReply, AgentToKernel, Context, KernelToAgent, LoadedSkill,
    ModelRequest, PROTOCOL_VERSION, RoleSpec, SkillSpec, Step, ToolSpec,
};
use crate::sandbox::{self, AgentWriter, Sandbox};
use crate::services::Services;
use crate::skills::Library;
use crate::state::{GoalStatus, State};
use crate::tools::Registry;

mod authority;
mod chat;
mod chat_replay;
mod console;
mod earlier;
mod learner;
mod open_roots;
mod phones;
mod replay;
mod retention;
mod sampling;
mod sensitive;
mod tool_box;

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
    #[error("the tool sandbox leaks, so the kernel will not start (D-44). Open routes:\n  {}", .0.join("\n  "))]
    ToolSandboxLeak(Vec<String>),
    #[error("another kernel is already running on {0}")]
    Locked(PathBuf),
    #[error("human channel: {0}")]
    Channel(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error(
        "the log was altered: {0}. The kernel will not start on it (FR-LOG-6); \
         `byleave verify` checks it again"
    )]
    Tampered(crate::log::ChainError),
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
    /// Arguments added to every tool sandbox container, for the tests that
    /// prove its self-test catches a leak. Never set this in real use.
    pub insecure_tool_args: Vec<String>,
    /// The container engine's program, in place of `docker` on `PATH`. For
    /// the tests that stand a scripted engine in for Docker (P-26).
    pub container_engine: Option<PathBuf>,
}

/// Whether a project name is one plain folder name (D-40, D-44): no path,
/// no drive, no stream, no hidden folder, no name Windows reserves or would
/// change.
pub fn valid_project_name(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let lower = name.to_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    let device = RESERVED.contains(&stem)
        || ((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !name.ends_with(['.', ' '])
        && !name.starts_with([' ', '.'])
        && !device
}

impl KernelOptions {
    /// The agent and adapters sit beside the running executable.
    pub fn beside_current_exe() -> std::io::Result<Self> {
        let dir = std::env::current_exe()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        Ok(Self {
            agent_exe: dir.join(format!("byleave-agent{}", std::env::consts::EXE_SUFFIX)),
            adapter_dir: dir,
            crash: None,
            insecure_test_grants: Vec::new(),
            insecure_tool_args: Vec::new(),
            container_engine: None,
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
    /// From the human channel, with how its caller is elevated (D-67).
    Human {
        request: HumanRequest,
        reply: Sender<HumanResponse>,
        elevation: human::Elevation,
    },
    /// From the client channel (D-56): a model client's request, by the
    /// client's name.
    Client {
        client: String,
        request: HumanRequest,
        reply: Sender<HumanResponse>,
    },
    /// A timer has come due, from the clock (FR-DSP-3).
    TimerDue { timer: EventId },
    /// Return from `serve`.
    Shutdown,
    /// From the thread reading an agent process: its next message, or `None`
    /// once it has ended.
    Agent {
        invocation: EventId,
        message: Option<AgentToKernel>,
    },
    /// From a model call's thread: the adapter's reply.
    ModelDone {
        invocation: EventId,
        request_hash: String,
        reply: AdapterReply,
    },
    /// From a replay's thread: its outcome, for the human waiting on it
    /// (FR-AUD-2).
    ReplayDone {
        outcome: replay::ReplayOutcome,
        reply: Sender<HumanResponse>,
    },
    /// From the thread of a chat replay run's replay (FR-BOT-4): its
    /// outcome, or none if the replay stopped without one.
    ChatRunReplayDone {
        outcome: Option<replay::ReplayOutcome>,
    },
    /// From a tool run's thread: the adapter's reply, the project syncs it
    /// took (D-44) and the image it ran in (D-114).
    ToolDone {
        approved: EventId,
        reply: ToolReply,
        record: crate::container::CallRecord,
        duration_ms: u64,
    },
}

/// A role invocation whose agent process is running.
struct Live {
    /// The pack the invocation runs under (M6).
    pack: String,
    role: RoleConfig,
    attempt: u32,
    writer: AgentWriter,
    _guard: AgentGuard,
    /// Model calls answered so far: the index of the next.
    calls: usize,
    model_version: String,
    /// Why a model call was refused, if one was, and whether by the
    /// provider's usage limit rather than a budget.
    refused: Option<(String, bool)>,
    /// A model call is out. If the agent ends meanwhile, its outcome waits
    /// here until the call is back and logged, so the log shows the call
    /// before what followed it.
    pending_call: bool,
    ended: Option<Result<Value, Vec<String>>>,
}

/// Timer purposes.
const INVOCATION_TIMEOUT: &str = "invocation.timeout";
const ACTION_TIMEOUT: &str = "action.timeout";
const ESCALATION_DEADLINE: &str = "escalation.deadline";
const UNDO_WINDOW: &str = "undo.window";
const NEED_TIMEOUT: &str = "need.timeout";
/// A signed class 3 approval waiting out its pack's delay (D-68).
const CLASS3_DELAY: &str = "class3.delay";

/// The answer to a failed task that sends an earlier one back (K-4):
/// `rework <item>`.
const REWORK: &str = "rework ";

/// The answers to an action's escalation. `reject` tells the role, which
/// may try another way (B-27); `stop` rejects the action and stops the goal
/// (#59).
const ACTION_ANSWERS: [&str; 3] = ["approve", "reject", "stop"];
/// The answers to a need the orchestrator could not route (D-112).
const NEED_ANSWERS: [&str; 3] = ["answer", "retry", "stop"];

#[derive(Debug, Clone, PartialEq)]
enum Hook {
    /// A configured role of the event's pack, woken by the event types it
    /// subscribes to. Roles are hooked per pack (FR-DSP-4).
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
    /// Assign a new plan's first tasks (on `plan.created`).
    Plan,
    /// Invoke the role a task is assigned to (on `task.assigned`), or the
    /// role of a task sent back (on `task.reopened`, K-4).
    Assigned,
    /// Complete a task whose work no one checks (on `work.produced`).
    Done,
    /// Assign the tasks a completed one unblocks, or finish the goal (on
    /// `task.completed`).
    Progress,
    /// Run the first check criterion on new work (on `work.produced`).
    Criteria,
    /// Invoke the role again with the skill it loaded (on `skill.loaded`).
    Skill,
    /// Open the undo window of an executed action (on `action.executed`).
    UndoWindow,
    /// Ask the human what to do about a failed task (on `task.failed`).
    TaskFailed,
    /// Wake the orchestrator on a need (on `task.blocked`, D-48).
    Route,
    /// Set a need's deadline (on `task.blocked`).
    NeedDeadline,
    /// Submit the goals the orchestrator routed (on `goals.routed`, D-46).
    Submit,
    /// A goal the orchestrator submitted is finished: once every goal of
    /// its routing is, resume the need or finish the goal it was for (on
    /// `goal.completed`, `goal.failed`, `work.produced`).
    Settle,
    /// Invoke the role whose need is settled (on `task.resumed`).
    Resume,
    /// Put an action the policy approved in the sample for the human, if
    /// it falls in it (on `action.approved`, FR-POL-8).
    Sample,
    /// Wake the learner once a check has failed one role's work often
    /// enough (on `check.failed`, FR-LRN-1).
    Learn,
    /// Run the requests of the chatbot's reply (on `chat.replied`, D-90).
    ChatRequests,
    /// Tell the chatbot that a goal it submitted has finished (on
    /// `goal.completed`, `goal.failed`, and `work.produced` for a goal no
    /// one checks, D-100).
    ChatGoal,
    /// Finish the learner's goal (on `knowledge.proposed`).
    Learned,
}

pub struct Kernel {
    // Declared first, so it is dropped first: stop taking requests before
    // anything else goes.
    _channel: Option<human::Server>,
    /// The client channel (D-56), when the installation names clients.
    _clients: Option<human::Server>,
    /// Services the adapters need (D-37). Stopped when the kernel stops.
    services: Services,
    log: EventLog,
    config: Config,
    state: State,
    registry: Registry,
    skills: Library,
    /// Handler programs of roles that have one (D-39), installed in the
    /// sandbox, by pack and role: the path there and a hash of the program.
    handlers: Handlers,
    /// The kernel's own hooks, for the events of every loaded pack.
    hooks: Vec<(String, Hook)>,
    /// Each loaded pack's role hooks (FR-DSP-4): a role is woken only by
    /// the events of its own pack.
    role_hooks: BTreeMap<String, Vec<(String, Hook)>>,
    queue: VecDeque<(EventId, Hook)>,
    sandbox: Sandbox,
    /// The tool sandbox and its state (D-44, P-26).
    tool_box: tool_box::ToolBox,
    options: KernelOptions,
    metrics: Metrics,
    supervisor: Arc<Supervisor>,
    clock: Clock,
    commands_tx: Sender<Command>,
    commands_rx: Receiver<Command>,
    /// Invocations whose agent is running, and those waiting for a free
    /// place (`max_parallel`).
    live: HashMap<EventId, Live>,
    waiting: VecDeque<EventId>,
    /// Approved actions whose tool is running, by their `action.approved`.
    running_tools: HashSet<EventId>,
    shutdown: bool,
    /// Event streams to front ends. Shared with the channel, which adds to
    /// it without waiting for the dispatcher.
    subscribers: Subscribers,
    appended: std::collections::HashMap<String, u32>,
    /// The kernel's data folder: the log, and the replays beside it.
    data_dir: PathBuf,
    /// What every versioning command on a project is given (D-76).
    versioning_guard: VersioningGuard,
    /// Operations prepared for signing, by challenge (D-66). In memory: a
    /// restart spends them all.
    challenges: BTreeMap<String, authority::Pending>,
    /// While a signed operation runs: the signature it was made under, for
    /// the event that records the decision (FR-AUTH-5).
    signed: Option<Value>,
    /// The chat replay run in hand (FR-BOT-4), one at a time. In memory: a
    /// restart stops it.
    chat_run: Option<chat_replay::ChatRun>,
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
        // The log holds private data: only the user, SYSTEM and the
        // Administrators may read it (NFR-SEC-3).
        #[cfg(windows)]
        human::secure_dir(data_dir).map_err(KernelError::Config)?;
        let lock = lock_dir(data_dir)?;
        let versioning_guard = VersioningGuard::prepare(data_dir).map_err(KernelError::Config)?;
        let log_path = data_dir.join("log.db");
        let log = EventLog::open(&log_path)?;
        log.verify().map_err(KernelError::Tampered)?;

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

        let skills = Library::load(&config.skill_dirs)
            .map_err(|e| KernelError::Config(format!("skills: {e}")))?;
        // A skill's scripts are tools, declared in its folder (FR-TOOL-4).
        let mut tool_dirs = config.tool_dirs.clone();
        tool_dirs.extend(config.skill_dirs.iter().cloned());
        let registry = Registry::load(&tool_dirs, &options.adapter_dir)
            .map_err(|e| KernelError::Config(format!("tools: {e}")))?;
        for pack in config.packs.values() {
            admit(&registry, &skills, pack).map_err(KernelError::Config)?;
        }
        let tool_images = tool_sandbox_images(&config, &registry)?;
        let mut handlers = HashMap::new();
        let mut role_hooks = BTreeMap::new();
        for pack in config.packs.values() {
            handlers.extend(install_handlers(&sandbox, &options, pack)?);
            role_hooks.insert(pack.name.clone(), hooks_of(pack));
        }

        let mut hooks: Vec<(String, Hook)> = Vec::new();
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
            ("plan.created", Hook::Plan),
            ("task.assigned", Hook::Assigned),
            ("task.reopened", Hook::Assigned),
            ("work.produced", Hook::Done),
            ("task.completed", Hook::Progress),
            ("work.produced", Hook::Criteria),
            ("skill.loaded", Hook::Skill),
            ("result.loaded", Hook::Skill),
            ("action.executed", Hook::UndoWindow),
            ("task.failed", Hook::TaskFailed),
            ("task.blocked", Hook::Route),
            ("task.blocked", Hook::NeedDeadline),
            ("goals.routed", Hook::Submit),
            ("goal.completed", Hook::Settle),
            ("goal.failed", Hook::Settle),
            ("work.produced", Hook::Settle),
            ("task.resumed", Hook::Resume),
            ("action.approved", Hook::Sample),
            ("check.failed", Hook::Learn),
            ("knowledge.proposed", Hook::Learned),
            ("chat.replied", Hook::ChatRequests),
            ("goal.completed", Hook::ChatGoal),
            ("goal.failed", Hook::ChatGoal),
            ("work.produced", Hook::ChatGoal),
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
        let clients = if config.clients.is_empty() {
            None
        } else {
            let mut by_sid = BTreeMap::new();
            for c in &config.clients {
                let sid = human::account_sid(&c.account)
                    .map_err(|e| KernelError::Config(format!("client `{}`: {e}", c.name)))?;
                if by_sid.insert(sid, c.name.clone()).is_some() {
                    return Err(KernelError::Config(format!(
                        "client `{}` shares its account with another client; each client \
                         needs an account of its own",
                        c.name
                    )));
                }
            }
            let sids: Vec<String> = by_sid.keys().cloned().collect();
            Some(
                human::Server::start_for_clients(
                    &human::client_pipe_name(data_dir).map_err(KernelError::Channel)?,
                    &sids,
                    client_handler(commands_tx.clone(), supervisor.clone(), by_sid),
                )
                .map_err(KernelError::Channel)?,
            )
        };

        let mut kernel = Kernel {
            _channel: Some(channel),
            _clients: clients,
            services,
            log,
            config,
            state,
            registry,
            skills,
            handlers,
            hooks,
            role_hooks,
            queue: VecDeque::new(),
            sandbox,
            tool_box: tool_box::ToolBox::new(tool_images),
            options,
            metrics: Metrics::default(),
            supervisor,
            clock,
            commands_tx,
            commands_rx,
            live: HashMap::new(),
            waiting: VecDeque::new(),
            running_tools: HashSet::new(),
            shutdown: false,
            subscribers,
            appended: Default::default(),
            data_dir: data_dir.to_owned(),
            versioning_guard,
            challenges: BTreeMap::new(),
            signed: None,
            chat_run: None,
            _lock: lock,
        };
        kernel.register_tools()?;
        kernel.register_skills_and_pack()?;
        kernel.warn_about_config()?;
        kernel.record_commit_identity()?;
        // P-26: proven at start if a loaded pack grants a sandboxed tool.
        kernel.prove_at_start()?;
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
        kernel.retention_at_start()?;
        for e in &events {
            kernel.enqueue(e);
        }
        Ok(kernel)
    }

    /// FR-ROLE-7: a checker on the same model as the role it checks shares its
    /// blind spots. Allowed, but logged.
    fn warn_about_config(&mut self) -> Result<(), KernelError> {
        let mut warnings = Vec::new();
        for pack in self.config.packs.values() {
            for c in &pack.roles {
                let Some(checked) = &c.checks else { continue };
                let Some(doer) = pack.role(checked) else {
                    continue;
                };
                if c.handler.is_some() || doer.handler.is_some() {
                    continue;
                }
                let (adapter, model) = self.config.model_identity(&c.model);
                if (adapter.clone(), model.clone()) == self.config.model_identity(&doer.model) {
                    warnings.push((
                        pack.scope(),
                        format!(
                            "checker `{}` runs on the same model as `{}` ({adapter}: {model}), \
                             so it shares its blind spots (D-13)",
                            c.name, doer.name
                        ),
                    ));
                }
            }
        }
        for (scope, message) in warnings {
            if !self.state.warnings.contains(&message) {
                self.append(NewEvent::new(
                    "config.warning",
                    scope,
                    Actor::Kernel,
                    json!({ "code": "checker_same_model", "message": message }),
                ))?;
            }
        }
        Ok(())
    }

    /// D-74: log the identity commits are by when it is not the one the log
    /// last recorded, so an audit can tell who each commit was made as.
    /// What a tool on the host is given for versioning (D-74, D-76).
    fn host_versioning(&self) -> HostVersioning {
        HostVersioning {
            committer: self.config.commit_identity.clone(),
            guard: self.versioning_guard.clone(),
        }
    }

    fn record_commit_identity(&mut self) -> Result<(), KernelError> {
        let in_force = self.config.commit_identity.clone();
        if self.state.commit_identity.clone().unwrap_or_default() != in_force {
            self.append(NewEvent::new(
                "commit_identity.changed",
                Scope::Kernel,
                Actor::Kernel,
                json!({ "name": in_force.name, "email": in_force.email }),
            ))?;
        }
        Ok(())
    }

    /// Whether the goal is over: completed, failed, or produced with no
    /// checker to pass.
    pub fn goal_finished(&self, goal: GoalId) -> bool {
        // A root opened to stay open (D-80) is finished only while closed.
        if let Some(r) = self.state.open_roots.get(&goal) {
            return r.closed;
        }
        match self.state.goals.get(&goal).map(|g| &g.status) {
            Some(GoalStatus::Completed { .. } | GoalStatus::Failed { .. }) => true,
            Some(GoalStatus::Produced { work }) => {
                let author = self.state.works.get(work).map(|w| w.0.as_str());
                let pack = self.state.goals[&goal].pack.as_str();
                author.is_none_or(|a| !self.checked(pack, a))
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
        let fires_at = self.clock.after(delay_s.saturating_mul(1000));
        self.set_timer_at(subject, purpose, fires_at)
    }

    /// Set a timer for `subject` at `fires_at` (ms), once, and arm the
    /// clock.
    fn set_timer_at(
        &mut self,
        subject: &Event,
        purpose: &str,
        fires_at: i64,
    ) -> Result<(), KernelError> {
        if self.state.timer_for(subject.id, purpose).is_some() {
            return Ok(());
        }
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

    /// Log each registered tool once per adapter version and network
    /// declaration (D-77), and each model adapter once per declaration.
    fn register_tools(&mut self) -> Result<(), KernelError> {
        let tools: Vec<(String, String, Option<Vec<String>>)> = self
            .registry
            .tools
            .values()
            .map(|t| {
                let a = &self.registry.adapters[&t.adapter];
                (t.name.clone(), a.version.clone(), a.network.clone())
            })
            .collect();
        for (name, version, network) in tools {
            let same = self.state.tools.get(&name) == Some(&version)
                && self.state.tool_networks.get(&name).cloned().flatten() == network;
            if !same {
                self.append(
                    NewEvent::new(
                        "tool.registered",
                        Scope::Kernel,
                        Actor::Kernel,
                        json!({ "name": name, "version": version, "network": network }),
                    )
                    .schema_version(2),
                )?;
            }
        }
        let models: Vec<(String, Option<Vec<String>>, bool)> = self
            .config
            .adapters
            .iter()
            .map(|(name, a)| (name.clone(), a.network.clone(), a.local()))
            .collect();
        for (name, network, local) in models {
            if self.state.model_adapters.get(&name) != Some(&network) {
                self.append(
                    NewEvent::new(
                        "model_adapter.registered",
                        Scope::Kernel,
                        Actor::Kernel,
                        json!({ "name": name, "network": network, "local": local }),
                    )
                    .schema_version(2),
                )?;
            }
        }
        Ok(())
    }

    /// Every adapter and the network it declares (D-77), for the status.
    fn adapter_views(&self) -> Vec<AdapterView> {
        let tools = self.registry.adapters.values().map(|a| AdapterView {
            name: a.name.clone(),
            kind: "tool".into(),
            sandbox: a.sandbox,
            network: a.network.clone(),
            local: false,
        });
        let models = self.config.adapters.iter().map(|(name, a)| AdapterView {
            name: name.clone(),
            kind: "model".into(),
            sandbox: false,
            network: a.network.clone(),
            local: a.local(),
        });
        tools.chain(models).collect()
    }

    /// Log each skill once per version, and the pack once per version and
    /// set of default limits (D-38, D-41).
    fn register_skills_and_pack(&mut self) -> Result<(), KernelError> {
        let skills: Vec<(String, String)> = self
            .skills
            .skills
            .values()
            .map(|s| (s.name.clone(), s.version.clone()))
            .collect();
        for (name, version) in skills {
            if self.state.skills.get(&name) != Some(&version) {
                self.append(NewEvent::new(
                    "skill.registered",
                    Scope::Kernel,
                    Actor::Kernel,
                    json!({ "name": name, "version": version }),
                ))?;
            }
        }
        let names: Vec<String> = self.config.packs.keys().cloned().collect();
        for name in names {
            self.log_pack_loaded(&name)?;
        }
        // A pack the log has loaded and this configuration leaves out.
        let gone: Vec<String> = self
            .state
            .packs
            .keys()
            .filter(|p| !self.config.packs.contains_key(*p))
            .cloned()
            .collect();
        for name in gone {
            self.append(NewEvent::new(
                "pack.removed",
                Scope::pack(&name)?,
                Actor::Kernel,
                json!({ "name": name }),
            ))?;
        }
        Ok(())
    }

    /// Log a loaded pack, once per version and set of default limits.
    /// Whether it logged one.
    fn log_pack_loaded(&mut self, name: &str) -> Result<bool, KernelError> {
        let pack = &self.config.packs[name];
        let version = pack.version.clone();
        let limits = pack.limits.clone();
        let sensitive = self.config.sensitive_packs.contains(name);
        if self.state.packs.get(name) == Some(&(version.clone(), limits.clone()))
            && self.state.sensitive_packs.contains(name) == sensitive
        {
            return Ok(false);
        }
        let event = NewEvent::new(
            "pack.loaded",
            pack.scope(),
            Actor::Kernel,
            json!({ "name": name, "version": version, "limits": limits, "sensitive": sensitive }),
        )
        .schema_version(3);
        let event = self.under_signature(event, 3);
        self.append(event)?;
        Ok(true)
    }

    /// Whether a role of `pack` has its work checked: by criteria, a checker
    /// role, or both.
    fn checked(&self, pack: &str, role: &str) -> bool {
        self.config.packs.get(pack).is_some_and(|p| p.checked(role))
    }

    /// The loaded pack an event belongs to.
    fn pack_of(&self, event: &Event) -> Option<&Pack> {
        self.config.pack(&event.scope)
    }

    /// A role of the event's pack.
    fn role_of(&self, event: &Event, role: &str) -> Option<&RoleConfig> {
        self.pack_of(event).and_then(|p| p.role(role))
    }

    /// The pack a goal-setter names, or the only one loaded.
    fn pack_named(&self, name: Option<&str>) -> Result<&Pack, String> {
        let packs: Vec<&Pack> = self.config.user_packs().collect();
        match name {
            Some(n) => packs
                .into_iter()
                .find(|p| p.name == n)
                .ok_or_else(|| format!("there is no pack `{n}` loaded")),
            None if packs.len() == 1 => Ok(packs[0]),
            None => Err(format!(
                "several packs are loaded ({}): name the pack",
                packs
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Where a goal goes: the pack named; with none, the orchestrator if
    /// there is one (D-46), else the one pack loaded.
    fn goal_scope(&self, pack: Option<&str>) -> Result<Scope, String> {
        match pack {
            None if self.config.orchestrator().is_some() => {
                Scope::pack(ORCHESTRATOR).map_err(|e| e.to_string())
            }
            _ => Ok(self.pack_named(pack)?.scope()),
        }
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
        self.submit(description, None, false)
    }

    /// Append a goal, for a project (D-40), and to run against simulators
    /// if `simulate` (FR-ACT-9), to the one loaded pack.
    pub fn submit(
        &mut self,
        description: &str,
        project: Option<&str>,
        simulate: bool,
    ) -> Result<GoalId, KernelError> {
        self.submit_to(None, description, project, simulate)
    }

    /// Append a goal for the pack named, or the one loaded (M6).
    pub fn submit_to(
        &mut self,
        pack: Option<&str>,
        description: &str,
        project: Option<&str>,
        simulate: bool,
    ) -> Result<GoalId, KernelError> {
        self.submit_as(Actor::Human, pack, description, project, simulate)
    }

    /// Append a goal from `actor`: the human, or a model client (D-56).
    fn submit_as(
        &mut self,
        actor: Actor,
        pack: Option<&str>,
        description: &str,
        project: Option<&str>,
        simulate: bool,
    ) -> Result<GoalId, KernelError> {
        let scope = self.goal_scope(pack).map_err(KernelError::Config)?;
        if let Some(p) = project
            && !valid_project_name(p)
        {
            return Err(KernelError::Config(format!(
                "`{p}` is not a project name: a project is one plain folder name"
            )));
        }
        let goal = GoalId::new();
        let mut payload = json!({ "description": description });
        let (project, from_config) = self.goal_project(&scope, project);
        if let Some(p) = project {
            payload["project"] = json!(p);
        }
        if from_config {
            payload["project_from"] = json!("config");
        }
        if simulate {
            payload["simulate"] = json!(true);
        }
        self.append(
            NewEvent::new("goal.submitted", scope, actor, payload)
                .schema_version(if from_config { 8 } else { 2 })
                .in_goal(goal, goal),
        )?;
        Ok(goal)
    }

    /// Handle queued events, and the work they start, until nothing is
    /// queued or running. Commands that arrive meanwhile are handled too; a
    /// shutdown takes effect once the work in hand is done.
    pub fn run_until_idle(&mut self) -> Result<(), KernelError> {
        loop {
            self.drain_queue()?;
            if self.live.is_empty() && self.running_tools.is_empty() {
                return Ok(());
            }
            let Ok(command) = self.commands_rx.recv() else {
                return Ok(());
            };
            self.handle_command(command)?;
        }
    }

    fn handle_command(&mut self, command: Command) -> Result<(), KernelError> {
        // Wake-ups from outside: the human, the clock, a shutdown. Reports
        // from the kernel's own worker threads are part of work in hand.
        if matches!(
            command,
            Command::Human { .. }
                | Command::Client { .. }
                | Command::TimerDue { .. }
                | Command::Shutdown
        ) {
            self.metrics.wakeups.fetch_add(1, Ordering::SeqCst);
        }
        match command {
            // A replay runs on its own thread; the human's answer waits for
            // it, the dispatcher does not.
            Command::Human {
                request: HumanRequest::Replay { invocation, model },
                reply,
                ..
            } => match self.start_replay(&invocation, model.as_deref()) {
                Ok(rx) => {
                    let tx = self.commands_tx.clone();
                    std::thread::spawn(move || {
                        if let Ok(outcome) = rx.recv() {
                            let _ = tx.send(Command::ReplayDone { outcome, reply });
                        }
                    });
                }
                Err(message) => {
                    let _ = reply.send(HumanResponse::Error { message });
                }
            },
            // A chat replay run goes on replay by replay, on threads; the
            // owner is answered once it has begun, and reads its end from
            // its record.
            Command::Human {
                request:
                    HumanRequest::ChatReplay {
                        since_ms,
                        until_ms,
                        models,
                        limit,
                        plan: false,
                    },
                reply,
                ..
            } => match self.start_chat_run(since_ms, until_ms, &models, limit) {
                Ok(plan) => {
                    if !plan["run"].is_null() {
                        self.drive_chat_run();
                    }
                    let _ = reply.send(HumanResponse::Ok { result: plan });
                }
                Err(message) => {
                    let _ = reply.send(HumanResponse::Error { message });
                }
            },
            Command::Human {
                request,
                reply,
                elevation,
            } => {
                let response = self.handle_human_from(elevation, request);
                let _ = reply.send(response);
            }
            Command::Client {
                client,
                request,
                reply,
            } => {
                let response = self.handle_client(&client, request);
                let _ = reply.send(response);
            }
            Command::TimerDue { timer } => self.timer_due(timer)?,
            Command::Shutdown => self.shutdown = true,
            Command::Agent {
                invocation,
                message,
            } => self.agent_message(invocation, message)?,
            Command::ModelDone {
                invocation,
                request_hash,
                reply,
            } => self.model_done(invocation, request_hash, reply)?,
            Command::ToolDone {
                approved,
                reply,
                record,
                duration_ms,
            } => self.tool_done(approved, reply, record, duration_ms)?,
            Command::ReplayDone { outcome, reply } => {
                let response = match self.finish_replay(outcome) {
                    Ok(result) => HumanResponse::Ok { result },
                    Err(message) => HumanResponse::Error { message },
                };
                let _ = reply.send(response);
            }
            Command::ChatRunReplayDone { outcome } => {
                self.chat_run_replayed(outcome);
                self.drive_chat_run();
            }
        }
        Ok(())
    }

    /// Start the chat replay run's next replay on its own thread, whose
    /// outcome comes back as a command; or end the run.
    fn drive_chat_run(&mut self) {
        if let chat_replay::RunStep::Replaying(rx) = self.chat_run_step() {
            let tx = self.commands_tx.clone();
            std::thread::spawn(move || {
                let outcome = rx.recv().ok();
                let _ = tx.send(Command::ChatRunReplayDone { outcome });
            });
        }
    }

    fn drain_queue(&mut self) -> Result<(), KernelError> {
        while let Some((id, hook)) = self.queue.pop_front() {
            let Some(event) = self.log.get(id)? else {
                continue;
            };
            // A pack removed meanwhile: its events wait until it is loaded.
            if self.pack_of(&event).is_none() || self.handled(&hook, &event) {
                continue;
            }
            self.metrics.hook_invocations.fetch_add(1, Ordering::SeqCst);
            match hook {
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
                    let after = self.pack_of(&event).unwrap().deadlines.escalation_s;
                    self.set_timer(&event, ESCALATION_DEADLINE, after)?
                }
                Hook::Plan => self.assign_ready(&event)?,
                Hook::Assigned => {
                    let role = event.payload["role"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    self.start_role(&role, &event)?
                }
                Hook::Done => self.complete(&event, None)?,
                Hook::Progress => self.assign_ready(&event)?,
                Hook::Criteria => self.run_criterion(&event, 0)?,
                Hook::Skill => {
                    let role = event
                        .caused_by
                        .and_then(|c| self.state.invocations.get(&c))
                        .map(|i| i.role.clone());
                    if let (Some(role), Some(goal)) = (role, event.goal) {
                        self.invoke_again(&event, &role, goal)?;
                    }
                }
                Hook::UndoWindow => self.open_undo_window(&event)?,
                Hook::TaskFailed => self.ask_about_failed_task(&event)?,
                Hook::Route => self.route_need(&event)?,
                Hook::NeedDeadline => {
                    let after = self.pack_of(&event).unwrap().deadlines.need_s;
                    self.set_timer(&event, NEED_TIMEOUT, after)?
                }
                Hook::Submit => self.submit_routed(&event)?,
                Hook::Settle => self.settle(&event)?,
                Hook::Resume => {
                    let need = event.payload["blocked"]
                        .as_str()
                        .and_then(|b| b.parse::<EventId>().ok())
                        .and_then(|b| self.state.needs.get(&b))
                        .map(|n| (n.role.clone(), n.goal));
                    if let Some((role, Some(goal))) = need {
                        self.invoke_again(&event, &role, goal)?;
                    }
                }
                Hook::Sample => self.sample(&event)?,
                Hook::Learn => self.learn(&event)?,
                Hook::Learned => self.learned(&event)?,
                Hook::ChatRequests => self.chat_requests(&event)?,
                Hook::ChatGoal => self.tell_chatbot(&event)?,
            }
        }
        Ok(())
    }

    /// Process work, then block until a command arrives. After each round of
    /// work, `stop` decides whether to return. Nothing here wakes on a timer.
    pub fn serve(&mut self, mut stop: impl FnMut(&Kernel) -> bool) -> Result<(), KernelError> {
        loop {
            self.run_until_idle()?;
            if self.shutdown || stop(self) {
                return Ok(());
            }
            let Ok(command) = self.commands_rx.recv() else {
                return Ok(());
            };
            self.handle_command(command)?;
        }
    }

    /// A timer from the clock. Deadlines of invocations and actions were
    /// handled where the work stopped; an escalation's deadline is handled
    /// here (D-36). A timer whose subject is settled does nothing.
    fn timer_due(&mut self, timer: EventId) -> Result<(), KernelError> {
        let Some(t) = self.state.timers.get(&timer).cloned() else {
            return Ok(());
        };
        if t.fired.is_some() {
            return Ok(());
        }
        if t.purpose == retention::RETENTION_NEXT {
            return self.retention_due(timer);
        }
        if t.purpose == UNDO_WINDOW {
            // The window closes: from now on the action cannot be undone.
            if let Some(set) = self.log.get(timer)? {
                self.append(kernel_event(
                    &set,
                    "timer.fired",
                    json!({ "timer_id": t.timer_id }),
                ))?;
            }
            return Ok(());
        }
        if t.purpose == NEED_TIMEOUT {
            return self.need_timed_out(timer, &t);
        }
        if t.purpose == phones::PHONE_CLAIM {
            return self.phone_claim_due(timer);
        }
        if t.purpose == CLASS3_DELAY {
            // The delay is over: the approved action may run, unless it was
            // withdrawn meanwhile (D-68).
            if let Some(set) = self.log.get(timer)? {
                self.append(kernel_event(
                    &set,
                    "timer.fired",
                    json!({ "timer_id": t.timer_id }),
                ))?;
            }
            if let Some(approved) = t.subject {
                self.queue.push_back((approved, Hook::Execute));
            }
            return Ok(());
        }
        if t.purpose != ESCALATION_DEADLINE {
            return Ok(());
        }
        let Some(subject) = t.subject else {
            return Ok(());
        };
        let Some(set) = self.log.get(timer)? else {
            return Ok(());
        };
        // A goal that has ended (cancelled, failed, done) waits for nothing:
        // its deadline passes and nothing is logged (#83), as for an
        // escalation already answered.
        if set.goal.is_some_and(|g| self.goal_finished(g.goal_id)) {
            return Ok(());
        }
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
                    || s.reviews.get(&subject).is_some_and(|r| {
                        r.answered.is_none() && r.need.is_none_or(|n| self.need_open(n))
                    })
            }
        };
        if !waiting {
            return Ok(());
        }
        let fired = self.append(kernel_event(
            &set,
            "timer.fired",
            json!({ "timer_id": t.timer_id }),
        ))?;
        // The deadline the timer was set for, from its own `timer.set`: the
        // setting may have changed since, across a restart (#83).
        let after = ((t.fires_at_ms - set.time_ms).max(0) as f64 / 1000.0).round() as u64;
        let reason = deadline_reason(after);
        let about_failed_task = self
            .state
            .reviews
            .get(&subject)
            .is_some_and(|r| r.failed_task.is_some() || r.hold.is_some());
        let sandbox_hold = self
            .state
            .reviews
            .get(&subject)
            .is_some_and(|r| r.sandbox.is_some());
        if action.is_some() || sandbox_hold {
            self.append(kernel_event(
                &fired,
                "action.rejected",
                json!({ "by": "policy", "reason": reason }),
            ))?;
        } else if about_failed_task {
            self.stop_goal(&fired, &reason)?;
        } else {
            self.fail(&fired, reason)?;
        }
        Ok(())
    }

    /// A line of work cannot go on: the task fails if the event is in one,
    /// and the human is asked what to do; otherwise the goal fails.
    fn fail(&mut self, cause: &Event, reason: String) -> Result<(), KernelError> {
        // A chatbot turn belongs to no goal: it fails alone (D-90).
        if cause.scope.as_str() == CHATBOT && cause.goal.is_none() {
            return self.chat_failed(cause, reason);
        }
        // The orchestrator could not route a need: the human is asked what
        // to do with it, and the role waits (D-112, amends D-48).
        if cause.scope.as_str() == ORCHESTRATOR
            && let Some(need) = self.need_routed_by(cause)
        {
            let reason = format!("the orchestrator could not route it: {reason}");
            return self.ask_about_need(need, cause, &reason);
        }
        let in_task = cause.goal.is_some_and(|g| g.task_id.is_some());
        let event_type = if in_task {
            "task.failed"
        } else {
            "goal.failed"
        };
        self.append(kernel_event(cause, event_type, json!({ "reason": reason })))?;
        Ok(())
    }

    /// A task has failed: ask the human whether to retry it, skip it (the
    /// tasks after it run without its work), send back an earlier task it
    /// depends on (K-4) or stop the goal. The other tasks go on meanwhile.
    fn ask_about_failed_task(&mut self, failed: &Event) -> Result<(), KernelError> {
        if self.goal_final(failed) {
            return Ok(());
        }
        let Some(task) = failed
            .goal
            .and_then(|g| g.task_id)
            .and_then(|t| self.state.tasks.get(&t))
            .cloned()
        else {
            return Ok(());
        };
        let waiting: Vec<String> = self
            .tasks_after(failed.goal, &task.item)
            .into_iter()
            .map(|i| format!("`{i}`"))
            .collect();
        let waiting = if waiting.is_empty() {
            "No other task waits for it.".to_owned()
        } else {
            format!("Waiting for it: {}.", waiting.join(", "))
        };
        let before = self.tasks_before(failed.goal, &task.item);
        let rework = if before.is_empty() {
            String::new()
        } else {
            " If the fault is in the work of a task it depends on, send that one back \
             (`rework <item>`): it gets this failure's reasons and your note, and every task \
             after it runs again."
                .to_owned()
        };
        // The reason quotes what the role's attempts were rejected for: it is
        // quoted apart from the kernel's own question (D-96).
        let question = format!(
            "Task `{}` ({}) failed, for the reason quoted. {waiting} Retry it (your note goes to \
             the role), skip it (the tasks after it run without its work), or stop the \
             goal?{rework}",
            task.item, task.role,
        );
        let reason = failed.payload["reason"]
            .as_str()
            .unwrap_or("no reason given");
        let mut options: Vec<String> = ["retry", "skip", "stop"].map(str::to_owned).into();
        options.extend(before.iter().map(|i| format!("{REWORK}{i}")));
        self.append(
            kernel_event(
                failed,
                "escalation.raised",
                json!({ "question": question, "options": options, "quoted": [reason] }),
            )
            .schema_version(4),
        )?;
        Ok(())
    }

    /// The tasks of a goal's plan, in plan order.
    fn plan_tasks(&self, goal: Option<crate::log::GoalContext>) -> Vec<&crate::state::TaskState> {
        let Some((_, order)) = goal.and_then(|g| self.state.plans.get(&g.goal_id)) else {
            return vec![];
        };
        order
            .iter()
            .filter_map(|t| self.state.tasks.get(t))
            .collect()
    }

    /// The items `item` comes after, directly or not, in plan order.
    fn tasks_before(&self, goal: Option<crate::log::GoalContext>, item: &str) -> Vec<String> {
        let tasks = self.plan_tasks(goal);
        let mut before: Vec<String> = Vec::new();
        let mut next = vec![item.to_owned()];
        while let Some(i) = next.pop() {
            for a in tasks.iter().filter(|t| t.item == i).flat_map(|t| &t.after) {
                if !before.contains(a) {
                    before.push(a.clone());
                    next.push(a.clone());
                }
            }
        }
        tasks
            .iter()
            .map(|t| t.item.clone())
            .filter(|i| before.contains(i))
            .collect()
    }

    /// The task `role` did that `item` depends on with the fewest steps
    /// between them; at the same distance, the first in plan order.
    fn nearest_before(
        &self,
        goal: Option<crate::log::GoalContext>,
        item: &str,
        role: &str,
    ) -> Option<String> {
        let tasks = self.plan_tasks(goal);
        let mut seen: Vec<String> = vec![item.to_owned()];
        let mut level: Vec<String> = vec![item.to_owned()];
        while !level.is_empty() {
            let mut up: Vec<String> = Vec::new();
            for i in &level {
                for a in tasks.iter().filter(|t| &t.item == i).flat_map(|t| &t.after) {
                    if !seen.contains(a) {
                        seen.push(a.clone());
                        up.push(a.clone());
                    }
                }
            }
            if let Some(t) = tasks
                .iter()
                .find(|t| up.contains(&t.item) && t.role == role)
            {
                return Some(t.item.clone());
            }
            level = up;
        }
        None
    }

    /// Why `item` cannot be sent back now: a task after it, other than the
    /// one that failed, is open (its role at work, or a question about it
    /// waiting), and would finish on work that is about to change.
    fn rework_blocked(
        &self,
        goal: Option<crate::log::GoalContext>,
        item: &str,
        failed: &str,
    ) -> Option<String> {
        let after = self.tasks_after(goal, item);
        self.plan_tasks(goal)
            .into_iter()
            .find(|t| t.item != failed && after.contains(&t.item) && t.open())
            .map(|t| t.item.clone())
    }

    /// Send `item` back to be done again (K-4), with `reasons`: its role is
    /// invoked again by the `task.reopened`, and every task after it is no
    /// longer done. `from`: the failed task; `by`: `human` or `pack`.
    fn reopen(
        &mut self,
        cause: &Event,
        item: &str,
        from: &str,
        reasons: Vec<String>,
        by: &str,
    ) -> Result<(), KernelError> {
        let Some(task) = self
            .plan_tasks(cause.goal)
            .into_iter()
            .find(|t| t.item == item)
            .cloned()
        else {
            return Ok(());
        };
        let reasons = if reasons.is_empty() {
            vec![format!("`{from}` failed and gave no reason")]
        } else {
            reasons
        };
        let reopens = self.tasks_after(cause.goal, item);
        let mut new = NewEvent::new(
            "task.reopened",
            cause.scope.clone(),
            Actor::Kernel,
            json!({
                "item": item,
                "role": task.role,
                "from": from,
                "reasons": reasons,
                "by": by,
                "reopens": reopens,
            }),
        )
        .caused_by(cause.id);
        new.goal = Some(task.goal);
        self.append(new)?;
        Ok(())
    }

    /// Why a task failed, for the task it sends back: the reasons of its
    /// last failed check, then the failure itself.
    fn failure_reasons(&self, task: &crate::state::TaskState) -> Result<Vec<String>, KernelError> {
        let mut out: Vec<String> = self
            .state
            .steps
            .get(&task.goal.thread())
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|id| self.state.checks.get(id))
            .find(|c| !c.passed)
            .map(|c| c.reasons.clone())
            .unwrap_or_default();
        if let Some(f) = task.failed
            && let Some(e) = self.log.get(f)?
            && let Some(r) = e.payload["reason"].as_str()
        {
            out.push(format!("`{}` failed: {r}", task.item));
        }
        Ok(out)
    }

    /// The task a failed check of `author`'s work is routed back to (K-4):
    /// the criterion's `on_fail` role's nearest task before the failed one,
    /// if nothing after that task is still open.
    fn route(&self, check: &Event, author: &str) -> Option<String> {
        let criterion = check.payload["criterion"].as_str()?;
        let role = self
            .pack_of(check)?
            .criteria
            .get(author)?
            .iter()
            .find(|c| c.name == criterion)?
            .on_fail
            .as_ref()?
            .rework
            .clone();
        let failed = check
            .goal
            .and_then(|g| g.task_id)
            .and_then(|t| self.state.tasks.get(&t))?
            .item
            .clone();
        let item = self.nearest_before(check.goal, &failed, &role)?;
        match self.rework_blocked(check.goal, &item, &failed) {
            Some(_) => None,
            None => Some(item),
        }
    }

    /// The items that come after `item`, directly or not, in plan order.
    fn tasks_after(&self, goal: Option<crate::log::GoalContext>, item: &str) -> Vec<String> {
        let Some((_, order)) = goal.and_then(|g| self.state.plans.get(&g.goal_id)) else {
            return vec![];
        };
        let tasks: Vec<&crate::state::TaskState> = order
            .iter()
            .filter_map(|t| self.state.tasks.get(t))
            .collect();
        let mut after: Vec<String> = vec![item.to_owned()];
        loop {
            let more: Vec<String> = tasks
                .iter()
                .filter(|t| !after.contains(&t.item))
                .filter(|t| t.after.iter().any(|a| after.contains(a)))
                .map(|t| t.item.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            after.extend(more);
        }
        after.remove(0);
        tasks
            .iter()
            .map(|t| t.item.clone())
            .filter(|i| after.contains(i))
            .collect()
    }

    /// End a planned goal, saying what failed, what never started and what
    /// was completed: what is missing for it to succeed.
    fn stop_goal(&mut self, cause: &Event, why: &str) -> Result<(), KernelError> {
        let Some(mut goal) = cause.goal else {
            return Ok(());
        };
        let mut failed = Vec::new();
        let mut not_started = Vec::new();
        let mut unfinished = Vec::new();
        let mut completed = Vec::new();
        if let Some((_, order)) = self.state.plans.get(&goal.goal_id) {
            for t in order.iter().filter_map(|t| self.state.tasks.get(t)) {
                let name = format!("`{}` ({})", t.item, t.role);
                if let Some(f) = t.failed {
                    let reason = self
                        .log
                        .get(f)?
                        .and_then(|e| e.payload["reason"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    failed.push(format!("{name}: {reason}"));
                } else if t.completed.is_some() {
                    completed.push(name);
                } else if t.assigned.is_none() {
                    not_started.push(name);
                } else {
                    unfinished.push(name);
                }
            }
        }
        let list = |v: &[String]| {
            if v.is_empty() {
                "none".to_owned()
            } else {
                v.join("; ")
            }
        };
        let reason = format!(
            "stopped ({why}). Failed: {}. Not started: {}. Unfinished: {}. Completed: {}.",
            list(&failed),
            list(&not_started),
            list(&unfinished),
            list(&completed)
        );
        goal.task_id = None;
        let mut new = NewEvent::new(
            "goal.failed",
            cause.scope.clone(),
            Actor::Kernel,
            json!({ "reason": reason }),
        )
        .caused_by(cause.id);
        new.goal = Some(goal);
        self.append(new)?;
        // Its roles stop working now. A model call already out is still
        // logged when it comes back (FR-MOD-3); nothing they hand in is.
        let working: Vec<EventId> = self
            .live
            .keys()
            .filter(|id| {
                self.state
                    .invocations
                    .get(id)
                    .and_then(|i| i.goal)
                    .is_some_and(|g| g.goal_id == goal.goal_id)
            })
            .copied()
            .collect();
        for id in working {
            let stopped = Err(vec!["the goal was stopped".into()]);
            match self.live.get_mut(&id) {
                // The call is logged when it comes back, then the
                // invocation ends.
                Some(l) if l.pending_call => l.ended = Some(stopped),
                _ => self.finish_invocation(id, stopped)?,
            }
        }
        Ok(())
    }

    // -- dispatch ----------------------------------------------------------

    fn append(&mut self, new: NewEvent) -> Result<Event, KernelError> {
        self.append_timed(new, None)
    }

    /// Append an event whose time is `time_ms`, the clock's reading just
    /// taken, for a payload that states a time from it (D-104).
    fn append_at(&mut self, new: NewEvent, time_ms: i64) -> Result<Event, KernelError> {
        self.append_timed(new, Some(time_ms))
    }

    fn append_timed(&mut self, new: NewEvent, time_ms: Option<i64>) -> Result<Event, KernelError> {
        let n = self.appended.entry(new.event_type.clone()).or_default();
        *n += 1;
        let n = *n;
        self.maybe_crash(true, &new.event_type, n);
        let event = match time_ms {
            Some(t) => self.log.append_at(new, t)?,
            None => self.log.append(new)?,
        };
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

    /// Queue the hooks an event wakes: the kernel's, and its own pack's
    /// roles' (FR-DSP-4). Events of no loaded pack wake nothing.
    fn enqueue(&mut self, event: &Event) {
        let Scope::Pack(pack) = &event.scope else {
            return;
        };
        let Some(roles) = self.role_hooks.get(pack) else {
            return;
        };
        for (event_type, hook) in self.hooks.iter().chain(roles) {
            if *event_type == event.event_type {
                self.queue.push_back((event.id, hook.clone()));
            }
        }
    }

    /// Whether `hook` has already handled `event`, judged from the log alone.
    fn handled(&self, hook: &Hook, event: &Event) -> bool {
        let s = &self.state;
        let action = || s.action_of.get(&event.id).and_then(|a| s.actions.get(a));
        match hook {
            Hook::Role(name) => {
                s.started.contains(&(event.id, name.clone()))
                    || s.chat_refused.contains(&event.id)
                    || self.role_of(event, name).is_none()
            }
            Hook::RunInvocation => {
                self.live.contains_key(&event.id)
                    || s.invocations.get(&event.id).is_none_or(|i| {
                        i.outcome.is_some()
                            || i.goal
                                .and_then(|g| s.goals.get(&g.goal_id))
                                .is_some_and(|g| matches!(g.status, GoalStatus::Failed { .. }))
                    })
            }
            Hook::Retry => s.handled_rejections.contains(&event.id),
            Hook::Classify => {
                action().is_none_or(|a| a.classified.is_some() || a.rejected.is_some())
                    || s.sandbox_held(event.id)
            }
            Hook::Decide => action().is_none_or(|a| {
                a.approved.is_some() || a.rejected.is_some() || a.escalated.is_some()
            }),
            // While the kill switch is engaged an approved action waits; it is
            // queued again on release.
            Hook::Execute => {
                self.supervisor.is_engaged()
                    || self.running_tools.contains(&event.id)
                    || s.sandbox_held(event.id)
                    || action().is_none_or(|a| {
                        a.executed.is_some() || a.failed.is_some() || a.rejected.is_some()
                    })
            }
            Hook::Observe => action().is_none_or(|a| a.observation.is_some()),
            Hook::Answer => match action() {
                Some(a) => a.approved.is_some() || a.rejected.is_some(),
                None => {
                    let review = event.caused_by.is_some_and(|c| s.reviews.contains_key(&c));
                    !review || s.consumed.contains(&event.id) || self.goal_final(event)
                }
            },
            Hook::Continue => {
                s.consumed.contains(&event.id)
                    || (event.event_type == "escalation.answered"
                        && !event
                            .caused_by
                            .is_some_and(|c| s.questions.contains_key(&c)))
            }
            Hook::Checker(name) => {
                let pack = self.pack_of(event);
                let checked = pack
                    .and_then(|p| p.role(name))
                    .and_then(|r| r.checks.as_deref());
                let author = s.works.get(&event.id).map(|w| w.0.as_str());
                // With criteria, the checker runs after the last one passes.
                author != checked
                    || author.is_some_and(|a| pack.is_some_and(|p| p.criteria.contains_key(a)))
                    || s.started.contains(&(event.id, name.clone()))
            }
            Hook::Verdict => s.checks.get(&event.id).is_none_or(|c| c.followed),
            Hook::Deadline => {
                // Only a role's question, a review or an action escalation.
                let relevant = event.event_type == "action.escalated"
                    || s.questions.contains_key(&event.id)
                    || s.reviews.contains_key(&event.id);
                !relevant || s.timer_for(event.id, ESCALATION_DEADLINE).is_some()
            }
            Hook::Plan | Hook::Progress => {
                self.goal_final(event) || {
                    let (ready, all_done) = self.ready_tasks(event);
                    ready.is_empty()
                        && (!all_done
                            || event.event_type == "plan.created"
                            || self.goal_review_raised(event))
                }
            }
            Hook::Assigned => {
                let role = event.payload["role"].as_str().unwrap_or_default();
                self.goal_final(event) || s.started.contains(&(event.id, role.to_owned()))
            }
            Hook::Done => {
                let Some(task) = event.goal.and_then(|g| g.task_id) else {
                    return true;
                };
                let author = s.works.get(&event.id).map(|w| w.0.as_str());
                author.is_none_or(|a| self.checked(event.scope.as_str(), a))
                    || s.tasks.get(&task).is_none_or(|t| t.completed.is_some())
            }
            Hook::Criteria => {
                let author = s.works.get(&event.id).map(|w| w.0.as_str());
                let pack = self.pack_of(event);
                author.is_none_or(|a| !pack.is_some_and(|p| p.criteria.contains_key(a)))
                    || self.goal_final(event)
                    || s.actions.values().any(|a| a.invocation == event.id)
            }
            Hook::Skill => s.consumed.contains(&event.id) || self.goal_final(event),
            Hook::TaskFailed => s.consumed.contains(&event.id) || self.goal_final(event),
            Hook::Route => {
                s.started.contains(&(event.id, ORCHESTRATOR.to_owned()))
                    || s.needs.get(&event.id).is_none_or(|n| n.resumed.is_some())
                    || self.goal_final(event)
            }
            Hook::NeedDeadline => s.timer_for(event.id, NEED_TIMEOUT).is_some(),
            Hook::Submit => {
                let n = event.payload["goals"].as_array().map_or(0, |a| a.len());
                let r = s.routings.get(&event.id);
                let settled = r.is_none_or(|r| match r.need {
                    Some(need) => s.needs.get(&need).is_none_or(|n| n.resumed.is_some()),
                    None => r.goal.is_some_and(|g| self.goal_finished(g.goal_id)),
                });
                settled
                    || s.need_asked.contains(&event.id)
                    || (r.is_some() && n > 0 && self.ready_items(event).is_empty())
            }
            Hook::Settle => {
                let Some(goal) = event.goal.map(|g| g.goal_id) else {
                    return true;
                };
                !self.goal_finished(goal)
                    || s.routed_goal
                        .get(&goal)
                        .and_then(|r| s.routings.get(r))
                        .is_none_or(|r| self.routing_settled(r))
            }
            Hook::Resume => s.consumed.contains(&event.id) || self.goal_final(event),
            Hook::Sample => self.sample_handled(event),
            Hook::Learn => self.learn_handled(event),
            Hook::Learned => event.goal.is_none_or(|g| self.goal_finished(g.goal_id)),
            Hook::ChatRequests => self.chat_requests_handled(event),
            Hook::ChatGoal => !self.chat_owed(event),
            Hook::UndoWindow => {
                // An undo with no window can be asked for at any time.
                let undoable = action()
                    .and_then(|a| self.registry.get(&a.tool))
                    .is_some_and(|t| t.undo.is_some() && t.undo_window_s.is_some());
                !undoable || self.simulated(event) || s.timer_for(event.id, UNDO_WINDOW).is_some()
            }
        }
    }

    /// Whether the event's goal runs against simulators (FR-ACT-9).
    fn simulated(&self, event: &Event) -> bool {
        event
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .is_some_and(|g| g.simulate)
    }

    /// An executed action whose tool can undo it: the human may ask for that
    /// until the window's timer fires (FR-ACT-8).
    fn open_undo_window(&mut self, executed: &Event) -> Result<(), KernelError> {
        let Some(a) = self
            .state
            .action_of
            .get(&executed.id)
            .and_then(|a| self.state.actions.get(a))
        else {
            return Ok(());
        };
        let window = self.registry.get(&a.tool).and_then(|t| t.undo_window_s);
        if let Some(window) = window
            && !self.simulated(executed)
        {
            self.set_timer(executed, UNDO_WINDOW, window)?;
        }
        Ok(())
    }

    /// Propose the check criterion number `index` of the work's author on the
    /// latest work of `cause`'s thread (FR-PACK-5). The kernel proposes it;
    /// it goes through the action gateway like any action.
    fn run_criterion(&mut self, cause: &Event, index: usize) -> Result<(), KernelError> {
        let Some(goal) = cause.goal else {
            return Ok(());
        };
        if self.goal_final(cause) {
            return Ok(());
        }
        let Some(work) = self.state.latest_work.get(&goal.thread()).copied() else {
            return Ok(());
        };
        let Some((author, hash)) = self.state.works.get(&work).cloned() else {
            return Ok(());
        };
        let Some(criterion) = self
            .pack_of(cause)
            .and_then(|p| p.criteria.get(&author))
            .and_then(|l| l.get(index))
            .cloned()
        else {
            return Ok(());
        };
        let mut arguments = criterion.arguments.clone();
        arguments["work"] = self.log.get_json(&hash)?.unwrap_or(Value::Null);
        let mut new = NewEvent::new(
            "action.proposed",
            cause.scope.clone(),
            Actor::Kernel,
            json!({ "tool": criterion.tool, "arguments": arguments, "criterion": criterion.name }),
        )
        .schema_version(2)
        .caused_by(cause.id);
        new.goal = Some(goal);
        self.append(new)?;
        Ok(())
    }

    /// A criterion's action has an outcome: its verdict on the work. What the
    /// tool returned is read for one fixed field, `passed`; nothing in it is
    /// taken as an instruction (invariant 10).
    fn criterion_verdict(
        &mut self,
        event: &Event,
        a: &crate::state::ActionState,
    ) -> Result<(), KernelError> {
        let criterion = a.criterion.clone().unwrap_or_default();
        let fail = |reason: String| {
            (
                "check.failed",
                json!({ "criterion": criterion, "reason": reason }),
            )
        };
        let (event_type, payload, actor) = match event.event_type.as_str() {
            "observation.recorded" => {
                let out = match event.payload["content"].as_str() {
                    Some(h) => self.log.get_json(h)?.unwrap_or(Value::Null),
                    None => Value::Null,
                };
                let tool = Actor::Tool {
                    name: a.tool.clone(),
                };
                match out["passed"].as_bool() {
                    Some(true) => ("check.passed", json!({ "criterion": criterion }), tool),
                    Some(false) => {
                        let reasons: Vec<&str> = out["reasons"]
                            .as_array()
                            .map(|r| r.iter().filter_map(|x| x.as_str()).collect())
                            .unwrap_or_default();
                        let reason = if reasons.is_empty() {
                            "the check gave no reason".to_owned()
                        } else {
                            reasons.join("; ")
                        };
                        let (t, p) = fail(reason);
                        (t, p, tool)
                    }
                    None => {
                        let (t, p) = fail(format!(
                            "the check's tool `{}` did not answer with `passed`",
                            a.tool
                        ));
                        (t, p, Actor::Kernel)
                    }
                }
            }
            "action.failed" => {
                let (t, p) = fail(format!(
                    "the check could not run: {}",
                    event.payload["error"].as_str().unwrap_or("no reason given")
                ));
                (t, p, Actor::Kernel)
            }
            _ => {
                let (t, p) = fail(format!(
                    "the check was refused: {}",
                    event.payload["reason"]
                        .as_str()
                        .unwrap_or("no reason given")
                ));
                (t, p, Actor::Kernel)
            }
        };
        let mut new =
            NewEvent::new(event_type, event.scope.clone(), actor, payload).caused_by(event.id);
        new.goal = event.goal;
        self.append(new)?;
        Ok(())
    }

    /// Whether the goal an event belongs to is completed or failed.
    fn goal_final(&self, event: &Event) -> bool {
        event
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .is_some_and(|g| g.status.is_final())
    }

    /// Whether the goal's final review has been raised.
    fn goal_review_raised(&self, event: &Event) -> bool {
        let Some(goal) = event.goal.map(|g| g.goal_id) else {
            return false;
        };
        self.state.reviews.values().any(|r| {
            r.goal
                .is_some_and(|g| g.goal_id == goal && g.task_id.is_none())
        })
    }

    /// The tasks of this event's plan that can start now (unassigned, every
    /// item they come after completed), and whether all are completed.
    fn ready_tasks(&self, event: &Event) -> (Vec<crate::log::TaskId>, bool) {
        let s = &self.state;
        let Some((_, order)) = event.goal.and_then(|g| s.plans.get(&g.goal_id)) else {
            return (vec![], false);
        };
        let done: HashSet<&str> = order
            .iter()
            .filter_map(|t| s.tasks.get(t))
            .filter(|t| t.completed.is_some())
            .map(|t| t.item.as_str())
            .collect();
        let ready = order
            .iter()
            .filter(|t| {
                s.tasks.get(t).is_some_and(|t| {
                    t.assigned.is_none() && t.after.iter().all(|a| done.contains(a.as_str()))
                })
            })
            .copied()
            .collect();
        (ready, done.len() == order.len())
    }

    // -- roles -------------------------------------------------------------

    fn start_role(&mut self, role: &str, trigger: &Event) -> Result<(), KernelError> {
        if self.goal_final(trigger) {
            return Ok(());
        }
        if trigger.scope.as_str() == CHATBOT {
            return self.start_chat_turn(trigger);
        }
        self.append(kernel_event(
            trigger,
            "role.invoked",
            json!({ "role": role, "attempt": 1 }),
        ))?;
        Ok(())
    }

    fn retry(&mut self, rejection: &Event) -> Result<(), KernelError> {
        if self.goal_final(rejection) {
            return Ok(());
        }
        let Some(inv) = rejection
            .caused_by
            .and_then(|c| self.state.invocations.get(&c))
            .cloned()
        else {
            return Ok(());
        };
        let max_attempts = self
            .pack_of(rejection)
            .map_or(self.config.max_attempts, |p| p.max_attempts);
        if inv.attempt < max_attempts {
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
            self.fail(rejection, reason)?;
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
                Some(a) if a.criterion.is_some() => {
                    let a = a.clone();
                    return self.criterion_verdict(event, &a);
                }
                Some(a) => (a.role.clone(), a.goal),
                None => return Ok(()),
            }
        };
        let Some(goal) = goal else { return Ok(()) };
        if self.goal_finished(goal.goal_id) {
            return Ok(());
        }
        // An action rejected because nobody answered by its deadline ends
        // its line of work: the task fails and the human is asked about it,
        // and the role is not invoked again (D-109). Done here, from the
        // rejection, so that a restart between the two still fails it.
        if event.event_type == "action.rejected" && self.rejected_at_deadline(event)? {
            let task_failed = goal
                .task_id
                .and_then(|t| self.state.tasks.get(&t))
                .is_some_and(|t| t.failed.is_some());
            if task_failed {
                return Ok(());
            }
            let reason = event.payload["reason"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            return self.fail(event, reason);
        }
        // A role that keeps repeating the same step waits for the human
        // (D-122), as work a budget stopped does.
        if event.event_type == "observation.recorded" {
            let run = self.state.repeat_run(goal.thread());
            let pack = self
                .state
                .goals
                .get(&goal.goal_id)
                .map(|g| g.pack.clone())
                .unwrap_or_default();
            if run > 0 && run >= self.state.repeat_limit(&pack) {
                return self.repeat_hold(event, &role, run);
            }
        }
        self.invoke_again(event, &role, goal)
    }

    /// `role`'s last `run` steps each repeated an earlier step of its task,
    /// with the same tool, arguments and observation (D-122): the task
    /// waits for the human, who lets it go on (`continue`, which starts the
    /// count again) or stops the goal. No answer by the escalation deadline
    /// stops it (D-36).
    fn repeat_hold(&mut self, observed: &Event, role: &str, run: u64) -> Result<(), KernelError> {
        let tool = self
            .state
            .action_of
            .get(&observed.id)
            .and_then(|a| self.state.actions.get(a))
            .map(|a| a.tool.clone())
            .unwrap_or_default();
        let reason = format!("it repeated the same step {run} times in a row");
        let question = format!(
            "`{role}` repeated the same step {run} times in a row: `{tool}`, with the same \
             arguments and the same result each time. It waits for you. Answer `continue` to \
             let it go on, or `stop` to stop the goal."
        );
        self.append(
            kernel_event(
                observed,
                "escalation.raised",
                json!({
                    "question": question,
                    "options": ["continue", "stop"],
                    "hold": { "role": role, "reason": reason, "repeat": true },
                }),
            )
            .schema_version(6),
        )?;
        Ok(())
    }

    /// Whether `rejected` (an `action.rejected`) came from an escalation's
    /// deadline: its cause is that timer's `timer.fired`.
    fn rejected_at_deadline(&self, rejected: &Event) -> Result<bool, KernelError> {
        let Some(cause) = rejected.caused_by else {
            return Ok(false);
        };
        let Some(fired) = self.log.get(cause)? else {
            return Ok(false);
        };
        Ok(fired.event_type == "timer.fired"
            && fired
                .caused_by
                .and_then(|set| self.state.timers.get(&set))
                .is_some_and(|t| t.purpose == ESCALATION_DEADLINE))
    }

    /// Invoke `role` again toward `goal`, caused by `event`, unless the goal
    /// has used up its invocations or a budget.
    fn invoke_again(
        &mut self,
        event: &Event,
        role: &str,
        goal: crate::log::GoalContext,
    ) -> Result<(), KernelError> {
        let used = self
            .state
            .thread_invocations
            .get(&goal.thread())
            .copied()
            .unwrap_or(0);
        let max = self
            .pack_of(event)
            .map_or(self.config.max_invocations_per_goal, |p| {
                p.max_invocations_per_goal
            });
        if used >= max {
            return self.fail(
                event,
                format!("the goal used its {max} role invocations without finishing"),
            );
        }
        let calls_model = self.calls_model(event, role);
        let budget = self.budget_refusal(event.scope.as_str(), goal.root_goal_id, calls_model);
        if let Some(reason) = budget {
            self.hold(event, role, reason, false)?;
        } else {
            self.append(kernel_event(
                event,
                "role.invoked",
                json!({ "role": role, "attempt": 1 }),
            ))?;
        }
        Ok(())
    }

    /// Start one role invocation in a fresh sandboxed agent process, or
    /// queue it while `max_parallel` invocations are running.
    fn run_invocation(&mut self, invoked: &Event) -> Result<(), KernelError> {
        if self.live.contains_key(&invoked.id) || self.waiting.contains(&invoked.id) {
            return Ok(());
        }
        if self.live.len() >= self.config.max_parallel as usize {
            self.waiting.push_back(invoked.id);
            return Ok(());
        }
        let inv = self.state.invocations[&invoked.id].clone();
        let pack = invoked.scope.as_str().to_owned();
        let Some(role) = self.role_of(invoked, &inv.role).cloned() else {
            return self.reject(
                invoked,
                &inv.role,
                inv.attempt,
                vec![format!("role `{}` is not configured", inv.role)],
            );
        };
        let context = self.assemble_context(invoked.id, &role)?;
        let deadline = self.pack_of(invoked).unwrap().deadlines.invocation_s;
        self.set_timer(invoked, INVOCATION_TIMEOUT, deadline)?;
        let spawned = match self.handlers.get(&(pack.clone(), role.name.clone())) {
            Some((path, _)) => self.sandbox.spawn_program(path),
            None => self.sandbox.spawn(),
        };
        let mut agent = match spawned {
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
                // The role is told what its grant covers (B-80).
                description: match role.tool_arguments.get(&t.name) {
                    Some(schema) => format!(
                        "{}\nThis role may use it only with arguments that also match this \
                         JSON Schema: {schema}",
                        t.description
                    ),
                    None => t.description.clone(),
                },
                input_schema: t.input_schema.clone(),
            })
            .collect();
        let invoke = KernelToAgent::Invoke {
            protocol: PROTOCOL_VERSION,
            role: RoleSpec {
                name: role.name.clone(),
                instructions: if role.routes {
                    self.routing_instructions(&role)
                } else if role.chats {
                    self.chat_instructions(&role)
                } else if role.learns {
                    self.learning_instructions(&role)
                } else {
                    role.instructions.clone()
                },
                needs: self.may_need(&role),
                chat: role.chats,
                output_schema: role.work_schema(),
                tools,
                skills: role
                    .skills
                    .iter()
                    .filter(|s| self.skills.get(s).is_some())
                    .map(|s| SkillSpec {
                        name: s.clone(),
                        description: self.skill_description(s),
                    })
                    .collect(),
            },
            context,
        };
        // The input must fit the protocol's line, or the agent cannot read
        // it (B-101): loading earlier results can carry it past (D-81). Said
        // plainly, rather than as an agent that ended with nothing.
        let size = serde_json::to_string(&invoke).map_or(0, |s| s.len());
        if size > crate::protocol::MAX_LINE_BYTES {
            if let Some(k) = agent.killer() {
                k.kill();
            }
            return self.reject(
                invoked,
                &role.name,
                inv.attempt,
                vec![format!(
                    "the role's input is {size} bytes, past the protocol's limit of {} bytes for \
                     one message, so the agent cannot read it",
                    crate::protocol::MAX_LINE_BYTES
                )],
            );
        }
        // The exact input, so the invocation can be replayed (FR-AUD-1).
        // Started again after a crash with the same input, it is not logged
        // twice; with another, the log says so.
        let input = self.log.put_json(&to_value(&invoke))?;
        if self.state.inputs.get(&invoked.id) != Some(&input) {
            self.append(kernel_event(
                invoked,
                "role.started",
                json!({ "input": input }),
            ))?;
        }
        let guard = self.supervisor.watch_agent(invoked.id, agent.killer());
        if let Err(e) = agent.send(&invoke) {
            drop(guard);
            return self.reject(
                invoked,
                &role.name,
                inv.attempt,
                vec![format!("could not reach the agent process: {e}")],
            );
        }
        let (writer, mut reader) = agent.split();
        let tx = self.commands_tx.clone();
        let id = invoked.id;
        std::thread::spawn(move || {
            loop {
                let message = reader.recv();
                let last = !matches!(message, Some(AgentToKernel::ModelRequest { .. }));
                let sent = tx.send(Command::Agent {
                    invocation: id,
                    message,
                });
                if sent.is_err() || last {
                    break;
                }
            }
        });
        self.live.insert(
            id,
            Live {
                pack,
                role,
                attempt: inv.attempt,
                writer,
                _guard: guard,
                calls: 0,
                model_version: String::new(),
                refused: None,
                pending_call: false,
                ended: None,
            },
        );
        Ok(())
    }

    /// The next message from a running agent.
    fn agent_message(
        &mut self,
        invocation: EventId,
        message: Option<AgentToKernel>,
    ) -> Result<(), KernelError> {
        let Some(live) = self.live.get_mut(&invocation) else {
            return Ok(());
        };
        if live.pending_call && !matches!(message, Some(AgentToKernel::ModelRequest { .. })) {
            live.ended = Some(Err(vec![
                "the agent process ended without a proposal".into(),
            ]));
            return Ok(());
        }
        match message {
            Some(AgentToKernel::ModelRequest { request }) => {
                self.model_request(invocation, request)
            }
            Some(AgentToKernel::Proposal { output }) => {
                self.finish_invocation(invocation, Ok(output))
            }
            Some(AgentToKernel::NoProposal { reason }) => {
                self.finish_invocation(invocation, Err(vec![reason]))
            }
            Some(AgentToKernel::ProbeResults { .. }) | None => self.finish_invocation(
                invocation,
                Err(vec!["the agent process ended without a proposal".into()]),
            ),
        }
    }

    /// The agent has handed in its proposal, or failed to: end its process,
    /// let a waiting invocation start, and act on the outcome.
    fn finish_invocation(
        &mut self,
        id: EventId,
        outcome: Result<Value, Vec<String>>,
    ) -> Result<(), KernelError> {
        let Some(live) = self.live.remove(&id) else {
            return Ok(());
        };
        let Live {
            role,
            attempt,
            writer,
            _guard,
            model_version,
            refused,
            ..
        } = live;
        drop(_guard);
        writer.finish();
        if let Some(next) = self.waiting.pop_front() {
            self.queue.push_front((next, Hook::RunInvocation));
        }
        let Some(invoked) = self.log.get(id)? else {
            return Ok(());
        };
        // The goal ended while the role worked (cancelled, or stopped):
        // what it hands in now belongs to no goal, and is dropped.
        if self.goal_final(&invoked) {
            return Ok(());
        }

        if let Some((reason, provider)) = refused {
            // FR-MOD-5: the call was refused before it was made, and why is
            // logged. The work waits for the human (B-84).
            return self.hold(
                &invoked,
                &role.name,
                format!("model call refused: {reason}"),
                provider,
            );
        }
        if self.supervisor.timed_out(id) {
            self.log_timeout(id, INVOCATION_TIMEOUT)?;
            return self.reject(
                &invoked,
                &role.name,
                attempt,
                vec![format!(
                    "the invocation did not finish within its {} s deadline",
                    self.pack_of(&invoked)
                        .map_or(self.config.deadlines.invocation_s, |p| p
                            .deadlines
                            .invocation_s)
                )],
            );
        }

        let proposal = outcome.and_then(|o| Proposal::parse(&o).map_err(|e| vec![e]));
        let actor = self.role_actor(invoked.scope.as_str(), &role, &model_version, invoked.goal);
        if role.chats && matches!(proposal, Ok(ref p) if !matches!(p, Proposal::Work(_))) {
            return self.reject(
                &invoked,
                &role.name,
                attempt,
                vec![
                    "the chatbot hands in work, {\"reply\": ..., \"requests\": [...]}; it \
                     proposes no action, question, skill, result or need"
                        .into(),
                ],
            );
        }
        match proposal {
            Ok(Proposal::Work(output)) => match validate(&role.work_schema(), &output) {
                Ok(()) if role.chats => self.chat_reply(&invoked, actor, &output),
                Ok(()) if role.routes => match self.route_errors(&invoked, &output)? {
                    errors if errors.is_empty() => {
                        self.append(
                            role_event(&invoked, actor, "goals.routed", output).schema_version(2),
                        )?;
                        Ok(())
                    }
                    errors => self.reject(&invoked, &role.name, attempt, errors),
                },
                Ok(()) if role.learns => match self.learning_errors(&invoked, &output) {
                    errors if errors.is_empty() => self.propose_knowledge(&invoked, actor, &output),
                    errors => self.reject(&invoked, &role.name, attempt, errors),
                },
                Ok(()) if role.checks.is_some() => self.record_verdict(&invoked, actor, &output),
                Ok(()) if role.plans => match self.plan_errors(&invoked, &output) {
                    errors if errors.is_empty() => self.record_plan(&invoked, actor, &output),
                    errors => self.reject(&invoked, &role.name, attempt, errors),
                },
                Ok(()) => self.accept(&invoked, actor, &output),
                Err(reasons) => self.reject(&invoked, &role.name, attempt, reasons),
            },
            Ok(Proposal::Action { tool, arguments }) => {
                self.append(role_event(
                    &invoked,
                    actor,
                    "action.proposed",
                    json!({ "tool": tool, "arguments": arguments }),
                ))?;
                Ok(())
            }
            Ok(Proposal::Question { text, options }) => {
                self.append(role_event(
                    &invoked,
                    actor,
                    "escalation.raised",
                    json!({ "question": text, "options": options }),
                ))?;
                Ok(())
            }
            Ok(Proposal::Skill(request)) => self.load_skill(&invoked, &role, attempt, &request),
            Ok(Proposal::GoalResult(handle)) => self.load_result(&invoked, &role, attempt, &handle),
            Ok(Proposal::Need(text)) if self.may_need(&role) => {
                self.append(role_event(
                    &invoked,
                    actor,
                    "task.blocked",
                    json!({ "need": text }),
                ))?;
                Ok(())
            }
            Ok(Proposal::Need(_)) => self.reject(
                &invoked,
                &role.name,
                attempt,
                vec![
                    "this role may not propose a need: there is no orchestrator to route it, \
                     or the role routes or checks"
                        .into(),
                ],
            ),
            Err(reasons) => self.reject(&invoked, &role.name, attempt, reasons),
        }
    }

    /// A role may propose a need while an orchestrator is there to route it,
    /// unless it is the orchestrator or a checker (D-48).
    fn may_need(&self, role: &RoleConfig) -> bool {
        self.config.orchestrator().is_some() && !role.routes && !role.chats && role.checks.is_none()
    }

    /// What the schema cannot say about a routing: each goal is for a pack
    /// that is loaded, and names a plain project if any (D-46); the ids are
    /// unique, and `after` names other goals of the list with no cycle
    /// (D-79). A sensitive pack's need goes only to sensitive packs (D-108).
    fn route_errors(&self, invoked: &Event, routing: &Value) -> Result<Vec<String>, KernelError> {
        let mut errors = Vec::new();
        let goals = routing["goals"].as_array().cloned().unwrap_or_default();
        if let Some(need) = self.need_routed_by(invoked)
            && let Some(blocked) = self.log.get(need)?
            && self.sensitive_pack(blocked.scope.as_str())
        {
            errors.extend(sensitive::sensitive_need_errors(&goals, &|p| {
                self.sensitive_pack(p)
            }));
        }
        let mut ids = HashSet::new();
        for g in &goals {
            if let Some(id) = g["id"].as_str()
                && !ids.insert(id)
            {
                errors.push(format!("goal `{id}` appears twice"));
            }
        }
        errors.extend(order_errors(&goals, "goal"));
        for g in &goals {
            let pack = g["pack"].as_str().unwrap_or_default();
            if self.pack_named(Some(pack)).is_err() {
                errors.push(format!(
                    "there is no pack `{pack}`; route only to the packs listed"
                ));
            }
            if let Some(p) = g["project"].as_str()
                && !valid_project_name(p)
            {
                errors.push(format!("`{p}` is not a project name"));
            }
        }
        Ok(errors)
    }

    /// The need an orchestrator's event is routing, if it routes one.
    fn need_routed_by(&self, event: &Event) -> Option<EventId> {
        let s = &self.state;
        let inv = if s.invocations.contains_key(&event.id) {
            Some(event.id)
        } else {
            event.caused_by.filter(|c| s.invocations.contains_key(c))
        }?;
        s.need_of_trigger(s.invocations[&inv].trigger)
    }

    /// Wake the orchestrator on a need (D-48): its invocation is in the
    /// orchestrator's scope, toward the goal that has the need.
    fn route_need(&mut self, blocked: &Event) -> Result<(), KernelError> {
        if self.goal_final(blocked) {
            return Ok(());
        }
        if self.config.orchestrator().is_none() {
            return self.resume_need(
                blocked.id,
                blocked,
                false,
                vec![],
                Some("there is no orchestrator to route it".into()),
            );
        }
        if self.sensitive_pack(blocked.scope.as_str())
            && self.hosted_pack(self.config.orchestrator())
        {
            return self.resume_need(
                blocked.id,
                blocked,
                false,
                vec![],
                Some(sensitive::LOCAL_ORCHESTRATOR_ONLY.into()),
            );
        }
        let mut new = NewEvent::new(
            "role.invoked",
            Scope::pack(ORCHESTRATOR)?,
            Actor::Kernel,
            json!({ "role": ORCHESTRATOR, "attempt": 1 }),
        )
        .caused_by(blocked.id);
        new.goal = blocked.goal;
        self.append(new)?;
        Ok(())
    }

    /// Submit the goals the orchestrator routed, each to its pack, with its
    /// parent and depth (FR-UP-4, FR-UP-5). Nothing to submit, or a tree
    /// already at its depth limit, settles at once.
    fn submit_routed(&mut self, routed: &Event) -> Result<(), KernelError> {
        let Some(r) = self.state.routings.get(&routed.id).cloned() else {
            return Ok(());
        };
        let Some(ctx) = r.goal else { return Ok(()) };
        let proposals = routed.payload["goals"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let parent = self.state.goals.get(&ctx.goal_id).cloned();
        let depth = parent.as_ref().map_or(0, |g| g.depth) + 1;
        let unsettled = |why: String| (why, r.need);
        let stop = if proposals.is_empty() {
            Some(unsettled(match r.need {
                Some(_) => "no pack can meet this need".into(),
                None => "no pack can take this goal".into(),
            }))
        } else if depth > self.config.max_goal_depth {
            Some(unsettled(format!(
                "the tree of goals is at its depth limit of {} (FR-UP-5)",
                self.config.max_goal_depth
            )))
        } else {
            None
        };
        if let Some((why, need)) = stop {
            return match need {
                // No pack can meet it: only the human can (D-112).
                Some(need) if proposals.is_empty() => self.ask_about_need(need, routed, &why),
                Some(need) => self.resume_need(need, routed, false, vec![], Some(why)),
                None => {
                    let mut new = kernel_event(routed, "goal.failed", json!({ "reason": why }));
                    new.goal = Some(crate::log::GoalContext {
                        task_id: None,
                        ..ctx
                    });
                    self.append(new)?;
                    Ok(())
                }
            };
        }
        self.submit_ready(routed)
    }

    /// The goals of a routing that may be submitted now (D-79), in its
    /// order: not submitted yet, and each goal they come after completed.
    fn ready_items(&self, routed: &Event) -> Vec<usize> {
        let Some(r) = self.state.routings.get(&routed.id) else {
            return vec![];
        };
        let goals = routed.payload["goals"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let index: HashMap<&str, usize> = goals
            .iter()
            .enumerate()
            .filter_map(|(n, g)| g["id"].as_str().map(|id| (id, n)))
            .collect();
        (0..goals.len())
            .filter(|n| {
                !r.items.contains_key(n)
                    && after_of(&goals[*n]).iter().all(|a| {
                        index
                            .get(a)
                            .and_then(|m| r.items.get(m))
                            .is_some_and(|g| self.goal_completed(*g))
                    })
            })
            .collect()
    }

    /// A goal that finished and did not fail.
    fn goal_completed(&self, goal: GoalId) -> bool {
        self.goal_finished(goal)
            && !matches!(
                self.state.goals.get(&goal).map(|g| &g.status),
                Some(GoalStatus::Failed { .. })
            )
    }

    /// Submit each goal of a routing that is ready (D-79), to its pack,
    /// with its parent and depth. In a routing that orders its goals, each
    /// names its place in the routing's list (`goal.submitted` version 7).
    fn submit_ready(&mut self, routed: &Event) -> Result<(), KernelError> {
        let Some(ctx) = self.state.routings.get(&routed.id).and_then(|r| r.goal) else {
            return Ok(());
        };
        let proposals = routed.payload["goals"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let ordered = proposals.iter().any(|g| !after_of(g).is_empty());
        let parent = self.state.goals.get(&ctx.goal_id).cloned();
        let depth = parent.as_ref().map_or(0, |g| g.depth) + 1;
        for n in self.ready_items(routed) {
            let g = &proposals[n];
            let pack = g["pack"].as_str().unwrap_or_default();
            let mut payload = json!({
                "description": g["description"],
                "parent": ctx.goal_id.to_string(),
                "depth": depth,
            });
            if ordered {
                payload["item"] = json!(n);
            }
            // The routing's project, else the pack's configured one
            // (D-113), else the parent's.
            let scope = Scope::pack(pack)?;
            let (project, from_config) = match self.goal_project(&scope, g["project"].as_str()) {
                (None, _) => (parent.as_ref().and_then(|p| p.project.clone()), false),
                named => named,
            };
            if let Some(p) = project {
                payload["project"] = json!(p);
            }
            if from_config {
                payload["project_from"] = json!("config");
            }
            if parent.as_ref().is_some_and(|p| p.simulate) {
                payload["simulate"] = json!(true);
            }
            let version = match (ordered, from_config) {
                (false, false) => 3,
                (true, false) => 7,
                (false, true) => 9,
                (true, true) => 11,
            };
            self.append(
                NewEvent::new("goal.submitted", scope, Actor::Orchestrator, payload)
                    .schema_version(version)
                    .in_goal(ctx.root_goal_id, GoalId::new())
                    .caused_by(routed.id),
            )?;
        }
        Ok(())
    }

    /// Whether what a routing was for is settled: its need resumed, or the
    /// goal it was for finished.
    fn routing_settled(&self, r: &crate::state::Routing) -> bool {
        match r.need {
            Some(need) => self
                .state
                .needs
                .get(&need)
                .is_none_or(|n| n.resumed.is_some() || n.timed_out.is_some()),
            None => r.goal.is_none_or(|g| self.goal_finished(g.goal_id)),
        }
    }

    /// A goal the orchestrator submitted has finished. The goals that come
    /// after it, if it completed, are submitted once ready (D-79). Once
    /// every goal of its routing has finished and no more can start, resume
    /// the need with their outcomes, or finish the goal they were for:
    /// completed if each goal was submitted and completed (D-46, D-48).
    fn settle(&mut self, finished: &Event) -> Result<(), KernelError> {
        let Some(goal) = finished.goal.map(|g| g.goal_id) else {
            return Ok(());
        };
        let Some(rid) = self.state.routed_goal.get(&goal).copied() else {
            return Ok(());
        };
        if self.routing_settled(&self.state.routings[&rid]) {
            return Ok(());
        }
        let Some(routed) = self.log.get(rid)? else {
            return Ok(());
        };
        self.submit_ready(&routed)?;
        let r = self.state.routings[&rid].clone();
        if !self.ready_items(&routed).is_empty() || !r.goals.iter().all(|g| self.goal_finished(*g))
        {
            return Ok(());
        }
        // The goals never submitted: each comes after one that failed. Each
        // is named by its `id`, or its number in the list, and its pack, so
        // two goals for one pack can be told apart.
        let not_started: Vec<String> = routed.payload["goals"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(n, _)| !r.items.contains_key(n))
            .map(|(n, g)| {
                let name = g["id"]
                    .as_str()
                    .map_or_else(|| format!("number {}", n + 1), |id| format!("`{id}`"));
                format!("goal {name} (`{}`)", g["pack"].as_str().unwrap_or_default())
            })
            .collect();
        let mut outcomes = Vec::new();
        let mut failed = Vec::new();
        for g in &r.goals {
            let state = &self.state.goals[g];
            let (status, summary) = match self.goal_result(*g)? {
                Some((GoalStatus::Failed { reason }, _)) => ("failed", reason),
                Some((_, output)) => (
                    "completed",
                    output
                        .and_then(|o| o["summary"].as_str().map(str::to_owned))
                        .unwrap_or_default(),
                ),
                None => ("failed", String::new()),
            };
            if status == "failed" {
                failed.push(format!("`{}`: {summary}", state.pack));
            }
            outcomes.push(json!({
                "goal": g.to_string(),
                "pack": state.pack,
                "status": status,
                "summary": summary,
            }));
        }
        let met = failed.is_empty() && not_started.is_empty();
        let reason = (!met).then(|| {
            let mut why = format!("a goal routed for it failed: {}", failed.join("; "));
            if !not_started.is_empty() {
                why.push_str(&format!(
                    "; not started, as each comes after one that did not complete: {}",
                    not_started.join(", ")
                ));
            }
            why
        });
        match r.need {
            Some(need) => self.resume_need(need, finished, met, outcomes, reason),
            None => {
                let Some(ctx) = r.goal else { return Ok(()) };
                if self.goal_finished(ctx.goal_id) {
                    return Ok(());
                }
                let (event_type, payload) = if met {
                    let summary = format!(
                        "all {} goals are done: {}",
                        outcomes.len(),
                        outcomes
                            .iter()
                            .map(|o| format!(
                                "`{}`: {}",
                                o["pack"].as_str().unwrap_or_default(),
                                o["summary"].as_str().unwrap_or_default()
                            ))
                            .collect::<Vec<_>>()
                            .join("; ")
                    );
                    ("goal.completed", json!({ "summary": summary }))
                } else {
                    ("goal.failed", json!({ "reason": reason.unwrap() }))
                };
                let mut new = NewEvent::new(
                    event_type,
                    Scope::pack(ORCHESTRATOR)?,
                    Actor::Kernel,
                    payload,
                )
                .caused_by(finished.id);
                new.goal = Some(crate::log::GoalContext {
                    task_id: None,
                    ..ctx
                });
                self.append(new)?;
                Ok(())
            }
        }
    }

    /// Resume the task blocked on `need` (FR-UP-3), once: met or not, with
    /// the outcomes of the goals routed for it.
    fn resume_need(
        &mut self,
        need: EventId,
        cause: &Event,
        met: bool,
        outcomes: Vec<Value>,
        reason: Option<String>,
    ) -> Result<(), KernelError> {
        self.resume_need_with(need, cause, met, outcomes, reason, None)
    }

    /// Resume the task blocked on `need`, with the human's `answer` when
    /// they answered it themselves (`task.resumed` version 3, D-112).
    fn resume_need_with(
        &mut self,
        need: EventId,
        cause: &Event,
        met: bool,
        outcomes: Vec<Value>,
        reason: Option<String>,
        answer: Option<&str>,
    ) -> Result<(), KernelError> {
        let Some(n) = self.state.needs.get(&need).cloned() else {
            return Ok(());
        };
        if n.resumed.is_some() || n.timed_out.is_some() {
            return Ok(());
        }
        let Some(blocked) = self.log.get(need)? else {
            return Ok(());
        };
        let mut payload = json!({ "blocked": need.to_string(), "met": met, "outcomes": outcomes });
        if let Some(r) = reason {
            payload["reason"] = json!(r);
        }
        if let Some(a) = answer {
            payload["answer"] = json!(a);
        }
        let mut new = NewEvent::new(
            "task.resumed",
            blocked.scope.clone(),
            Actor::Kernel,
            payload,
        )
        .schema_version(if answer.is_some() { 3 } else { 2 })
        .caused_by(cause.id);
        new.goal = n.goal;
        self.append(new)?;
        Ok(())
    }

    /// Whether a need is still open: not resumed, not timed out, and its
    /// goal not finished.
    fn need_open(&self, need: EventId) -> bool {
        self.state.needs.get(&need).is_some_and(|n| {
            n.resumed.is_none()
                && n.timed_out.is_none()
                && n.goal.is_none_or(|g| !self.goal_finished(g.goal_id))
        })
    }

    /// The orchestrator could not route `need` (D-112): it failed, or no
    /// pack can meet the need. Ask the human, in the task's pack and goal,
    /// whether to answer it, retry the routing or stop the goal. The role
    /// is not invoked while the question waits. Once per `cause`.
    fn ask_about_need(
        &mut self,
        need: EventId,
        cause: &Event,
        reason: &str,
    ) -> Result<(), KernelError> {
        if self.state.need_asked.contains(&cause.id) || !self.need_open(need) {
            return Ok(());
        }
        let Some(n) = self.state.needs.get(&need).cloned() else {
            return Ok(());
        };
        let Some(blocked) = self.log.get(need)? else {
            return Ok(());
        };
        let task = n
            .goal
            .and_then(|g| g.task_id)
            .and_then(|t| self.state.tasks.get(&t))
            .map_or_else(
                || format!("role `{}`", n.role),
                |t| format!("task `{}` ({})", t.item, t.role),
            );
        // The need and the reason are quoted apart from the kernel's own
        // question (D-96).
        let question = format!(
            "The orchestrator could not route a need of {task}, quoted with the reason. \
             Answer it yourself (`answer`, with a note: the note is given to the role as \
             the answer), retry the routing (`retry`), or stop the goal (`stop`)?"
        );
        let mut new = NewEvent::new(
            "escalation.raised",
            blocked.scope.clone(),
            Actor::Kernel,
            json!({
                "question": question,
                "quoted": [n.text, reason],
                "options": NEED_ANSWERS,
                "need": need.to_string(),
            }),
        )
        .schema_version(5)
        .caused_by(cause.id);
        new.goal = n.goal;
        self.append(new)?;
        Ok(())
    }

    /// The human's answer about a need the orchestrator could not route
    /// (D-112): resume the task with their answer, invoke the orchestrator
    /// again, or stop the goal.
    fn answer_need(&mut self, answered: &Event, need: EventId) -> Result<(), KernelError> {
        if !self.need_open(need) {
            return Ok(());
        }
        let note = answered.payload["note"].as_str();
        match answered.payload["answer"].as_str() {
            Some("answer") => {
                let Some(note) = note else { return Ok(()) };
                self.resume_need_with(need, answered, true, vec![], None, Some(note))
            }
            Some("retry") => {
                let Some(goal) = self.state.needs.get(&need).and_then(|n| n.goal) else {
                    return Ok(());
                };
                // The orchestrator's invocations count against the goal's
                // cap, as its first one did.
                let used = self
                    .state
                    .thread_invocations
                    .get(&goal.thread())
                    .copied()
                    .unwrap_or(0);
                let max = self
                    .pack_of(answered)
                    .map_or(self.config.max_invocations_per_goal, |p| {
                        p.max_invocations_per_goal
                    });
                if used >= max {
                    return self.fail(
                        answered,
                        format!("the goal used its {max} role invocations without finishing"),
                    );
                }
                let mut new = NewEvent::new(
                    "role.invoked",
                    Scope::pack(ORCHESTRATOR)?,
                    Actor::Kernel,
                    json!({ "role": ORCHESTRATOR, "attempt": 1 }),
                )
                .caused_by(answered.id);
                new.goal = Some(goal);
                self.append(new)?;
                Ok(())
            }
            _ => self.stop_goal(
                answered,
                note.unwrap_or("the human stopped it: the orchestrator could not route a need"),
            ),
        }
    }

    /// A need's deadline: unless it is settled, the task times out and
    /// fails as any task does (FR-UP-3).
    fn need_timed_out(
        &mut self,
        timer: EventId,
        t: &crate::state::TimerState,
    ) -> Result<(), KernelError> {
        let Some(subject) = t.subject else {
            return Ok(());
        };
        let open = self
            .state
            .needs
            .get(&subject)
            .is_some_and(|n| n.resumed.is_none() && n.timed_out.is_none());
        if !open {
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
        let timed_out = self.append(kernel_event(
            &fired,
            "task.timed_out",
            json!({ "timer_id": t.timer_id }),
        ))?;
        let after = self
            .pack_of(&set)
            .map_or(self.config.deadlines.need_s, |p| p.deadlines.need_s);
        self.fail(
            &timed_out,
            format!("the need was not met within its deadline of {after} s (FR-UP-3)"),
        )
    }

    /// Any budget that refuses more work toward `root` in `scope`: the root
    /// goal's, then the daily ones. The model-call and spend budgets refuse
    /// only a role that calls a model (`calls_model`): a handler's work
    /// spends none (B-85).
    fn budget_refusal(&self, scope: &str, root: GoalId, calls_model: bool) -> Option<String> {
        let spent = self.state.budget_used(root, scope);
        let budgets = self.state.budgets(scope);
        let calls = || {
            policy::model_call_refused(spent, budgets)
                .or_else(|| self.day_refusal(scope, Some(root), false))
        };
        calls_model
            .then(calls)
            .flatten()
            .or_else(|| policy::action_refused(spent, budgets))
            .or_else(|| self.day_refusal(scope, Some(root), true))
    }

    /// Whether `role`, in `event`'s pack, calls a model: every role but a
    /// handler. A role no pack knows is taken to call one.
    fn calls_model(&self, event: &Event, role: &str) -> bool {
        self.role_of(event, role)
            .is_none_or(|r| r.handler.is_none())
    }

    /// A budget stopped `role`'s work: it waits for the human, who may
    /// raise the budget and answer `continue`, or `stop` the goal (B-84).
    /// Nothing is lost meanwhile; with no answer by the escalation deadline
    /// the goal stops (D-36).
    /// `provider`: the model provider's usage limit stopped it, not a
    /// budget; it can only be waited out.
    fn hold(
        &mut self,
        cause: &Event,
        role: &str,
        reason: String,
        provider: bool,
    ) -> Result<(), KernelError> {
        if self.goal_final(cause) {
            return Ok(());
        }
        // No goal waits on a chatbot turn: the owner sees why it ended, and
        // says something again once the limit allows (D-90).
        if cause.scope.as_str() == CHATBOT && cause.goal.is_none() {
            return self.chat_failed(cause, reason);
        }
        // The orchestrator's own budget is raised in its scope (D-116).
        let (pack, whose) = if cause.scope.as_str() == ORCHESTRATOR {
            (ORCHESTRATOR.to_owned(), "the orchestrator's")
        } else {
            let pack = cause
                .goal
                .and_then(|g| self.state.goals.get(&g.goal_id))
                .map(|g| g.pack.clone())
                .unwrap_or_default();
            (pack, "the pack's")
        };
        let open_root = cause
            .goal
            .and_then(|g| self.state.open_root_of(g.root_goal_id))
            .map(|r| format!(", `--goal {r}` for the open root's own"))
            .unwrap_or_default();
        let question = if provider {
            format!(
                "The model provider's usage limit stopped the work of `{role}`: {reason}. It \
                 waits for you. Answer `continue` once the limit has reset, or `stop` to stop \
                 the goal."
            )
        } else {
            format!(
                "A budget stopped the work of `{role}`: {reason}. It waits for you. Raise the \
                 budget (`byleave policy set KEY VALUE --pack {pack}` for {whose}, \
                 `--global` for the daily ones every pack shares{open_root}), then answer \
                 `continue`; or answer `stop` to stop the goal."
            )
        };
        self.append(
            kernel_event(
                cause,
                "escalation.raised",
                json!({
                    "question": question,
                    "options": ["continue", "stop"],
                    "hold": { "role": role, "reason": reason },
                }),
            )
            .schema_version(2),
        )?;
        Ok(())
    }

    /// Why a budget shared beyond one goal refuses the next model call or
    /// action in `scope`: the daily ones (D-47), the pack's own, then that
    /// of the client whose goal `root` is (D-56), then the installation's;
    /// then the budgets of the open root `root` is filed under (D-80).
    fn day_refusal(&self, scope: &str, root: Option<GoalId>, action: bool) -> Option<String> {
        let day = crate::state::day_of(self.clock.now());
        let kernel = Scope::Kernel.as_str();
        let client = || {
            root.and_then(|r| self.client_day_budgets(r))
                .and_then(|(name, b)| {
                    policy::day_refused(
                        self.state.day_used(&client_scope(&name), day),
                        b,
                        action,
                        &format!("client `{name}`'s"),
                    )
                })
        };
        let pack = self.state.day_budgets(scope).and_then(|b| {
            policy::day_refused(
                self.state.day_used(scope, day),
                b,
                action,
                &format!("pack `{scope}`'s"),
            )
        });
        pack.or_else(client)
            .or_else(|| {
                self.state.day_budgets(kernel).and_then(|b| {
                    policy::day_refused(self.state.day_used(kernel, day), b, action, "the global")
                })
            })
            .or_else(|| self.open_root_refusal(root, action))
    }

    /// A role asks for a skill, or one file of it (D-41, FR-SKL-2). Only a
    /// skill its pack lets it load; the load is logged with the skill's
    /// version and the exact text, then the role is invoked again with it.
    fn load_skill(
        &mut self,
        invoked: &Event,
        role: &RoleConfig,
        attempt: u32,
        request: &str,
    ) -> Result<(), KernelError> {
        let name = request.split('/').next().unwrap_or_default();
        if !role.skills.iter().any(|s| s == name) {
            return self.reject(
                invoked,
                &role.name,
                attempt,
                vec![format!(
                    "skill `{name}` is not one role `{}` may load",
                    role.name
                )],
            );
        }
        let (version, file, text) = match self.skill_read(request) {
            Ok(read) => read,
            Err(e) => return self.reject(invoked, &role.name, attempt, vec![e]),
        };
        // An exact repeat is refused (D-88): the same role, on the same
        // thread, already loaded the same skill or file at this effective
        // version, so its text is in the role's input. Compared with the
        // latest such load, so a reload after a revert is not a repeat.
        let latest = invoked
            .goal
            .and_then(|g| {
                self.state
                    .skills_loaded
                    .get(&(g.thread(), role.name.clone()))
            })
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|id| self.log.get(*id).ok().flatten())
            .find(|e| e.payload["skill"] == name && e.payload["file"].as_str() == file.as_deref());
        if latest.is_some_and(|e| e.payload["version"] == version.as_str()) {
            return self.reject(
                invoked,
                &role.name,
                attempt,
                vec![format!(
                    "skill `{request}` is already loaded at this version: it is in your input"
                )],
            );
        }
        let content = self.log.put_json(&Value::String(text))?;
        let mut payload = json!({ "skill": name, "version": version, "content": content });
        if let Some(f) = file {
            payload["file"] = json!(f);
        }
        self.append(kernel_event(invoked, "skill.loaded", payload))?;
        Ok(())
    }

    /// Who a role's output comes from: its model (or handler) and version,
    /// and the version of each skill in its context.
    fn role_actor(
        &self,
        pack: &str,
        role: &RoleConfig,
        model_version: &str,
        goal: Option<crate::log::GoalContext>,
    ) -> Actor {
        let (model, model_version) = match self.handlers.get(&(pack.to_owned(), role.name.clone()))
        {
            Some((_, version)) => ("handler".to_owned(), version.clone()),
            None => (
                self.config.models[&role.model].settings["model"]
                    .as_str()
                    .unwrap_or(&role.model)
                    .to_owned(),
                if model_version.is_empty() {
                    "none".into()
                } else {
                    model_version.to_owned()
                },
            ),
        };
        let mut skills: Vec<crate::log::SkillVersion> = Vec::new();
        let loaded = goal
            .and_then(|g| {
                self.state
                    .skills_loaded
                    .get(&(g.thread(), role.name.clone()))
            })
            .cloned()
            .unwrap_or_default();
        for id in loaded {
            if let Ok(Some(e)) = self.log.get(id) {
                let name = e.payload["skill"].as_str().unwrap_or_default().to_owned();
                let version = e.payload["version"].as_str().unwrap_or_default().to_owned();
                skills.retain(|s| s.name != name);
                skills.push(crate::log::SkillVersion { name, version });
            }
        }
        Actor::Role {
            name: role.name.clone(),
            model,
            model_version,
            skills,
        }
    }

    /// The context for an invocation, from the log and projection alone
    /// (FR-ROLE-2). No identifiers or times, so equal histories give equal bytes.
    fn assemble_context(
        &self,
        invocation: EventId,
        role: &RoleConfig,
    ) -> Result<Context, KernelError> {
        if role.chats {
            return self.chat_context(invocation, role);
        }
        let inv = &self.state.invocations[&invocation];
        // The orchestrator invoked again on the human's answer (`retry`,
        // D-112; `continue`, D-116) routes the need it was routing: that
        // need is its trigger, not the answer.
        let trigger_id = if role.routes {
            self.state
                .need_of_trigger(inv.trigger)
                .unwrap_or(inv.trigger)
        } else {
            inv.trigger
        };
        let trigger = self.log.get(trigger_id)?;
        let goal = inv
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .map(|g| g.description.clone());
        let mut history = Vec::new();
        // The orchestrator routes on the request or the need, the
        // descriptors and its own steps, never on a pack's work (D-46).
        let own = |id: &EventId| {
            let s = &self.state;
            s.actions
                .get(id)
                .map(|a| &a.role)
                .or_else(|| s.questions.get(id).map(|q| &q.role))
                .is_some_and(|r| *r == role.name)
        };
        let steps: Vec<EventId> = inv
            .goal
            .and_then(|g| self.state.steps.get(&g.thread()))
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !role.routes || own(id))
            .collect();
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
                let answered_by_client = match &q.answered {
                    Some((answered, _)) => match self.log.get(*answered)?.map(|e| e.actor) {
                        Some(Actor::Client { name }) => Some(name),
                        _ => None,
                    },
                    None => None,
                };
                history.push(Step::Question {
                    text: q.text.clone(),
                    options: q.options.clone(),
                    answer: q.answered.as_ref().map(|(_, a)| a.clone()),
                    answered_by_client,
                    note: q.note.clone(),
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
            } else if let Some(step) = self.result_step(id)? {
                history.push(step);
            } else if let Some(n) = self.state.needs.get(&id) {
                let resumed = n.resumed.as_ref();
                history.push(Step::Need {
                    text: n.text.clone(),
                    met: resumed.map(|r| r.1),
                    outcomes: resumed
                        .and_then(|r| r.2["outcomes"].as_array().cloned())
                        .unwrap_or_default(),
                    reason: resumed.and_then(|r| r.2["reason"].as_str().map(str::to_owned)),
                    answer: resumed.and_then(|r| r.2["answer"].as_str().map(str::to_owned)),
                });
            }
        }
        // A checker is given the work to check: its thread's latest.
        let work = match role.checks {
            Some(_) => match inv
                .goal
                .and_then(|g| self.state.latest_work.get(&g.thread()))
                .and_then(|w| self.state.works.get(w))
            {
                Some((_, hash)) => self.log.get_json(hash)?,
                None => None,
            },
            None => None,
        };
        let (task, plan, inputs) = if role.routes {
            (None, None, vec![])
        } else {
            self.plan_context(inv.goal)?
        };
        let (goals_before, earlier_goals) = if role.routes {
            (vec![], vec![])
        } else {
            let hosted = self.hosted_role(role);
            (
                self.goals_before(inv.goal, hosted)?,
                self.earlier_goals_context(inv.goal, hosted)?,
            )
        };
        let mut skills = Vec::new();
        let loaded = inv
            .goal
            .and_then(|g| {
                self.state
                    .skills_loaded
                    .get(&(g.thread(), role.name.clone()))
            })
            .cloned()
            .unwrap_or_default();
        for id in loaded {
            let Some(e) = self.log.get(id)? else { continue };
            let content = match e.payload["content"].as_str() {
                Some(h) => self.log.get_json(h)?,
                None => None,
            };
            skills.push(LoadedSkill {
                skill: e.payload["skill"].as_str().unwrap_or_default().to_owned(),
                file: e.payload["file"].as_str().map(str::to_owned),
                content: content
                    .and_then(|c| c.as_str().map(str::to_owned))
                    .unwrap_or_default(),
            });
        }
        // B-80: the logged start of this invocation, for a role that asks.
        let started_at = if role.clock {
            self.log.get(invocation)?.map(|e| utc_text(e.time_ms))
        } else {
            None
        };
        Ok(Context {
            goal,
            started_at,
            trigger_type: trigger
                .as_ref()
                .map(|t| t.event_type.clone())
                .unwrap_or_default(),
            trigger_payload: trigger.map(|t| t.payload).unwrap_or(Value::Null),
            previous_rejections: self.state.previous_rejections(invocation),
            history,
            work,
            task,
            plan,
            inputs,
            goals_before,
            earlier_goals,
            skills,
            conversation: vec![],
            left_out: 0,
        })
    }

    /// For a goal the orchestrator routed after others (D-79): their
    /// results, in the routing's order, each with its `id` in the routing,
    /// its handle to ask for the whole result with (D-86), its pack, its
    /// description and its work. Names and handles only, no identifiers
    /// (FR-ROLE-2). To a hosted role, a sensitive pack's goal is given
    /// without its work, marked `withheld` (D-108).
    fn goals_before(
        &self,
        goal: Option<crate::log::GoalContext>,
        hosted: bool,
    ) -> Result<Vec<Value>, KernelError> {
        let mut out = Vec::new();
        for (handle, before, p) in self.predecessors(goal)? {
            let mut entry = json!({
                "id": p["id"],
                "handle": handle,
                "pack": p["pack"],
                "description": p["description"],
            });
            if hosted && self.sensitive_pack(p["pack"].as_str().unwrap_or_default()) {
                entry["withheld"] = json!("sensitive");
                out.push(entry);
                continue;
            }
            // A result that expired under retention (D-60) is reported as
            // expired, not as no work, as for an earlier goal (D-81). A
            // long one is cut, and the cut is marked (D-86).
            if self.goal_output_expired(before)? {
                entry["expired"] = json!(true);
            } else {
                let work = self
                    .goal_result(before)?
                    .and_then(|(_, o)| o)
                    .unwrap_or(Value::Null);
                let text = work.to_string();
                let chars = text.chars().count();
                if chars > MAX_RESULT_CHARS {
                    entry["work"] = json!(text.chars().take(MAX_RESULT_CHARS).collect::<String>());
                    entry["cut"] = json!({ "at": MAX_RESULT_CHARS, "of": chars });
                } else {
                    entry["work"] = work;
                }
            }
            out.push(entry);
        }
        Ok(out)
    }

    /// For an invocation in a planned goal: its task's item, the whole plan
    /// and the work of the items its task comes after. Item names only, no
    /// identifiers (FR-ROLE-2).
    #[allow(clippy::type_complexity)]
    fn plan_context(
        &self,
        goal: Option<crate::log::GoalContext>,
    ) -> Result<(Option<Value>, Option<Value>, Vec<Value>), KernelError> {
        let s = &self.state;
        let Some(g) = goal else {
            return Ok((None, None, vec![]));
        };
        let Some((_, order)) = s.plans.get(&g.goal_id) else {
            return Ok((None, None, vec![]));
        };
        let view = |t: &crate::state::TaskState| {
            let mut v = json!({ "id": t.item, "role": t.role, "brief": t.brief, "after": t.after });
            if let Some(fields) = t.fields.as_object() {
                for (k, x) in fields {
                    v[k] = x.clone();
                }
            }
            v
        };
        let tasks: Vec<&crate::state::TaskState> =
            order.iter().filter_map(|t| s.tasks.get(t)).collect();
        let plan = json!({ "items": tasks.iter().map(|t| view(t)).collect::<Vec<_>>() });
        let Some(mine) = g.task_id.and_then(|t| s.tasks.get(&t)) else {
            return Ok((None, Some(plan), vec![]));
        };
        let mut inputs = Vec::new();
        for t in &tasks {
            if !mine.after.contains(&t.item) {
                continue;
            }
            let Some(task_id) = t.goal.task_id else {
                continue;
            };
            let Some((author, hash)) = s.latest_work.get(&task_id.0).and_then(|w| s.works.get(w))
            else {
                continue;
            };
            inputs.push(json!({
                "item": t.item,
                "role": author,
                "work": self.log.get_json(hash)?,
            }));
        }
        Ok((Some(view(mine)), Some(plan), inputs))
    }

    /// Why a budget refuses the next model call of this invocation's goal.
    fn call_refusal(&self, invoked: &Event) -> Option<String> {
        if invoked.goal.is_none() && invoked.scope.as_str() == CHATBOT {
            return self.chat_budget_refusal();
        }
        let goal = invoked.goal?;
        policy::model_call_refused(
            self.state
                .budget_used(goal.root_goal_id, invoked.scope.as_str()),
            self.state.budgets(invoked.scope.as_str()),
        )
        .or_else(|| self.day_refusal(invoked.scope.as_str(), Some(goal.root_goal_id), false))
    }

    /// The agent asks for a model call (FR-MOD-3). If the log already holds
    /// call number `index` of this invocation with the same request, its
    /// response is given back and no model is called again. A budget may
    /// refuse the call (FR-MOD-5); then it is not made. Otherwise the call
    /// runs on its own thread and comes back as `Command::ModelDone`.
    fn model_request(&mut self, id: EventId, request: ModelRequest) -> Result<(), KernelError> {
        let (index, role, pack) = {
            let l = &self.live[&id];
            (l.calls, l.role.clone(), l.pack.clone())
        };
        if self
            .handlers
            .contains_key(&(pack.clone(), role.name.clone()))
        {
            return self.finish_invocation(id, Err(vec!["a handler makes no model calls".into()]));
        }
        if let Some(refused) = self
            .config
            .sensitive_refusal(&pack, &role.name, &role.model)
        {
            return self.finish_invocation(id, Err(vec![refused]));
        }
        if index >= self.config.max_model_calls_per_invocation as usize {
            let max = self.config.max_model_calls_per_invocation;
            return self.finish_invocation(
                id,
                Err(vec![format!(
                    "more than {max} model calls in one invocation"
                )]),
            );
        }
        let Some(invoked) = self.log.get(id)? else {
            return Ok(());
        };
        if self.goal_final(&invoked) {
            return self.finish_invocation(id, Err(vec!["the goal has ended".into()]));
        }
        let binding = self.config.models[&role.model].clone();
        let request_doc = json!({
            "adapter": binding.adapter,
            "settings": binding.settings,
            "request": request,
        });
        let request_hash = self.log.put_json(&request_doc)?;

        let recorded = self.state.invocations[&id].model_calls.get(index).cloned();
        if let Some(rec) = recorded
            && rec.request == request_hash
            && let Some(doc) = self.log.get_json(&rec.response)?
        {
            return self.answer_agent(id, reply_from_response_doc(&doc), rec.model_version);
        }
        if let Some(reason) = self.call_refusal(&invoked) {
            if let Some(l) = self.live.get_mut(&id) {
                l.refused = Some((reason, false));
            }
            return self.finish_invocation(id, Err(vec!["a budget refused the model call".into()]));
        }

        let adapter = &self.config.adapters[&binding.adapter];
        let command = resolve(&self.options.adapter_dir, &adapter.command);
        self.metrics.model_calls.fetch_add(1, Ordering::SeqCst);
        let call = AdapterCall {
            protocol: PROTOCOL_VERSION,
            settings: binding.settings.clone(),
            request,
        };
        if let Some(l) = self.live.get_mut(&id) {
            l.pending_call = true;
        }
        let tx = self.commands_tx.clone();
        let supervisor = self.supervisor.clone();
        std::thread::spawn(move || {
            let reply = gateway::call(&command, &call, &supervisor, id);
            let _ = tx.send(Command::ModelDone {
                invocation: id,
                request_hash,
                reply,
            });
        });
        Ok(())
    }

    /// A model call has come back: log it in full, then give the agent the
    /// response if it is still waiting for it.
    fn model_done(
        &mut self,
        id: EventId,
        request_hash: String,
        reply: AdapterReply,
    ) -> Result<(), KernelError> {
        let Some(invoked) = self.log.get(id)? else {
            return Ok(());
        };
        let Some(role) = self
            .state
            .invocations
            .get(&id)
            .and_then(|i| self.role_of(&invoked, &i.role))
            .cloned()
        else {
            return Ok(());
        };
        let binding = self.config.models[&role.model].clone();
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
                        "cost_micros": binding.price.cost_micros(r),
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
        // How many model requests the call made, where the adapter can tell
        // (D-87): version 2. Otherwise version 1, as before.
        let requests = match &reply {
            AdapterReply::Ok { exchange } => exchange.response.model_requests,
            AdapterReply::Error { .. } => None,
        };
        let mut called = kernel_event(&invoked, "model.called", payload);
        if let Some(n) = requests {
            called.payload["requests"] = json!(n);
            called = called.schema_version(2);
        }
        self.append(called)?;
        let Some(live) = self.live.get_mut(&id) else {
            return Ok(());
        };
        live.pending_call = false;
        // A provider's usage limit stops the goal as a budget does (B-75):
        // retrying would only meet the same limit until it resets.
        if let AdapterReply::Error { error } = &reply
            && error.kind == "usage_limit"
        {
            live.refused = Some((
                format!("the model's usage limit was reached: {}", error.message),
                true,
            ));
        }
        match live.ended.take() {
            Some(outcome) => self.finish_invocation(id, outcome),
            None => self.answer_agent(id, reply_from_response_doc(&response_doc), version),
        }
    }

    /// Give a running agent the response to its model call.
    fn answer_agent(
        &mut self,
        id: EventId,
        reply: KernelToAgent,
        version: String,
    ) -> Result<(), KernelError> {
        let Some(live) = self.live.get_mut(&id) else {
            return Ok(());
        };
        live.calls += 1;
        if !version.is_empty() {
            live.model_version = version;
        }
        if live.writer.send(&reply).is_err() {
            return self.finish_invocation(
                id,
                Err(vec!["the agent process stopped during a model call".into()]),
            );
        }
        Ok(())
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
        let work = self.state.latest_work.get(&goal.thread()).copied();
        let author = work
            .and_then(|w| self.state.works.get(&w))
            .map(|w| w.0.clone())
            .unwrap_or_default();
        if check.event_type == "check.passed" {
            // Criteria run in order, cheapest first; then the checker role.
            let criterion = check.payload["criterion"].as_str().unwrap_or_default();
            let list = self
                .pack_of(check)
                .and_then(|p| p.criteria.get(&author))
                .cloned()
                .unwrap_or_default();
            if let Some(i) = list.iter().position(|c| c.name == criterion) {
                if i + 1 < list.len() {
                    return self.run_criterion(check, i + 1);
                }
                let checker = self
                    .pack_of(check)
                    .and_then(|p| p.checkers_of(&author).next())
                    .map(|r| r.name.clone());
                if let Some(checker) = checker {
                    return self.start_role(&checker, check);
                }
            }
            let summary = work
                .and_then(|w| self.log.get(w).ok().flatten())
                .and_then(|w| w.payload["summary"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("work by `{author}` passed its checks"));
            return self.complete(check, Some(summary));
        }
        let failed = self
            .state
            .failed_checks
            .get(&goal.thread())
            .copied()
            .unwrap_or(0);
        let max_failed = self
            .pack_of(check)
            .map_or(self.config.max_failed_checks, |p| p.max_failed_checks);
        if failed < max_failed {
            if let Some(item) = self.route(check, &author) {
                let reasons = self
                    .state
                    .checks
                    .get(&check.id)
                    .map(|c| c.reasons.clone())
                    .unwrap_or_default();
                let from = goal
                    .task_id
                    .and_then(|t| self.state.tasks.get(&t))
                    .map(|t| t.item.clone())
                    .unwrap_or_default();
                return self.reopen(check, &item, &from, reasons, "pack");
            }
            return self.invoke_again(check, &author, goal);
        }
        // The checker's reasons are its own words: quoted apart from the
        // kernel's question (D-96).
        let question = format!(
            "The work by `{author}` failed its check {failed} times, for the reasons quoted. \
             Approve it as it is, or reject it?"
        );
        let reasons = check.payload["reason"].as_str().unwrap_or("none given");
        let mut new = NewEvent::new(
            "escalation.raised",
            check.scope.clone(),
            Actor::Kernel,
            json!({ "question": question, "options": ["approve", "reject"], "quoted": [reasons] }),
        )
        .schema_version(4)
        .caused_by(check.id);
        new.goal = check.goal;
        self.append(new)?;
        Ok(())
    }

    /// Accepted work: its task is completed, or, outside a plan, the goal.
    /// `summary`: what to say; by default the work's own summary. A task's
    /// work that someone checks is completed by its verdict, not here.
    fn complete(&mut self, cause: &Event, summary: Option<String>) -> Result<(), KernelError> {
        let Some(goal) = cause.goal else {
            return Ok(());
        };
        if self.goal_final(cause) {
            return Ok(());
        }
        let summary = summary.or_else(|| cause.payload["summary"].as_str().map(str::to_owned));
        if goal.task_id.is_some() {
            if cause.event_type == "work.produced" {
                let author = self.state.works.get(&cause.id).map(|w| w.0.as_str());
                if author.is_none_or(|a| self.checked(cause.scope.as_str(), a)) {
                    return Ok(());
                }
            }
            let payload = match summary {
                Some(s) if !s.is_empty() => json!({ "summary": s }),
                _ => json!({}),
            };
            self.append(kernel_event(cause, "task.completed", payload))?;
            return Ok(());
        }
        if cause.event_type == "work.produced" {
            // Outside a plan, unchecked work ends the goal as produced (B-39).
            return Ok(());
        }
        self.finish_goal(cause, summary.unwrap_or_else(|| "the work is done".into()))
    }

    /// Every part of the goal is done: complete it, or first pass it to the
    /// human for a final review if the pack asks for one.
    fn finish_goal(&mut self, cause: &Event, summary: String) -> Result<(), KernelError> {
        let Some(mut goal) = cause.goal else {
            return Ok(());
        };
        goal.task_id = None;
        let final_review = self.pack_of(cause).is_some_and(|p| p.final_review);
        let (event_type, payload, actor) = if final_review {
            (
                "escalation.raised",
                json!({
                    "question": format!(
                        "The goal is done ({summary}). Approve the result, or reject it?"
                    ),
                    "options": ["approve", "reject"],
                }),
                Actor::Kernel,
            )
        } else {
            (
                "goal.completed",
                json!({ "summary": summary }),
                Actor::Kernel,
            )
        };
        let mut new =
            NewEvent::new(event_type, cause.scope.clone(), actor, payload).caused_by(cause.id);
        new.goal = Some(goal);
        self.append(new)?;
        Ok(())
    }

    /// Assign every task that can start now; when all are completed, finish
    /// the goal (D-43).
    fn assign_ready(&mut self, cause: &Event) -> Result<(), KernelError> {
        if self.goal_final(cause) {
            return Ok(());
        }
        let (ready, all_done) = self.ready_tasks(cause);
        if all_done && cause.event_type == "task.completed" {
            if self.goal_review_raised(cause) {
                return Ok(());
            }
            let n = cause
                .goal
                .and_then(|g| self.state.plans.get(&g.goal_id))
                .map_or(0, |p| p.1.len());
            return self.finish_goal(cause, format!("all {n} tasks of the plan are completed"));
        }
        for task in ready {
            let t = self.state.tasks[&task].clone();
            let mut new = NewEvent::new(
                "task.assigned",
                cause.scope.clone(),
                Actor::Kernel,
                json!({ "role": t.role, "description": t.brief, "item": t.item }),
            )
            .caused_by(cause.id);
            new.goal = Some(t.goal);
            self.append(new)?;
        }
        Ok(())
    }

    /// What the schema cannot say about a plan: unique item names, `after`
    /// naming other items with no cycle, and each item for a role that does
    /// work (not a planner, not a checker).
    fn plan_errors(&self, invoked: &Event, plan: &Value) -> Vec<String> {
        let items = plan["items"].as_array().cloned().unwrap_or_default();
        let mut errors = Vec::new();
        let mut names = HashSet::new();
        for i in &items {
            let id = i["id"].as_str().unwrap_or_default();
            if !names.insert(id) {
                errors.push(format!("item `{id}` appears twice"));
            }
            let role = i["role"].as_str().unwrap_or_default();
            match self.role_of(invoked, role) {
                None => errors.push(format!("item `{id}`: there is no role `{role}`")),
                Some(r) if r.plans || r.checks.is_some() => errors.push(format!(
                    "item `{id}`: role `{role}` plans or checks; give the item to a role that \
                     does work"
                )),
                Some(_) => {}
            }
        }
        errors.extend(order_errors(&items, "item"));
        errors
    }

    /// A planner's accepted plan, each item given the identifier of the task
    /// it becomes. What an item adds beyond the kernel's fields goes in its
    /// `fields`.
    fn record_plan(
        &mut self,
        invoked: &Event,
        actor: Actor,
        plan: &Value,
    ) -> Result<(), KernelError> {
        let items: Vec<Value> = plan["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let mut fields = i.as_object().cloned().unwrap_or_default();
                for k in ["id", "role", "brief", "after"] {
                    fields.remove(k);
                }
                json!({
                    "task_id": crate::log::TaskId::new().0.to_string(),
                    "id": i["id"],
                    "role": i["role"],
                    "brief": i["brief"],
                    "after": i.get("after").cloned().unwrap_or_else(|| json!([])),
                    "fields": fields,
                })
            })
            .collect();
        self.append(role_event(
            invoked,
            actor,
            "plan.created",
            json!({ "items": items }),
        ))?;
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
        // P-26: a tool that classifies its own calls in the tool sandbox is
        // classified only on a proven sandbox. Otherwise the action is held
        // before classification, and classified once a retry proves it.
        let mut ready = None;
        let self_classifying = self.registry.get(&a.tool).is_some_and(|t| {
            t.class.is_some()
                && t.class_from_arguments
                && argument_errors(&t.input_schema, &a.arguments).is_empty()
                && self.registry.adapters[&t.adapter].sandbox
        });
        if self_classifying {
            let cause = self.sandbox_cause(proposed.id, proposed)?;
            let adapter = self.registry.get(&a.tool).map(|t| t.adapter.clone());
            let project = self.project_of(proposed);
            match self.sandbox_gate(
                &cause,
                adapter.as_deref().unwrap_or_default(),
                project.as_deref(),
            )? {
                tool_box::Gate::Run(sb) => ready = Some(sb),
                tool_box::Gate::Unavailable(reason) => {
                    return self.sandbox_hold(&cause, proposed.id, &a.tool, reason, false);
                }
                gate @ tool_box::Gate::Unsafe(_) => {
                    self.append(kernel_event(
                        &cause,
                        "action.rejected",
                        json!({ "by": "policy", "reason": gate.refusal().unwrap_or_default() }),
                    ))?;
                    return Ok(());
                }
            }
        }
        let project = self.project_of(proposed);
        let mut amount = 1;
        let mut syncs = Vec::new();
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
                        let t = t.clone();
                        let adapter = self.registry.adapters[&t.adapter].clone();
                        let (reply, record) = gateway::call_tool(
                            &adapter,
                            &ToolCall {
                                protocol: PROTOCOL_VERSION,
                                op: "classify".into(),
                                tool: t.name.clone(),
                                arguments: a.arguments.clone(),
                                settings: self.tool_settings(&adapter.name),
                                approved_class: None,
                                action: None,
                                project_dir: self.project_dir(project.as_ref()),
                                supply_dir: self.supply_dir(&adapter, project.as_ref()),
                                project,
                                result: None,
                            },
                            &self.supervisor,
                            proposed.id,
                            ready.as_deref(),
                            &self.host_versioning(),
                        );
                        if adapter.sandbox && matches!(reply, ToolReply::Error { .. }) {
                            self.after_sandboxed_error(proposed)?;
                        }
                        syncs = record.syncs;
                        match reply {
                            ToolReply::Classified {
                                class,
                                basis,
                                amount: measured,
                            } if class <= 3 => {
                                amount = measured.unwrap_or(1);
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
        // FR-POL-6: the action's pack may hold the tool to a higher class.
        let raised = self
            .pack_of(proposed)
            .and_then(|p| p.tool_classes.get(&a.tool).map(|c| (p.name.clone(), *c)));
        let (class, basis) = match raised {
            Some((pack, own)) if own > class => (
                own,
                format!("{basis}; raised to class {own} by pack `{pack}` (FR-POL-6)"),
            ),
            _ => (class, basis),
        };
        self.log_syncs(proposed, proposed.id, syncs)?;
        self.append(
            kernel_event(
                proposed,
                "action.classified",
                json!({ "class": class, "basis": basis, "amount": amount }),
            )
            .schema_version(2),
        )?;
        Ok(())
    }

    /// The project of the event's goal (D-40), passed to every tool call.
    fn project_of(&self, event: &Event) -> Option<String> {
        event
            .goal
            .and_then(|g| self.state.goals.get(&g.goal_id))
            .and_then(|g| g.project.clone())
    }

    /// The folder of a project: the one the configuration names for it
    /// (D-82), else `<projects>/<project>` when the installation names a
    /// projects folder (D-44). A name that is not one plain folder name,
    /// from a log written before names were checked, gets none.
    fn project_dir(&self, project: Option<&String>) -> Option<String> {
        let project = project.filter(|p| valid_project_name(p))?;
        self.config
            .project_folders()
            .dir(project)
            .map(|d| d.display().to_string())
    }

    /// The project's supply folder (D-83), for an adapter that declares it:
    /// `<supplies>/<project>`, made if it is not there yet. The kernel never
    /// reads what it holds (invariant 12). `None` for an adapter that does
    /// not declare it, or a call that names no project.
    fn supply_dir(
        &self,
        adapter: &crate::tools::AdapterDecl,
        project: Option<&String>,
    ) -> Option<String> {
        if !adapter.supply {
            return None;
        }
        let project = project.filter(|p| valid_project_name(p))?;
        let dir = self.config.supplies.as_ref()?.join(project);
        // A failure shows as the tool's own: its folder is missing.
        let _ = std::fs::create_dir_all(&dir);
        Some(dir.display().to_string())
    }

    /// Ask the policy engine (FR-ACT-6).
    fn decide(&mut self, classified: &Event) -> Result<(), KernelError> {
        let id = self.state.action_of[&classified.id];
        let a = self.state.actions[&id].clone();
        let tool = self.registry.get(&a.tool);
        let scope = classified.scope.as_str();
        let pack = self.pack_of(classified);
        // A check criterion is granted by the pack that declares it: only
        // the action's own pack grants anything to it (FR-PACK-3).
        let criterion_declared = a.criterion.as_ref().is_some_and(|c| {
            pack.is_some_and(|p| {
                p.criteria
                    .values()
                    .flatten()
                    .any(|x| &x.name == c && x.tool == a.tool)
            })
        });
        let limit = |prefix: &str| {
            self.state
                .policy_value(scope, &format!("{prefix}{}", a.tool))
                .and_then(|v| v.as_u64())
        };
        let key = a.goal.map(|g| (g.root_goal_id, a.tool.clone()));
        let cumulative = limit(policy::CUMULATIVE).map(|l| {
            let so_far = key
                .as_ref()
                .and_then(|k| self.state.amounts.get(k))
                .copied()
                .unwrap_or(0);
            (so_far.saturating_add(a.amount), l)
        });
        let rate = limit(policy::RATE).map(|l| {
            let since = classified.time_ms - 60_000;
            let recent = key
                .as_ref()
                .and_then(|k| self.state.approvals.get(k))
                .map_or(0, |t| t.iter().filter(|&&t| t > since).count() as u64);
            (recent + 1, l)
        });
        // B-80: a grant may hold only for some arguments. Not for a check
        // criterion, which the kernel proposes itself.
        let grant_errors = match pack
            .and_then(|p| p.role(&a.role))
            .and_then(|r| r.tool_arguments.get(&a.tool))
        {
            Some(schema) if !criterion_declared => argument_errors(schema, &a.arguments),
            _ => Vec::new(),
        };
        let facts = ActionFacts {
            tool: &a.tool,
            role: &a.role,
            grant_errors,
            tool_known: tool.is_some(),
            granted: criterion_declared
                || pack
                    .and_then(|p| p.role(&a.role))
                    .is_some_and(|r| r.tools.contains(&a.tool)),
            no_simulator: self.simulated(classified) && tool.is_some_and(|t| !t.simulator),
            argument_errors: tool
                .map(|t| argument_errors(&t.input_schema, &a.arguments))
                .unwrap_or_default(),
            class: a.classified.as_ref().map_or(3, |c| c.1),
            over_budget: a
                .goal
                .and_then(|g| {
                    policy::action_refused(
                        self.state.budget_used(g.root_goal_id, scope),
                        self.state.budgets(scope),
                    )
                })
                .or_else(|| self.day_refusal(scope, a.goal.map(|g| g.root_goal_id), true)),
            cumulative,
            rate,
            signed_approvals: self.state.signing(),
        };
        let (event_type, payload) = match policy::decide(&facts, self.state.threshold(scope)) {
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

    /// Run an approved action through its tool adapter, on its own thread;
    /// the reply comes back as `Command::ToolDone`. Waits while the kill
    /// switch is engaged.
    fn execute(&mut self, approved: &Event) -> Result<(), KernelError> {
        let id = self.state.action_of[&approved.id];
        let a = self.state.actions[&id].clone();
        // D-68: a class 3 approval waits out its delay; its timer queues it
        // again.
        let delay = approved.payload["delay_seconds"].as_u64().unwrap_or(0);
        if delay > 0 {
            match self.state.timer_for(approved.id, CLASS3_DELAY) {
                Some((_, t)) if t.fired.is_some() => {}
                Some(_) => return Ok(()),
                None => return self.set_timer(approved, CLASS3_DELAY, delay),
            }
        }
        let Some(adapter) = self.registry.adapter_of(&a.tool).cloned() else {
            self.append(kernel_event(
                approved,
                "action.failed",
                json!({ "error": format!("tool `{}` is no longer registered", a.tool) }),
            ))?;
            return Ok(());
        };
        // P-26: a sandboxed action runs only on a proven sandbox. What asks
        // for it is the human's last `retry`, if it was held, or its approval.
        let mut sandboxed = None;
        if adapter.sandbox {
            let cause = self.sandbox_cause(id, approved)?;
            let project = self.project_of(approved);
            match self.sandbox_gate(&cause, &adapter.name, project.as_deref())? {
                tool_box::Gate::Run(sb) => sandboxed = Some(sb),
                tool_box::Gate::Unavailable(reason) => {
                    return self.sandbox_hold(&cause, id, &a.tool, reason, true);
                }
                gate @ tool_box::Gate::Unsafe(_) => {
                    self.append(kernel_event(
                        &cause,
                        "action.rejected",
                        json!({ "by": "policy", "reason": gate.refusal().unwrap_or_default() }),
                    ))?;
                    return Ok(());
                }
            }
        }
        let deadline = self
            .pack_of(approved)
            .map_or(self.config.deadlines.action_s, |p| p.deadlines.action_s);
        self.set_timer(approved, ACTION_TIMEOUT, deadline)?;
        // FR-ACT-9: in simulator mode the tool acts on its simulator.
        let op = if self.simulated(approved) {
            "simulate"
        } else {
            "execute"
        };
        let call = ToolCall {
            protocol: PROTOCOL_VERSION,
            op: op.into(),
            tool: a.tool.clone(),
            arguments: a.arguments.clone(),
            settings: self.tool_settings(&adapter.name),
            approved_class: a.classified.as_ref().map(|c| c.1),
            action: Some(id.to_string()),
            project_dir: self.project_dir(self.project_of(approved).as_ref()),
            supply_dir: self.supply_dir(&adapter, self.project_of(approved).as_ref()),
            project: self.project_of(approved),
            result: None,
        };
        self.running_tools.insert(approved.id);
        let tx = self.commands_tx.clone();
        let supervisor = self.supervisor.clone();
        let versioning = self.host_versioning();
        let tag = approved.id;
        std::thread::spawn(move || {
            let started = Instant::now();
            let (reply, record) = gateway::call_tool(
                &adapter,
                &call,
                &supervisor,
                tag,
                sandboxed.as_deref(),
                &versioning,
            );
            let _ = tx.send(Command::ToolDone {
                approved: tag,
                reply,
                record,
                duration_ms: started.elapsed().as_millis() as u64,
            });
        });
        Ok(())
    }

    /// A tool run has come back: log what happened.
    fn tool_done(
        &mut self,
        approved_id: EventId,
        reply: ToolReply,
        record: crate::container::CallRecord,
        duration_ms: u64,
    ) -> Result<(), KernelError> {
        self.running_tools.remove(&approved_id);
        let Some(approved) = self.log.get(approved_id)? else {
            return Ok(());
        };
        let approved = &approved;
        let action = self.state.action_of[&approved.id];
        self.log_syncs(approved, action, record.syncs)?;
        let image = record.image;
        match reply {
            ToolReply::Executed { result } => {
                let output = self.log.put_json(&result)?;
                self.append(with_image(
                    kernel_event(
                        approved,
                        "action.executed",
                        json!({ "duration_ms": duration_ms, "output": output }),
                    ),
                    image.as_deref(),
                    2,
                ))?;
            }
            ToolReply::Error { message } => {
                let stopped = if self.supervisor.timed_out(approved.id) {
                    self.log_timeout(approved.id, ACTION_TIMEOUT)?;
                    true
                } else if self.supervisor.is_engaged() {
                    self.log_kill_switch()?;
                    true
                } else {
                    false
                };
                let failed = self.append(with_image(
                    kernel_event(approved, "action.failed", json!({ "error": message })),
                    image.as_deref(),
                    2,
                ))?;
                // P-26: an engine that stopped answering during the action
                // makes the sandbox unavailable.
                let tool = &self.state.actions[&action].tool;
                if !stopped && self.registry.adapter_of(tool).is_some_and(|a| a.sandbox) {
                    self.after_sandboxed_error(&failed)?;
                }
            }
            ToolReply::Classified { .. } => {
                self.append(with_image(
                    kernel_event(
                        approved,
                        "action.failed",
                        json!({ "error": "the adapter answered an execute request with a class" }),
                    ),
                    image.as_deref(),
                    2,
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
        let need = answered
            .caused_by
            .and_then(|c| self.state.reviews.get(&c))
            .and_then(|r| r.need);
        if let Some(need) = need {
            return self.answer_need(answered, need);
        }
        let sandbox = answered
            .caused_by
            .and_then(|c| self.state.reviews.get(&c))
            .and_then(|r| r.sandbox);
        if let Some(action) = sandbox {
            return self.answer_sandbox_hold(answered, action);
        }
        let hold = answered
            .caused_by
            .and_then(|c| self.state.reviews.get(&c))
            .and_then(|r| r.hold.clone());
        if let Some((role, _)) = hold {
            let Some(goal) = answered.goal else {
                return Ok(());
            };
            if answered.payload["answer"] == "continue" {
                return self.invoke_again(answered, &role, goal);
            }
            // Stop the goal the work was toward, under its own pack.
            let mut cause = answered.clone();
            if let Some(g) = self.state.goals.get(&goal.goal_id) {
                cause.scope = Scope::pack(&g.pack)?;
            }
            let repeat = answered
                .caused_by
                .and_then(|c| self.state.reviews.get(&c))
                .is_some_and(|r| r.repeat);
            let why = answered.payload["note"].as_str().unwrap_or(if repeat {
                "the human stopped it when its role kept repeating the same step"
            } else {
                "the human stopped it when a budget ran out"
            });
            return self.stop_goal(&cause, why);
        }
        let review = answered
            .caused_by
            .is_some_and(|c| self.state.reviews.contains_key(&c));
        let failed_task = answered
            .caused_by
            .and_then(|c| self.state.reviews.get(&c))
            .and_then(|r| r.failed_task);
        if let Some(task) = failed_task {
            let note = answered.payload["note"].as_str();
            return match answered.payload["answer"].as_str() {
                Some(a) if a.starts_with(REWORK) => {
                    let item = &a[REWORK.len()..];
                    let t = self.state.tasks[&task].clone();
                    if let Some(open) = self.rework_blocked(answered.goal, item, &t.item) {
                        // A task after it opened since the answer was taken:
                        // ask again rather than let it finish on old work.
                        let options = answered
                            .caused_by
                            .and_then(|c| self.state.reviews.get(&c))
                            .map(|r| r.options.clone())
                            .unwrap_or_default();
                        let question = format!(
                            "`{item}` was not sent back: `{open}`, which comes after it, \
                             started meanwhile. Task `{}` is still failed. Answer again once \
                             `{open}` is done, or choose another answer.",
                            t.item
                        );
                        self.append(kernel_event(
                            answered,
                            "escalation.raised",
                            json!({ "question": question, "options": options }),
                        ))?;
                        return Ok(());
                    }
                    let mut reasons = self.failure_reasons(&t)?;
                    if let Some(n) = note {
                        reasons.push(format!("The human's note: {n}"));
                    }
                    self.reopen(answered, item, &t.item, reasons, "human")
                }
                Some("retry") => {
                    let role = self.state.tasks[&task].role.clone();
                    self.append(kernel_event(
                        answered,
                        "role.invoked",
                        json!({ "role": role, "attempt": 1 }),
                    ))?;
                    Ok(())
                }
                Some("skip") => {
                    let summary = format!(
                        "skipped by the human{}",
                        note.map(|n| format!(": {n}")).unwrap_or_default()
                    );
                    self.append(kernel_event(
                        answered,
                        "task.completed",
                        json!({ "summary": summary, "skipped": true }),
                    ))?;
                    Ok(())
                }
                _ => self.stop_goal(answered, note.unwrap_or("the human stopped it")),
            };
        }
        if review {
            let note = answered.payload["note"].as_str();
            let in_task = answered.goal.is_some_and(|g| g.task_id.is_some());
            let (event_type, payload) = match answered.payload["answer"].as_str() {
                Some("approve") if in_task => (
                    "task.completed",
                    json!({ "summary": note.unwrap_or("approved by the human after failed checks") }),
                ),
                Some("approve") => (
                    "goal.completed",
                    json!({ "summary": note.unwrap_or("approved by the human after review") }),
                ),
                _ => {
                    let reason = note.unwrap_or("rejected by the human after failed checks");
                    return self.fail(answered, reason.to_owned());
                }
            };
            self.append(kernel_event(answered, event_type, payload))?;
            return Ok(());
        }
        let (event_type, payload) = match answered.payload["answer"].as_str() {
            Some("approve") => {
                // A signed approval of a class 3 action waits its pack's
                // delay (D-68).
                let class3 = answered.payload.get("signed").is_some()
                    && answered
                        .caused_by
                        .and_then(|c| self.state.actions.values().find(|a| a.escalated == Some(c)))
                        .and_then(|a| a.classified.as_ref())
                        .is_some_and(|c| c.1 >= policy::IRREVERSIBLE);
                let delay = self.state.class3_delay(answered.scope.as_str());
                if class3 {
                    let event = kernel_event(
                        answered,
                        "action.approved",
                        json!({ "by": "human", "delay_seconds": delay }),
                    )
                    .schema_version(2);
                    self.append(event)?;
                    return Ok(());
                }
                ("action.approved", json!({ "by": "human" }))
            }
            Some("stop") => {
                // #59: rejected, and the goal stopped with it, so the role is
                // not invoked again to ask once more (B-27 is `reject`'s).
                let why = answered.payload["note"]
                    .as_str()
                    .unwrap_or("the human rejected an action and stopped the goal");
                self.append(kernel_event(
                    answered,
                    "action.rejected",
                    json!({ "by": "human", "reason": why }),
                ))?;
                return self.stop_goal(answered, why);
            }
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

    /// Log every project sync a sandboxed tool call made (D-44), before
    /// what the call led to.
    fn log_syncs(
        &mut self,
        cause: &Event,
        action: EventId,
        syncs: Vec<crate::container::Sync>,
    ) -> Result<(), KernelError> {
        for s in syncs {
            let mut payload = json!({
                "action_event_id": action.to_string(),
                "project": s.project,
                "direction": s.direction,
                "from": s.from,
                "to": s.to,
            });
            if let Some(e) = s.error {
                payload["error"] = json!(e);
            }
            self.append(kernel_event(cause, "project.synced", payload))?;
        }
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

    /// One human request, from a caller that is not elevated. Every human
    /// event is appended here, by the kernel.
    pub fn handle_human(&mut self, request: HumanRequest) -> HumanResponse {
        self.handle_human_from(human::Elevation::No, request)
    }

    /// One request from a model client on the client channel (D-56). It
    /// may submit, read, answer a role's question, engage the kill switch
    /// and cancel a goal it submitted; every other request is refused, and
    /// the refusal logged (D-57). Its events have it as actor, never the
    /// human (FR-AUTH-10).
    pub fn handle_client(&mut self, client: &str, request: HumanRequest) -> HumanResponse {
        match self.client_op(client, request) {
            Ok(result) => HumanResponse::Ok { result },
            Err(message) => HumanResponse::Error { message },
        }
    }

    fn client_op(&mut self, client: &str, request: HumanRequest) -> Result<Value, String> {
        let err = |e: KernelError| e.to_string();
        let actor = Actor::Client {
            name: client.to_owned(),
        };
        let operation = operation_name(&request);
        match request {
            HumanRequest::GoalEvents { goal }
                if self.hosted_caller(client)
                    && goal.parse::<GoalId>().is_ok_and(|g| self.sensitive_goal(g)) =>
            {
                self.refuse(
                    client,
                    operation,
                    sensitive::SENSITIVE_GOAL.into(),
                    Some(goal),
                )
            }
            HumanRequest::Status
            | HumanRequest::Escalations
            | HumanRequest::GoalResult { .. }
            | HumanRequest::GoalEvents { .. } => {
                let answer = self.human_op(request.clone())?;
                Ok(if self.hosted_caller(client) {
                    self.withheld_from_hosted(&request, answer)
                } else {
                    answer
                })
            }
            HumanRequest::Packs => self.human_op(request),
            HumanRequest::SubmitGoal {
                description,
                project,
                simulate,
                pack,
            } => {
                if description.trim().is_empty() {
                    return Err("a goal needs a description".into());
                }
                if project.as_ref().is_some_and(|p| p.trim().is_empty()) {
                    return Err("a project needs a name".into());
                }
                if let Some(why) = self.client_limit(client) {
                    return self.refuse(client, operation, why, None);
                }
                let goal = self
                    .submit_as(
                        actor,
                        pack.as_deref(),
                        &description,
                        project.as_deref(),
                        simulate,
                    )
                    .map_err(err)?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::OpenRoot {
                description,
                budgets,
            } => {
                if budgets.as_ref().is_some_and(open_roots::any_budget) {
                    return self.refuse(
                        client,
                        operation,
                        "a model client opens a root with the default budgets; setting others \
                         is the human's (D-80)"
                            .into(),
                        None,
                    );
                }
                if let Some(why) = self.client_limit(client) {
                    return self.refuse(client, operation, why, None);
                }
                let goal = self.open_root(actor, &description, None)?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::FileGoal {
                under,
                description,
                project,
                simulate,
                pack,
            } => {
                if !self.client_opened(client, &under) {
                    return self.refuse(
                        client,
                        operation,
                        "a model client files a goal only under a root it opened (D-80)".into(),
                        Some(under),
                    );
                }
                if project.as_ref().is_some_and(|p| p.trim().is_empty()) {
                    return Err("a project needs a name".into());
                }
                if let Some(why) = self.client_limit(client) {
                    return self.refuse(client, operation, why, None);
                }
                let goal = self.file_goal(
                    actor,
                    &under,
                    pack.as_deref(),
                    &description,
                    project.as_deref(),
                    simulate,
                )?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::CloseRoot { goal, reason } => {
                if !self.client_opened(client, &goal) {
                    return self.refuse(
                        client,
                        operation,
                        "a model client closes only a root it opened (D-80)".into(),
                        Some(goal),
                    );
                }
                self.close_root(actor, &goal, reason.as_deref())
            }
            HumanRequest::Answer {
                escalation,
                answer,
                note,
            } => {
                // Only a role's question: an answer to one is data for the
                // role, and authorises nothing (FR-MCP-8). Every other kind
                // decides something, and is the human's.
                let question = escalation
                    .parse::<EventId>()
                    .ok()
                    .filter(|id| self.state.questions.contains_key(id));
                if question.is_none() {
                    let kind = escalation
                        .parse::<EventId>()
                        .ok()
                        .and_then(|id| self.escalation_view(id).ok())
                        .map(|v| v.kind);
                    let why = match kind {
                        Some(kind) => format!(
                            "a model client may answer only a role's question (D-57); this \
                             escalation is of kind `{kind}`, which only the human answers"
                        ),
                        None => "no question with that id is waiting".to_owned(),
                    };
                    return self.refuse(client, operation, why, Some(escalation));
                }
                self.answer_as(actor, &escalation, &answer, note)
                    .map_err(err)
            }
            HumanRequest::EngageKillSwitch { reason } => {
                if reason.trim().is_empty() {
                    return Err("give a reason".into());
                }
                self.supervisor.engage_by(&reason, Some(client));
                self.log_kill_switch().map_err(err)?;
                Ok(json!({ "engaged": true }))
            }
            HumanRequest::CancelGoal { goal, reason } => {
                let own = goal
                    .parse::<GoalId>()
                    .ok()
                    .and_then(|g| self.state.goals.get(&g))
                    .is_some_and(|g| g.client.as_deref() == Some(client));
                if !own {
                    return self.refuse(
                        client,
                        operation,
                        "a model client may cancel only a goal it submitted (FR-MCP-9)".into(),
                        Some(goal),
                    );
                }
                self.cancel_goal(actor, &goal, &reason).map_err(err)
            }
            _ => self.refuse(
                client,
                operation,
                format!(
                    "`{operation}` is not open to a model client: it is for the human, on the \
                     authority channel (D-57)"
                ),
                None,
            ),
        }
    }

    /// Log a refused client request (`client.refused`) and answer it.
    fn refuse(
        &mut self,
        client: &str,
        operation: &str,
        reason: String,
        subject: Option<String>,
    ) -> Result<Value, String> {
        let mut payload = json!({ "operation": operation, "reason": reason });
        if let Some(s) = subject.filter(|s| !s.is_empty()) {
            payload["subject"] = json!(s);
        }
        self.append(NewEvent::new(
            "client.refused",
            Scope::Kernel,
            Actor::Client {
                name: client.to_owned(),
            },
            payload,
        ))
        .map_err(|e| e.to_string())?;
        Err(reason)
    }

    /// A model client's limits (D-56), or the chatbot's, which acts as one
    /// (D-90).
    fn client_limits(&self, client: &str) -> Option<crate::config::ClientConfig> {
        if client == CHATBOT {
            return self
                .config
                .chatbot
                .as_ref()
                .map(|c| crate::config::ClientConfig {
                    name: CHATBOT.into(),
                    account: String::new(),
                    day: c.day.clone(),
                    goals_per_hour: c.goals_per_hour,
                });
        }
        self.config
            .clients
            .iter()
            .find(|c| c.name == client)
            .cloned()
    }

    /// Why a client may not submit another goal now: its goals in the last
    /// hour, or a daily budget of its own already used up (D-56).
    fn client_limit(&self, client: &str) -> Option<String> {
        let c = self.client_limits(client)?;
        let now = self.clock.now();
        let hour = self
            .state
            .client_goals
            .get(client)
            .map_or(0, |t| t.iter().filter(|&&t| t > now - 3_600_000).count())
            as u64;
        if hour >= c.goals_per_hour {
            return Some(format!(
                "client `{client}` has submitted {hour} goals in the last hour, its limit"
            ));
        }
        let day = crate::state::day_of(now);
        let used = self.state.day_used(&client_scope(client), day);
        let full = |limit: Option<u64>, used: u64| limit.is_some_and(|l| used >= l);
        if full(c.day.spend_micros, used.spend_micros)
            || full(c.day.model_calls, used.model_calls)
            || full(c.day.actions, used.actions)
        {
            return Some(format!(
                "client `{client}`'s daily budget is used up (UTC day)"
            ));
        }
        None
    }

    /// The daily budgets of the client whose goal `root` is, if it has
    /// any (D-56).
    fn client_day_budgets(&self, root: GoalId) -> Option<(String, crate::policy::Budgets)> {
        let client = self.state.root_client(root)?;
        let c = self.client_limits(client)?;
        let d = &c.day;
        if d.spend_micros.is_none() && d.model_calls.is_none() && d.actions.is_none() {
            return None;
        }
        Some((
            client.to_owned(),
            crate::policy::Budgets {
                spend_micros: d.spend_micros.unwrap_or(u64::MAX),
                model_calls: d.model_calls.unwrap_or(u64::MAX),
                actions: d.actions.unwrap_or(u64::MAX),
            },
        ))
    }

    /// Withdraw a goal and every unfinished goal beneath it: each gets
    /// `goal.cancelled` from `actor` and is then stopped as any goal is.
    fn cancel_goal(
        &mut self,
        actor: Actor,
        goal: &str,
        reason: &str,
    ) -> Result<Value, KernelError> {
        let bad = |m: &str| KernelError::Config(m.to_owned());
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(bad("give a reason"));
        }
        let id: GoalId = goal.parse().map_err(|_| bad("not a goal id"))?;
        if !self.state.goals.contains_key(&id) {
            return Err(bad("there is no such goal"));
        }
        if self.state.open_roots.contains_key(&id) {
            return Err(bad(
                "a root opened to stay open is closed, not cancelled (D-80): close it, and \
                 cancel the goals under it one by one if they must stop",
            ));
        }
        if self.goal_finished(id) {
            return Err(bad("that goal is already finished"));
        }
        // The goal first, then the goals beneath it, so nothing it was
        // waiting for resumes it.
        let mut tree = vec![id];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            let mut children: Vec<GoalId> = self
                .state
                .goals
                .iter()
                .filter(|(_, g)| g.parent == Some(parent))
                .map(|(c, _)| *c)
                .collect();
            children.sort();
            tree.extend(children);
            i += 1;
        }
        let who = match &actor {
            Actor::Client { name } => format!("client `{name}`"),
            _ => "the human".to_owned(),
        };
        let root = self
            .log
            .read_all()?
            .iter()
            .find(|e| e.event_type == "goal.submitted" && e.goal.is_some_and(|g| g.goal_id == id))
            .and_then(|e| e.goal)
            .map_or(id, |g| g.root_goal_id);
        let mut cancelled = Vec::new();
        for g in tree {
            if self.goal_finished(g) {
                continue;
            }
            let scope = Scope::pack(self.state.goals[&g].pack.clone())?;
            let event = self.append(
                NewEvent::new(
                    "goal.cancelled",
                    scope,
                    actor.clone(),
                    json!({ "reason": reason }),
                )
                .in_goal(root, g),
            )?;
            self.stop_goal(&event, &format!("cancelled by {who}: {reason}"))?;
            cancelled.push(g.to_string());
        }
        Ok(json!({ "cancelled": cancelled }))
    }

    fn human_op(&mut self, request: HumanRequest) -> Result<Value, String> {
        let err = |e: KernelError| e.to_string();
        match request {
            HumanRequest::SubmitGoal {
                description,
                project,
                simulate,
                pack,
            } => {
                if description.trim().is_empty() {
                    return Err("a goal needs a description".into());
                }
                if project.as_ref().is_some_and(|p| p.trim().is_empty()) {
                    return Err("a project needs a name".into());
                }
                let goal = self
                    .submit_to(pack.as_deref(), &description, project.as_deref(), simulate)
                    .map_err(err)?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::OpenRoot {
                description,
                budgets,
            } => {
                let goal = self.open_root(Actor::Human, &description, budgets.as_ref())?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::FileGoal {
                under,
                description,
                project,
                simulate,
                pack,
            } => {
                if project.as_ref().is_some_and(|p| p.trim().is_empty()) {
                    return Err("a project needs a name".into());
                }
                let goal = self.file_goal(
                    Actor::Human,
                    &under,
                    pack.as_deref(),
                    &description,
                    project.as_deref(),
                    simulate,
                )?;
                Ok(json!({ "goal": goal.to_string() }))
            }
            HumanRequest::CloseRoot { goal, reason } => {
                self.close_root(Actor::Human, &goal, reason.as_deref())
            }
            HumanRequest::ReopenRoot { goal, budgets } => self.reopen_root(&goal, &budgets),
            HumanRequest::SetRootBudget { goal, key, value } => {
                self.set_root_budget(&goal, &key, value)
            }
            HumanRequest::Undo { action } => self.undo(&action).map_err(err),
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
            } => self
                .answer_as(Actor::Human, &escalation, &answer, note)
                .map_err(err),
            HumanRequest::Policy => {
                let pack = self.pack_named(None)?.name.clone();
                Ok(to_value(self.policy_view(&pack)))
            }
            HumanRequest::Packs => Ok(to_value(self.pack_views())),
            HumanRequest::LoadPack { name } => self.load_pack(&name),
            HumanRequest::RemovePack { name } => self.remove_pack(&name),
            HumanRequest::GoalResult { goal } => {
                let id: GoalId = goal.parse().map_err(|_| "not a goal id".to_owned())?;
                self.result_view(id)
                    .map_err(err)?
                    .ok_or_else(|| format!("there is no goal {goal}"))
            }
            HumanRequest::SetPolicy {
                key,
                value,
                pack,
                global,
            } => {
                policy::check_value(&key, &value)?;
                let scope = self.policy_scope(&key, pack.as_deref(), global)?;
                let old = self
                    .state
                    .policy_value(scope.as_str(), &key)
                    .unwrap_or(Value::Null);
                if old == value {
                    return Ok(json!({ "changed": false }));
                }
                let event = self.under_signature(
                    NewEvent::new(
                        "policy.changed",
                        scope,
                        Actor::Human,
                        json!({ "key": key, "old": old, "new": value }),
                    ),
                    2,
                );
                let changed = self.append(event).map_err(err)?;
                // A new retention period applies at once (D-60).
                if key == policy::RETENTION_DAYS {
                    self.apply_retention(Some(&changed)).map_err(err)?;
                }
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
            HumanRequest::Say { text } => self.say(&text),
            HumanRequest::ReleaseKillSwitch { reason } => {
                if reason.trim().is_empty() {
                    return Err("give a reason".into());
                }
                if self.state.kill_switch.is_none() {
                    self.supervisor.release();
                    return Ok(json!({ "engaged": false }));
                }
                let event = self.under_signature(
                    NewEvent::new(
                        "killswitch.released",
                        Scope::Kernel,
                        Actor::Human,
                        json!({ "reason": reason }),
                    ),
                    2,
                );
                self.append(event).map_err(err)?;
                self.supervisor.release();
                // Approved actions held by the switch run now.
                let held: Vec<EventId> = self
                    .state
                    .actions
                    .values()
                    .filter(|a| a.executed.is_none() && a.failed.is_none())
                    .filter_map(|a| a.approved.as_ref().map(|(id, _)| *id))
                    .collect();
                for id in held {
                    self.queue.push_back((id, Hook::Execute));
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
            HumanRequest::CancelGoal { goal, reason } => {
                self.cancel_goal(Actor::Human, &goal, &reason).map_err(err)
            }
            HumanRequest::Subscribe { .. } => {
                Err("subscribe through the channel, not as a single request".into())
            }
            HumanRequest::SearchLog {
                event_type,
                goal,
                text,
                after_seq,
                before_seq,
                limit,
            } => self.search_log(
                event_type.as_deref(),
                goal.as_deref(),
                text.as_deref(),
                after_seq,
                before_seq,
                limit,
            ),
            HumanRequest::Trace { event } => self.trace(&event),
            HumanRequest::GoalTree { goal } => self.goal_tree(&goal),
            HumanRequest::Samples { all } => self.samples(all),
            HumanRequest::ReviewSample {
                sample,
                verdict,
                note,
            } => self.review_sample(&sample, &verdict, note),
            HumanRequest::Knowledge => self.knowledge_view(),
            HumanRequest::AcceptKnowledge { proposal, note } => {
                self.accept_knowledge(&proposal, note)
            }
            HumanRequest::RejectKnowledge { proposal, reason } => {
                self.reject_knowledge(&proposal, &reason)
            }
            HumanRequest::RevertKnowledge { skill, reason } => {
                self.revert_knowledge(&skill, &reason)
            }
            HumanRequest::Replay { invocation, model } => {
                self.replay_now(&invocation, model.as_deref())
            }
            HumanRequest::Replays { invocation } => self.replays(invocation.as_deref()),
            HumanRequest::ChatReplay {
                since_ms,
                until_ms,
                models,
                limit,
                plan,
            } => {
                if plan {
                    self.chat_replay_plan(since_ms, until_ms, &models, limit)
                } else {
                    self.chat_replay_now(since_ms, until_ms, &models, limit)
                }
            }
            HumanRequest::ReplayRuns { run } => self.replay_runs(run.as_deref()),
            HumanRequest::Verify => self
                .log
                .verify()
                .map(to_value)
                .map_err(|e| format!("the log was altered: {e}")),
            HumanRequest::Devices => Ok(self.devices_view()),
            HumanRequest::PairPhone { name, code_hash } => self.pair_phone(&name, &code_hash),
            HumanRequest::ClaimPhone { code, session_hash } => {
                self.claim_phone(&code, &session_hash)
            }
            HumanRequest::UnpairPhone { name, reason } => self.unpair_phone(&name, &reason),
            HumanRequest::Phones => Ok(self.phones_view()),
            HumanRequest::EnrolDevice {
                name,
                public_key,
                recover,
            } => self.enrol_device(&name, &public_key, recover),
            HumanRequest::RevokeDevice { name, reason } => self.revoke_device(&name, &reason),
            HumanRequest::WithdrawApproval { action, reason } => {
                self.withdraw_approval(&action, &reason).map_err(err)
            }
            HumanRequest::Prepare { .. } | HumanRequest::Signed { .. } => {
                Err("an operation is prepared or signed once, not inside another".into())
            }
        }
    }

    /// The scope a policy key is set in: the installation's, or a pack's.
    fn policy_scope(&self, key: &str, pack: Option<&str>, global: bool) -> Result<Scope, String> {
        if global {
            if pack.is_some() {
                return Err("a global policy names no pack".into());
            }
            if !policy::global_key(key) {
                return Err(format!(
                    "`{key}` is set per pack; the global keys are the daily budgets (D-47), \
                     `{}`, `{}`, `{}`, `{}`, `{}` and `{}`",
                    policy::SAMPLE_RATE,
                    policy::RETENTION_DAYS,
                    policy::CLASS3_DELAY,
                    policy::SIGNING_CHALLENGE,
                    policy::TOOL_SANDBOX_MAX_AGE,
                    policy::PHONE_IDLE_DAYS
                ));
            }
            return Ok(Scope::Kernel);
        }
        if policy::only_global(key) {
            return Err(format!(
                "`{key}` is set for the whole installation: set it as a global policy"
            ));
        }
        // The orchestrator's budget is set as a pack's is (D-116).
        if pack == Some(ORCHESTRATOR) {
            if self.config.orchestrator().is_none() {
                return Err("no orchestrator is configured in this installation".into());
            }
            if !policy::orchestrator_key(key) {
                return Err(format!(
                    "`{key}` is not set for the orchestrator: it takes its budget's keys, {}",
                    policy::ORCHESTRATOR_KEYS
                        .map(|k| format!("`{k}`"))
                        .join(", ")
                ));
            }
            return Scope::pack(ORCHESTRATOR).map_err(|e| e.to_string());
        }
        Ok(self.pack_named(pack)?.scope())
    }

    /// Withdraw a class 3 approval still waiting out its delay (D-68): the
    /// action is rejected, by the human. Unsigned: it only stops something.
    fn withdraw_approval(&mut self, action: &str, reason: &str) -> Result<Value, KernelError> {
        let bad = |m: &str| KernelError::Config(m.to_owned());
        if reason.trim().is_empty() {
            return Err(bad("give a reason"));
        }
        let id: EventId = action.parse().map_err(|_| bad("not an action id"))?;
        let a = self
            .state
            .actions
            .get(&id)
            .ok_or_else(|| bad("there is no such action"))?;
        let waiting = a.approved.as_ref().map(|(ap, _)| *ap).filter(|ap| {
            a.executed.is_none()
                && a.failed.is_none()
                && a.rejected.is_none()
                && !self.running_tools.contains(ap)
                && self
                    .state
                    .timer_for(*ap, CLASS3_DELAY)
                    .is_some_and(|(_, t)| t.fired.is_none())
        });
        let Some(approved) = waiting else {
            return Err(bad(
                "that action is not waiting out a class 3 delay: only an approval still in its                  delay can be withdrawn",
            ));
        };
        let Some(event) = self.log.get(approved)? else {
            return Err(bad("there is no such action"));
        };
        let mut new = NewEvent::new(
            "action.rejected",
            event.scope.clone(),
            Actor::Human,
            json!({ "by": "human", "reason": format!("approval withdrawn: {}", reason.trim()) }),
        )
        .caused_by(approved);
        new.goal = event.goal;
        let e = self.append(new)?;
        Ok(json!({ "rejected": e.id.to_string() }))
    }

    /// Undo an executed action through its tool (FR-ACT-8): only an action
    /// whose tool declares an undo, within its window, once, and not while the
    /// kill switch is engaged. Logged as `action.undone`, from the human.
    fn undo(&mut self, action: &str) -> Result<Value, KernelError> {
        let bad = |m: String| KernelError::Config(m);
        let given: EventId = action.parse().map_err(|_| bad("not an action id".into()))?;
        // The proposal, the approval or the execution names the action (D-120).
        let id = self
            .state
            .undo_action(given)
            .ok_or_else(|| bad("no action with that id".into()))?;
        let a = self.state.actions[&id].clone();
        if a.undone.is_some() {
            return Err(bad("that action is already undone".into()));
        }
        let Some(executed) = a.executed else {
            return Err(bad("that action was not executed".into()));
        };
        let Some(executed) = self.log.get(executed)? else {
            return Err(bad("that action was not executed".into()));
        };
        if self.simulated(&executed) {
            return Err(bad(
                "that action ran on a simulator and changed nothing".into()
            ));
        }
        let Some(decl) = self.registry.get(&a.tool).filter(|t| t.undo.is_some()) else {
            return Err(bad(format!("`{}` cannot undo its actions", a.tool)));
        };
        let decl = decl.clone();
        // A tool that declares no window can undo at any time.
        let open = decl.undo_window_s.is_none()
            || self
                .state
                .timer_for(executed.id, UNDO_WINDOW)
                .is_some_and(|(_, t)| t.fired.is_none());
        if !open {
            return Err(bad("the undo window of that action has closed".into()));
        }
        if self.supervisor.is_engaged() {
            return Err(bad("the kill switch is engaged; release it first".into()));
        }
        let result = match executed.payload["output"].as_str() {
            Some(h) => self.log.get_json(h)?,
            None => None,
        };
        let Some(adapter) = self.registry.adapter_of(&a.tool).cloned() else {
            return Err(bad(format!("tool `{}` is no longer registered", a.tool)));
        };
        // P-26: an undo through a sandboxed tool runs only on a proven
        // sandbox. The human is there, so it is refused, not held.
        let mut sandboxed = None;
        if adapter.sandbox {
            let project = self.project_of(&executed);
            let gate = self.sandbox_gate(&executed, &adapter.name, project.as_deref())?;
            if let Some(why) = gate.refusal() {
                // The window keeps running meanwhile (P-31): say how long is left.
                let left = match self.state.timer_for(executed.id, UNDO_WINDOW) {
                    Some((_, t)) => {
                        let s = (t.fires_at_ms - self.clock.now()).max(0) / 1000;
                        format!(
                            "its undo window closes in {} ({}), and does not wait for the \
                             sandbox",
                            duration_text(s),
                            utc_text(t.fires_at_ms)
                        )
                    }
                    None => "it has no undo window, so it can still be undone later".into(),
                };
                return Err(bad(format!(
                    "{why}; try the undo again once it is back: {left}"
                )));
            }
            if let tool_box::Gate::Run(sb) = gate {
                sandboxed = Some(sb);
            }
        }
        let (reply, record) = gateway::call_tool(
            &adapter,
            &ToolCall {
                protocol: PROTOCOL_VERSION,
                op: "undo".into(),
                tool: a.tool.clone(),
                arguments: a.arguments.clone(),
                settings: self.tool_settings(&adapter.name),
                approved_class: a.classified.as_ref().map(|c| c.1),
                action: Some(id.to_string()),
                project_dir: self.project_dir(self.project_of(&executed).as_ref()),
                supply_dir: self.supply_dir(&adapter, self.project_of(&executed).as_ref()),
                project: self.project_of(&executed),
                result,
            },
            &self.supervisor,
            id,
            sandboxed.as_deref(),
            &self.host_versioning(),
        );
        self.log_syncs(&executed, id, record.syncs)?;
        if adapter.sandbox && matches!(reply, ToolReply::Error { .. }) {
            self.after_sandboxed_error(&executed)?;
        }
        match reply {
            ToolReply::Executed { result } => {
                let output = self.log.put_json(&result)?;
                let mut new = self.under_signature(
                    NewEvent::new(
                        "action.undone",
                        executed.scope.clone(),
                        Actor::Human,
                        json!({ "action_event_id": id.to_string(), "output": output }),
                    )
                    .caused_by(executed.id),
                    2,
                );
                new = with_image(new, record.image.as_deref(), 3);
                new.goal = executed.goal;
                let e = self.append(new)?;
                Ok(json!({ "undone": e.id.to_string(), "result": result }))
            }
            ToolReply::Error { message } => {
                Err(bad(format!("the tool could not undo it: {message}")))
            }
            other => Err(bad(format!("the tool gave no undo result ({other:?})"))),
        }
    }

    /// Log the kill switch as engaged, once, with the reason it was engaged for.
    /// Logged as from whoever engaged it first: the human, or a model
    /// client (D-57).
    fn log_kill_switch(&mut self) -> Result<(), KernelError> {
        if self.state.kill_switch.is_none() {
            let actor = match self.supervisor.engaged_by_client() {
                Some(name) => Actor::Client { name },
                None => Actor::Human,
            };
            let reason = self
                .supervisor
                .reason()
                .unwrap_or_else(|| "engaged by the human".into());
            self.append(NewEvent::new(
                "killswitch.engaged",
                Scope::Kernel,
                actor,
                json!({ "reason": reason }),
            ))?;
        }
        Ok(())
    }

    fn answer_as(
        &mut self,
        actor: Actor,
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
            if !r.options.iter().any(|o| o == answer) {
                return Err(KernelError::Config(format!(
                    "answer this with one of: {}",
                    r.options.join(", ")
                )));
            }
            if let Some(need) = r.need {
                if !self.need_open(need) {
                    return Err(bad("that need is already settled"));
                }
                if answer == "answer" && note.as_ref().is_none_or(|n| n.trim().is_empty()) {
                    return Err(bad(
                        "answer `answer` with a note: the note is what the role is given",
                    ));
                }
            }
            // A repeat hold's `continue` is always taken (D-122): a budget
            // that refuses then holds the work again on its own.
            if let Some((role, _)) = &r.hold
                && !r.repeat
                && answer == "continue"
                && let Some(g) = r.goal
                && let Some(raised) = self.log.get(id)?
            {
                let calls_model = self.calls_model(&raised, role);
                if let Some(still) =
                    self.budget_refusal(raised.scope.as_str(), g.root_goal_id, calls_model)
                {
                    return Err(KernelError::Config(format!(
                        "the budget still refuses: {still}. Raise it first, then answer \
                         `continue`"
                    )));
                }
            }
            if let (Some(item), Some(t)) = (answer.strip_prefix(REWORK), r.failed_task) {
                let failed = self.state.tasks[&t].item.clone();
                if let Some(open) = self.rework_blocked(r.goal, item, &failed) {
                    return Err(KernelError::Config(format!(
                        "`{item}` cannot be sent back while `{open}`, which comes after it, is \
                         still open; answer again once it is done, or choose another answer"
                    )));
                }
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
            if !ACTION_ANSWERS.contains(&answer) {
                return Err(bad("answer an action with `approve`, `reject` or `stop`"));
            }
            a.goal
        } else {
            return Err(bad("no escalation with that id is waiting"));
        };
        let mut payload = json!({ "answer": answer });
        if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
            payload["note"] = json!(n);
        }
        let scope = self
            .log
            .get(id)?
            .map(|e| e.scope)
            .ok_or_else(|| bad("no escalation with that id is waiting"))?;
        let mut new = self.under_signature(
            NewEvent::new("escalation.answered", scope, actor, payload).caused_by(id),
            2,
        );
        new.goal = goal;
        let e = self.append(new)?;
        Ok(json!({ "answered": e.id.to_string() }))
    }

    /// Load a pack from the pack folders, or replace the loaded one of that
    /// name, while every other pack keeps running (FR-PACK-2). It is checked
    /// as at start. An invocation already running finishes under the version
    /// it started with; the next one uses the new version.
    fn load_pack(&mut self, name: &str) -> Result<Value, String> {
        let pack = self.config.load_pack(name)?;
        admit(&self.registry, &self.skills, &pack)?;
        for service in self.config.services_of(&pack).keys() {
            if !self.services.started().iter().any(|(s, _)| s == service) {
                return Err(format!(
                    "pack `{name}` needs service `{service}`, which starts only with the kernel: \
                     restart it with this pack in the configuration"
                ));
            }
        }
        let handlers =
            install_handlers(&self.sandbox, &self.options, &pack).map_err(|e| e.to_string())?;
        let version = pack.version.clone();
        self.handlers.retain(|(p, _), _| p != name);
        self.handlers.extend(handlers);
        self.role_hooks.insert(name.to_owned(), hooks_of(&pack));
        self.config.packs.insert(name.to_owned(), pack);
        let logged = self.log_pack_loaded(name).map_err(|e| e.to_string())?;
        // P-26: a pack that grants a sandboxed tool has it proven now. The
        // load succeeds whatever the proof finds, and says what it found.
        let grants = self
            .config
            .packs
            .get(name)
            .is_some_and(|p| self.grants_sandboxed(p));
        if grants {
            self.prove_tool_sandbox("pack_load", None)
                .map_err(|e| e.to_string())?;
        }
        // As at start: queue each of the pack's events whose handling is
        // not finished, now with this version's hooks.
        let events = self.log.read_all().map_err(|e| e.to_string())?;
        for e in events.iter().filter(|e| e.scope.as_str() == name) {
            self.enqueue(e);
        }
        let tool_sandbox = self
            .tool_box
            .view()
            .filter(|_| grants)
            .map(|v| json!({ "state": v.state, "reason": v.reason }));
        Ok(json!({
            "name": name,
            "version": version,
            "changed": logged,
            "tool_sandbox": tool_sandbox,
        }))
    }

    /// Stop running a pack. Refused while one of its goals is open: stop
    /// those first. Its events stay in the log, and wait if it is loaded
    /// again.
    fn remove_pack(&mut self, name: &str) -> Result<Value, String> {
        let scope = self.pack_named(Some(name))?.scope();
        let open = self.open_goals(name);
        if open > 0 {
            return Err(format!(
                "pack `{name}` has {open} open goal(s); it is removed once they are finished"
            ));
        }
        self.config.packs.remove(name);
        self.role_hooks.remove(name);
        self.handlers.retain(|(p, _), _| p != name);
        let event = self.under_signature(
            NewEvent::new("pack.removed", scope, Actor::Human, json!({ "name": name })),
            2,
        );
        self.append(event).map_err(|e| e.to_string())?;
        Ok(json!({ "removed": name }))
    }

    /// How many goals of a pack are not finished.
    fn open_goals(&self, pack: &str) -> u64 {
        self.state
            .goals
            .iter()
            .filter(|(id, g)| g.pack == pack && !self.goal_finished(**id))
            .count() as u64
    }

    fn pack_views(&self) -> Vec<PackView> {
        self.config
            .user_packs()
            .map(|p| PackView {
                name: p.name.clone(),
                version: p.version.clone(),
                description: p.description.clone(),
                open_goals: self.open_goals(&p.name),
                policy: self.policy_view(&p.name),
                sensitive: self.config.sensitive_packs.contains(&p.name),
                project: self.config.pack_projects.get(&p.name).cloned(),
            })
            .collect()
    }

    /// The project of a goal submitted to `scope` naming `project` (D-113):
    /// the one it names, else its pack's in the configuration's
    /// `pack_projects`, marked as from the configuration.
    pub(crate) fn goal_project(
        &self,
        scope: &Scope,
        project: Option<&str>,
    ) -> (Option<String>, bool) {
        match project {
            Some(p) => (Some(p.to_owned()), false),
            None => match self.config.pack_projects.get(scope.as_str()) {
                Some(p) => (Some(p.clone()), true),
                None => (None, false),
            },
        }
    }

    fn policy_view(&self, pack: &str) -> PolicyView {
        let budgets = self.state.budgets(pack);
        PolicyView {
            pack: pack.to_owned(),
            threshold: self.state.threshold(pack),
            budget_spend_micros: budgets.spend_micros,
            budget_model_calls: budgets.model_calls,
            budget_actions: budgets.actions,
            class3_delay_seconds: self.state.class3_delay(pack),
        }
    }

    pub fn status(&self) -> Result<StatusView, KernelError> {
        let goals = self
            .state
            .goals
            .keys()
            .filter_map(|id| self.goal_view(*id))
            .collect();
        let escalations = self
            .state
            .pending_escalations()
            .into_iter()
            .map(|id| self.escalation_view(id))
            .collect::<Result<_, _>>()?;
        let packs: Vec<PolicyView> = self
            .config
            .user_packs()
            .map(|p| self.policy_view(&p.name))
            .collect();
        let day = crate::state::day_of(self.clock.now());
        let days = std::iter::once(Scope::Kernel.as_str().to_owned())
            .chain(self.config.packs.keys().cloned())
            .filter_map(|scope| {
                let b = self.state.day_budgets(&scope)?;
                let u = self.state.day_used(&scope, day);
                let set = |v: u64| (v != u64::MAX).then_some(v);
                Some(DayView {
                    scope,
                    spend_micros: set(b.spend_micros),
                    model_calls: set(b.model_calls),
                    actions: set(b.actions),
                    used_spend_micros: u.spend_micros,
                    used_model_calls: u.model_calls,
                    used_actions: u.actions,
                })
            })
            .chain(self.config.clients.iter().map(|c| {
                let u = self.state.day_used(&client_scope(&c.name), day);
                DayView {
                    scope: client_scope(&c.name),
                    spend_micros: c.day.spend_micros,
                    model_calls: c.day.model_calls,
                    actions: c.day.actions,
                    used_spend_micros: u.spend_micros,
                    used_model_calls: u.model_calls,
                    used_actions: u.actions,
                }
            }))
            .collect();
        Ok(StatusView {
            goals,
            days,
            escalations,
            policy: packs
                .first()
                .cloned()
                .unwrap_or_else(|| self.policy_view("")),
            packs,
            kill_switch: self.state.kill_switch.clone(),
            tool_sandbox: self.tool_box.view(),
            adapters: self.adapter_views(),
            open_roots: self.open_root_views(),
            last_seq: self.state.last_seq,
            phone_idle_days: Some(self.state.phone_idle_days()),
            orchestrator: self
                .config
                .orchestrator()
                .map(|_| self.policy_view(ORCHESTRATOR)),
            chatbot: self.chatbot_view(),
            sensitive_packs: self.config.sensitive_packs.iter().cloned().collect(),
        })
    }

    /// One goal as a goal-setter sees it, with its parent and root (FR-UP-4).
    fn goal_view(&self, id: GoalId) -> Option<GoalView> {
        let g = self.state.goals.get(&id)?;
        let (status, detail) = match &g.status {
            _ if self.state.open_roots.get(&id).is_some_and(|r| r.closed) => ("closed", None),
            _ if self.state.open_roots.contains_key(&id) => ("open", None),
            GoalStatus::Submitted => ("submitted", None),
            GoalStatus::Working => ("working", None),
            GoalStatus::Produced { work } => ("produced", Some(work.to_string())),
            GoalStatus::Completed { work } => ("completed", work.map(|w| w.to_string())),
            GoalStatus::Failed { reason } => ("failed", Some(reason.clone())),
        };
        let mut root = id;
        while let Some(p) = self.state.goals.get(&root).and_then(|g| g.parent) {
            root = p;
        }
        Some(GoalView {
            id: id.to_string(),
            pack: g.pack.clone(),
            description: g.description.clone(),
            status: status.into(),
            detail,
            parent: g.parent.map(|p| p.to_string()),
            root: g.parent.map(|_| root.to_string()),
            under: g.under.map(|u| u.to_string()),
        })
    }

    /// The orchestrator's instructions, with the capability descriptor of
    /// every pack it may route to (FR-UP-2): its name and description, and
    /// nothing else of it.
    fn routing_instructions(&self, role: &RoleConfig) -> String {
        let mut out = role.instructions.trim().to_owned();
        out.push_str(
            "\n\nYou route work to packs. Each pack takes goals of one kind, described below. \
             Reply with work of the form {\"goals\": [{\"pack\": NAME, \"description\": \
             ..., \"project\": NAME}]}: one goal per pack that has a part to do, each described \
             so that the pack can do its part alone. An empty list says that no pack can do \
             it. `project` is optional: it names the project (a versioned folder of files) \
             the goal works in. A goal that leaves it out works in the project of the request \
             or need it was routed for, or in none if that has none; name a project wherever \
             a goal needs its own, or a different one. When a goal needs another's result, \
             give that one an `id` and list it in the later goal's `after`: the later goal \
             starts once every goal it comes after has completed, and is given their \
             results; it never starts if one of them fails. Goals with no `after` start at \
             once, side by side.\nPacks:\n",
        );
        for p in self.config.user_packs() {
            out.push_str(&format!(
                "- {}: {}\n",
                p.name,
                p.description
                    .as_deref()
                    .unwrap_or("(no description)")
                    .trim()
            ));
        }
        out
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
        // The pack is the escalation's own scope; none for the kernel's.
        let pack = events
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.scope.as_str().to_owned())
            .filter(|s| s != Scope::Kernel.as_str());
        let events: Vec<Value> = events.iter().map(event_json).collect();
        let fails_at_ms = self
            .state
            .timer_for(id, ESCALATION_DEADLINE)
            .map(|(_, t)| t.fires_at_ms);

        if let Some(r) = self.state.reviews.get(&id) {
            return Ok(EscalationView {
                id: id.to_string(),
                kind: if r.need.is_some() {
                    "need".into()
                } else if r.hold.is_some() && r.repeat {
                    "repeat".into()
                } else if r.hold.is_some() {
                    "budget".into()
                } else if r.sandbox.is_some() {
                    "tool_sandbox".into()
                } else if r.failed_task.is_some() {
                    "task_failed".into()
                } else {
                    "review".into()
                },
                goal: r.goal.map(|g| g.goal_id.to_string()),
                pack,
                role: "kernel".into(),
                question: r.question.clone(),
                quoted: r.quoted.clone(),
                options: r.options.clone(),
                tool: None,
                arguments: None,
                class: None,
                basis: None,
                events,
                fails_at_ms,
            });
        }
        if let Some(q) = self.state.questions.get(&id) {
            return Ok(EscalationView {
                id: id.to_string(),
                kind: "question".into(),
                goal: q.goal.map(|g| g.goal_id.to_string()),
                pack,
                role: q.role.clone(),
                question: q.text.clone(),
                quoted: vec![],
                options: q.options.clone(),
                tool: None,
                arguments: None,
                class: None,
                basis: None,
                events,
                fails_at_ms,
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
            pack,
            role: a.role.clone(),
            quoted: vec![],
            question: format!(
                "Role `{}` asks to use `{}` (class {}). Approve?",
                a.role,
                a.tool,
                class.unwrap_or(3)
            ),
            options: ACTION_ANSWERS.map(str::to_owned).into(),
            tool: Some(a.tool.clone()),
            arguments: Some(a.arguments.clone()),
            class,
            basis,
            events,
            fails_at_ms,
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

    /// The content hash of the work a goal handed in, if it handed in any.
    fn goal_output_hash(&self, goal: GoalId) -> Result<Option<String>, KernelError> {
        let work = match self.state.goals.get(&goal).map(|g| &g.status) {
            Some(
                GoalStatus::Produced { work }
                | GoalStatus::Completed {
                    work: Some(work), ..
                },
            ) => *work,
            _ => return Ok(None),
        };
        Ok(self
            .log
            .get(work)?
            .and_then(|e| e.payload["output"].as_str().map(str::to_owned)))
    }

    /// Whether a goal handed in work whose content has since expired under
    /// retention (D-60).
    fn goal_output_expired(&self, goal: GoalId) -> Result<bool, KernelError> {
        match self.goal_output_hash(goal)? {
            Some(h) => Ok(self.log.blob_expired(&h)?),
            None => Ok(false),
        }
    }

    /// The content hashes of the results a goal still to finish will be
    /// given (D-86): in a routing not yet settled, the result of each goal
    /// that a goal of the same routing comes after, while that later goal
    /// is unfinished or not yet submitted. Retention keeps them.
    pub(super) fn awaited_results(&self) -> Result<HashSet<String>, KernelError> {
        let mut out = HashSet::new();
        for (rid, r) in &self.state.routings {
            if self.routing_settled(r) {
                continue;
            }
            let Some(routed) = self.log.get(*rid)? else {
                continue;
            };
            let goals = routed.payload["goals"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (n, g) in goals.iter().enumerate() {
                let waiting = r.items.get(&n).is_none_or(|id| !self.goal_finished(*id));
                if !waiting {
                    continue;
                }
                for name in after_of(g) {
                    let before = goals
                        .iter()
                        .position(|p| p["id"].as_str() == Some(name))
                        .and_then(|j| r.items.get(&j));
                    if let Some(h) = before.map(|b| self.goal_output_hash(*b)).transpose()? {
                        out.extend(h);
                    }
                }
            }
        }
        Ok(out)
    }

    /// A goal's result as the human channel gives it: its view, whether it
    /// is finished, its output, and the same for each goal submitted for it
    /// (`goals`), so a request routed by the orchestrator shows what each
    /// of its goals did (B-85). The tree is bounded by `max_goal_depth`.
    fn result_view(&self, id: GoalId) -> Result<Option<Value>, KernelError> {
        let (Some((_, output)), Some(view)) = (self.goal_result(id)?, self.goal_view(id)) else {
            return Ok(None);
        };
        let mut goals = Vec::new();
        let filed = self.state.open_roots.get(&id).map(|r| r.filed.clone());
        let children: Vec<GoalId> = match filed {
            Some(filed) => filed,
            None => self
                .state
                .goals
                .iter()
                .filter(|(_, g)| g.parent == Some(id))
                .map(|(c, _)| *c)
                .collect(),
        };
        for child in children {
            goals.extend(self.result_view(child)?);
        }
        let mut out = json!({
            "goal": to_value(view),
            "finished": self.goal_finished(id),
            "output": output,
        });
        if !goals.is_empty() {
            out["goals"] = Value::Array(goals);
        }
        Ok(Some(out))
    }
}

impl Drop for Kernel {
    /// Stop every agent, model and tool process still running: none may
    /// outlive the kernel that started it.
    fn drop(&mut self) {
        self.supervisor.stop_all();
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
        move |elevation: human::Elevation,
              request: HumanRequest,
              send: &mut dyn FnMut(&HumanResponse) -> bool| {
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
                    let r = if tx
                        .send(Command::Human {
                            request,
                            reply,
                            elevation,
                        })
                        .is_ok()
                    {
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

/// Requests from the client channel (D-56): the caller's account names the
/// client; one no client has is refused before the dispatcher hears of it.
/// The kill switch is engaged at once, as from the human channel.
fn client_handler(
    commands: Sender<Command>,
    kill: Arc<Supervisor>,
    by_sid: BTreeMap<String, String>,
) -> Arc<human::ClientHandler> {
    let commands = std::sync::Mutex::new(commands);
    Arc::new(
        move |sid: &str, request: HumanRequest, send: &mut dyn FnMut(&HumanResponse) -> bool| {
            let Some(client) = by_sid.get(sid).cloned() else {
                send(&HumanResponse::Error {
                    message: "this account is not one of the installation's clients".into(),
                });
                return;
            };
            if let HumanRequest::EngageKillSwitch { reason } = &request
                && !reason.trim().is_empty()
            {
                kill.engage_by(reason, Some(&client));
            }
            let tx = commands.lock().unwrap().clone();
            let (reply, response) = std::sync::mpsc::channel();
            let r = if tx
                .send(Command::Client {
                    client,
                    request,
                    reply,
                })
                .is_ok()
            {
                response.recv().ok()
            } else {
                None
            };
            send(&r.unwrap_or_else(|| HumanResponse::Error {
                message: "the kernel has stopped".into(),
            }));
        },
    )
}

/// A request's operation, as the protocol names it (`op`).
fn operation_name(request: &HumanRequest) -> &'static str {
    match request {
        HumanRequest::SubmitGoal { .. } => "submit_goal",
        HumanRequest::OpenRoot { .. } => "open_root",
        HumanRequest::FileGoal { .. } => "file_goal",
        HumanRequest::CloseRoot { .. } => "close_root",
        HumanRequest::ReopenRoot { .. } => "reopen_root",
        HumanRequest::SetRootBudget { .. } => "set_root_budget",
        HumanRequest::Undo { .. } => "undo",
        HumanRequest::Status => "status",
        HumanRequest::Escalations => "escalations",
        HumanRequest::Answer { .. } => "answer",
        HumanRequest::Policy => "policy",
        HumanRequest::SetPolicy { .. } => "set_policy",
        HumanRequest::GoalResult { .. } => "goal_result",
        HumanRequest::Packs => "packs",
        HumanRequest::LoadPack { .. } => "load_pack",
        HumanRequest::RemovePack { .. } => "remove_pack",
        HumanRequest::EngageKillSwitch { .. } => "engage_kill_switch",
        HumanRequest::ReleaseKillSwitch { .. } => "release_kill_switch",
        HumanRequest::GoalEvents { .. } => "goal_events",
        HumanRequest::CancelGoal { .. } => "cancel_goal",
        HumanRequest::Subscribe { .. } => "subscribe",
        HumanRequest::SearchLog { .. } => "search_log",
        HumanRequest::Trace { .. } => "trace",
        HumanRequest::GoalTree { .. } => "goal_tree",
        HumanRequest::Samples { .. } => "samples",
        HumanRequest::ReviewSample { .. } => "review_sample",
        HumanRequest::Knowledge => "knowledge",
        HumanRequest::AcceptKnowledge { .. } => "accept_knowledge",
        HumanRequest::RejectKnowledge { .. } => "reject_knowledge",
        HumanRequest::RevertKnowledge { .. } => "revert_knowledge",
        HumanRequest::Replay { .. } => "replay",
        HumanRequest::Replays { .. } => "replays",
        HumanRequest::ChatReplay { .. } => "chat_replay",
        HumanRequest::ReplayRuns { .. } => "replay_runs",
        HumanRequest::Verify => "verify",
        HumanRequest::Devices => "devices",
        HumanRequest::EnrolDevice { .. } => "enrol_device",
        HumanRequest::RevokeDevice { .. } => "revoke_device",
        HumanRequest::WithdrawApproval { .. } => "withdraw_approval",
        HumanRequest::PairPhone { .. } => "pair_phone",
        HumanRequest::ClaimPhone { .. } => "claim_phone",
        HumanRequest::UnpairPhone { .. } => "unpair_phone",
        HumanRequest::Phones => "phones",
        HumanRequest::Prepare { .. } => "prepare",
        HumanRequest::Signed { .. } => "signed",
        HumanRequest::Say { .. } => "say",
    }
}

/// The day-count scope of a model client (D-56).
pub fn client_scope(client: &str) -> String {
    format!("client:{client}")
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
/// An action event with the image its sandboxed call ran in (D-114), at the
/// schema `version` that carries it; without one, unchanged.
fn with_image(mut event: NewEvent, image: Option<&str>, version: u32) -> NewEvent {
    if let Some(image) = image {
        event.payload["image"] = json!(image);
        event.schema_version = version;
    }
    event
}

fn kernel_event(cause: &Event, event_type: &str, payload: Value) -> NewEvent {
    let mut new =
        NewEvent::new(event_type, cause.scope.clone(), Actor::Kernel, payload).caused_by(cause.id);
    new.goal = cause.goal;
    new
}

/// A role's accepted proposal, caused by its invocation.
/// The ids an entry's `after` names: a plan's item (D-43) or a routing's
/// goal (D-79).
/// How much of each earlier result a routed goal's roles are given, in
/// characters of its JSON text (D-86): the size the learner cuts work at.
const MAX_RESULT_CHARS: usize = 8000;

fn after_of(entry: &Value) -> Vec<&str> {
    entry["after"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// What is wrong with the `after` lists of a plan's items or a routing's
/// goals (D-43, D-79): each names another entry's `id`, and they form no
/// cycle. `noun` names an entry in the messages.
fn order_errors(entries: &[Value], noun: &str) -> Vec<String> {
    let index: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(n, e)| e["id"].as_str().map(|id| (id, n)))
        .collect();
    let label = |n: usize| {
        entries[n]["id"]
            .as_str()
            .map_or_else(|| format!("number {}", n + 1), |id| format!("`{id}`"))
    };
    let mut errors = Vec::new();
    for (n, e) in entries.iter().enumerate() {
        for a in after_of(e) {
            if index.get(a).is_none_or(|&m| m == n) {
                errors.push(format!(
                    "{noun} {} comes after `{a}`, which is not another {noun}",
                    label(n)
                ));
            }
        }
    }
    if !errors.is_empty() {
        return errors;
    }
    // Take entries whose dependencies are done until none is left; if some
    // never become ready, they form a cycle.
    let mut done = vec![false; entries.len()];
    loop {
        let ready: Vec<usize> = (0..entries.len())
            .filter(|&n| !done[n] && after_of(&entries[n]).iter().all(|a| done[index[a]]))
            .collect();
        if ready.is_empty() {
            break;
        }
        for n in ready {
            done[n] = true;
        }
    }
    if done.contains(&false) {
        errors.push(format!("the {noun}s' `after` lists form a cycle"));
    }
    errors
}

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

/// A length of time in whole seconds, for a person: `1 h 5 min`, `4 min
/// 10 s`, `30 s`.
/// Why an escalation that went unanswered ended (D-109): its deadline, in
/// hours, as the owner set it.
pub fn deadline_reason(escalation_s: u64) -> String {
    let hours = escalation_s as f64 / 3600.0;
    let text = if hours.fract() == 0.0 {
        format!("{hours}")
    } else {
        let t = format!("{hours:.4}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    let unit = if escalation_s == 3600 {
        "hour"
    } else {
        "hours"
    };
    format!("no answer from the human within {text} {unit} (D-109)")
}

pub fn duration_text(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s} s"),
        (0, _) if s == 0 => format!("{m} min"),
        (0, _) => format!("{m} min {s} s"),
        (_, 0) => format!("{h} h"),
        _ => format!("{h} h {m} min"),
    }
}

/// A time in milliseconds since the Unix epoch as RFC 3339 UTC, to the
/// second: `2026-11-26T15:04:05Z`.
pub fn utc_text(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// What a pack needs from the installation's registry and skill library,
/// checked when it loads, at start or while the kernel runs: every skill
/// and tool it names exists, every criterion is a class 0 tool, and it
/// gives no tool a class below the declared one (FR-POL-6).
fn admit(registry: &Registry, skills: &Library, pack: &Pack) -> Result<(), String> {
    let name = &pack.name;
    for role in &pack.roles {
        for s in &role.skills {
            if skills.get(s).is_none() {
                return Err(format!(
                    "pack `{name}`: role `{}` may load skill `{s}`, which is not in the library",
                    role.name
                ));
            }
        }
        for t in &role.tools {
            if registry.get(t).is_none() {
                return Err(format!(
                    "pack `{name}`: role `{}` is granted tool `{t}`, which is not registered",
                    role.name
                ));
            }
        }
    }
    for (role, list) in &pack.criteria {
        for c in list {
            match registry.get(&c.tool) {
                Some(t) if t.class == Some(0) => {}
                _ => {
                    return Err(format!(
                        "pack `{name}`: criterion `{}` of `{role}` uses `{}`, which is not a \
                         registered tool declared class 0",
                        c.name, c.tool
                    ));
                }
            }
        }
    }
    for (tool, class) in &pack.tool_classes {
        let Some(t) = registry.get(tool) else {
            return Err(format!(
                "pack `{name}`: tool_classes names `{tool}`, which is not registered"
            ));
        };
        let declared = t.class.unwrap_or(3);
        if *class < declared {
            return Err(format!(
                "pack `{name}`: tool_classes gives `{tool}` class {class}, which would lower its \
                 declared class {declared}; a pack may only raise a class (FR-POL-6)"
            ));
        }
    }
    Ok(())
}

/// Handler programs by (pack, role): the path in the sandbox and a hash of
/// the program.
type Handlers = HashMap<(String, String), (PathBuf, String)>;

/// Install the handler programs of a pack's roles in the agent sandbox
/// (D-39), by pack and role.
fn install_handlers(
    sandbox: &Sandbox,
    options: &KernelOptions,
    pack: &Pack,
) -> Result<Handlers, KernelError> {
    let mut out = HashMap::new();
    for role in &pack.roles {
        if let Some(h) = &role.handler {
            let src = crate::tools::resolve_command(Path::new("."), &options.adapter_dir, h);
            let bytes = std::fs::read(&src).map_err(|e| {
                KernelError::Config(format!(
                    "pack `{}`: handler of `{}`: {}: {e}",
                    pack.name,
                    role.name,
                    src.display()
                ))
            })?;
            let digest = <sha2::Sha256 as sha2::Digest>::digest(&bytes);
            let version: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
            let path = sandbox
                // Named by version, so a replaced pack never overwrites a
                // handler that is still running.
                .install(&format!("{}.{}-{version}", pack.name, role.name), &src)
                .map_err(KernelError::Sandbox)?;
            out.insert((pack.name.clone(), role.name.clone()), (path, version));
        }
    }
    Ok(out)
}

/// A pack's role hooks: each role on the event types it subscribes to, and
/// each checker on the work it checks.
fn hooks_of(pack: &Pack) -> Vec<(String, Hook)> {
    let mut hooks = Vec::new();
    for role in &pack.roles {
        for t in &role.subscribes {
            hooks.push((t.clone(), Hook::Role(role.name.clone())));
        }
        if role.checks.is_some() {
            hooks.push(("work.produced".into(), Hook::Checker(role.name.clone())));
        }
    }
    hooks
}

/// The image of every registered adapter that asks for the tool sandbox,
/// checked against the installation. Nothing here calls the engine: the
/// proof waits for a pack that grants a sandboxed tool (P-26).
fn tool_sandbox_images(
    config: &Config,
    registry: &Registry,
) -> Result<BTreeMap<String, crate::container::Images>, KernelError> {
    let bad = |m: String| KernelError::Config(format!("config: {m}"));
    if let Some(p) = &config.projects
        && (!p.is_absolute() || !p.is_dir())
    {
        return Err(bad(format!(
            "`projects` must be the absolute path of a folder: {}",
            p.display()
        )));
    }
    for (name, p) in &config.project_folders {
        if !valid_project_name(name) {
            return Err(bad(format!(
                "`project_folders`: `{name}` is not a project name: a project is one plain \
                 folder name"
            )));
        }
        if let Some(why) = crate::container::not_a_project_folder(p) {
            return Err(bad(format!(
                "`project_folders`: project `{name}` {why}: {}",
                p.display()
            )));
        }
    }
    if let Some(p) = &config.supplies
        && (!p.is_absolute() || !p.is_dir())
    {
        return Err(bad(format!(
            "`supplies` must be the absolute path of a folder: {}",
            p.display()
        )));
    }
    if config.supplies.is_none()
        && let Some(a) = registry.adapters.values().find(|a| a.supply)
    {
        return Err(bad(format!(
            "adapter `{}` declares `\"supply\": true`, and the configuration names no \
             `supplies` folder: set `supplies` to the absolute path of one (D-83)",
            a.name
        )));
    }
    for name in config.tool_sandbox.keys() {
        if !registry.adapters.get(name).is_some_and(|a| a.sandbox) {
            return Err(bad(format!(
                "`tool_sandbox` names `{name}`, which is not an adapter that asks for the sandbox"
            )));
        }
    }
    let mut images = BTreeMap::new();
    for adapter in registry.adapters.values().filter(|a| a.sandbox) {
        let Some(c) = config.tool_sandbox.get(&adapter.name) else {
            return Err(bad(format!(
                "adapter `{}` asks for the sandbox, and `tool_sandbox` names no image for it",
                adapter.name
            )));
        };
        if let Some(why) = project_images_problem(&adapter.name, &c.projects) {
            return Err(bad(why));
        }
        images.insert(
            adapter.name.clone(),
            crate::container::Images {
                default: c.image.clone(),
                projects: c.projects.clone(),
            },
        );
    }
    Ok(images)
}

/// What is wrong with an adapter's per-project images (D-114), naming the
/// key: a project must be one plain folder name, and its image a name.
fn project_images_problem(adapter: &str, projects: &BTreeMap<String, String>) -> Option<String> {
    projects.iter().find_map(|(project, image)| {
        let key = format!("`tool_sandbox.{adapter}.projects.{project}`");
        if !valid_project_name(project) {
            Some(format!(
                "{key}: `{project}` is not a project name: a project is one plain folder name"
            ))
        } else if image.trim().is_empty() {
            Some(format!("{key}: the image is empty: name an image"))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod project_image_tests {
    use super::project_images_problem;
    use std::collections::BTreeMap;

    fn one(project: &str, image: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(project.to_owned(), image.to_owned())])
    }

    /// D-114: a project name that is not one plain folder name is refused,
    /// naming the key.
    #[test]
    fn a_project_that_is_not_a_folder_name_is_named() {
        for bad in ["a/b", "..", "con", ""] {
            let why = project_images_problem("boxed", &one(bad, "img")).expect(bad);
            assert!(
                why.contains(&format!("`tool_sandbox.boxed.projects.{bad}`")),
                "{why}"
            );
        }
    }

    /// D-114: an empty or blank image is refused, naming the key.
    #[test]
    fn an_empty_image_is_named() {
        for blank in ["", "  "] {
            let why = project_images_problem("boxed", &one("rain", blank)).expect(blank);
            assert!(why.contains("`tool_sandbox.boxed.projects.rain`"), "{why}");
        }
    }

    #[test]
    fn plain_projects_with_images_pass() {
        assert_eq!(
            project_images_problem("boxed", &one("rain", "godot:1")),
            None
        );
        assert_eq!(project_images_problem("boxed", &BTreeMap::new()), None);
    }
}

#[cfg(test)]
mod time_tests {
    use super::{duration_text, utc_text};

    /// D-109: the reason an unanswered escalation ends names its hours.
    #[test]
    fn a_deadline_s_reason_names_its_hours_and_d_109() {
        use super::deadline_reason;
        assert_eq!(
            deadline_reason(14_400),
            "no answer from the human within 4 hours (D-109)"
        );
        assert_eq!(
            deadline_reason(3_600),
            "no answer from the human within 1 hour (D-109)"
        );
        assert_eq!(
            deadline_reason(5_400),
            "no answer from the human within 1.5 hours (D-109)"
        );
        assert_eq!(
            deadline_reason(900),
            "no answer from the human within 0.25 hours (D-109)"
        );
        assert_eq!(
            deadline_reason(3),
            "no answer from the human within 0.0008 hours (D-109)"
        );
    }

    #[test]
    fn times_are_written_in_utc_to_the_second() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(1_795_705_445_000), "2026-11-26T15:04:05Z");
        assert_eq!(utc_text(1_709_251_199_999), "2024-02-29T23:59:59Z");
    }

    #[test]
    fn durations_are_written_for_a_person() {
        assert_eq!(duration_text(0), "0 s");
        assert_eq!(duration_text(30), "30 s");
        assert_eq!(duration_text(240), "4 min");
        assert_eq!(duration_text(250), "4 min 10 s");
        assert_eq!(duration_text(7200), "2 h");
        assert_eq!(duration_text(3900), "1 h 5 min");
    }
}
