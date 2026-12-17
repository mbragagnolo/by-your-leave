//! The gateways' transport: one model call or one tool request is one adapter
//! process (D-27, P-10). The kernel writes one request line and reads one
//! reply line. The adapter holds its own credential; the kernel never sees it,
//! and passes the adapter only a minimal environment.
//!
//! Logging, metering, classification and policy live in the kernel, which is
//! the only caller of this module. No other kernel code starts a process
//! (invariant 6; a test scans for it).

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::container::{CallRecord, HostVersioning, ToolSandbox};
use crate::log::EventId;
use crate::protocol::tool::{ToolCall, ToolReply};
use crate::protocol::{AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES};
use crate::sandbox::ProcessKiller;
use crate::tools::AdapterDecl;

/// Environment variables an adapter process receives. Nothing else from the
/// kernel's environment is passed on.
const ADAPTER_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "LOCALAPPDATA", "PATH"];

/// What the kernel's own helpers (the container engine and the version tool, D-44) need beyond that to find
/// the user's settings for them. They run as the user, outside any sandbox;
/// none of it reaches a container.
const HELPER_ENV: [&str; 10] = [
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "ProgramData",
    "ProgramFiles",
    "PATHEXT",
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
];

/// What kind of process a running one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Model,
    /// A tool adapter asked to classify: it only reads.
    Classify,
    /// A tool adapter executing an action.
    Tool,
}

enum Proc {
    Child(Child),
    Agent(ProcessKiller),
    /// A program the kernel runs to its end; with a docker program and a
    /// container name, the client of that container (D-44).
    Container(Child, Option<(std::path::PathBuf, String)>),
}

impl Proc {
    fn kill(&mut self) {
        match self {
            Proc::Child(c) => {
                let _ = c.kill();
            }
            Proc::Agent(k) => k.kill(),
            Proc::Container(c, named) => {
                let _ = c.kill();
                // A killed client leaves its container running: stop it.
                if let Some((docker, name)) = named {
                    let _ = Command::new(docker)
                        .args(["kill", name.as_str()])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                }
            }
        }
    }
}

struct Entry {
    id: u64,
    /// The `role.invoked` or `action.proposed` event the process works for.
    tag: Option<EventId>,
    kind: Kind,
    proc: Proc,
}

/// Every process the kernel is waiting on, so that it can be stopped from
/// another thread: by the kill switch (FR-POL-7), which stops tools, and by
/// the clock (FR-DSP-3), which stops the processes of a timed-out invocation
/// or action. The dispatcher may be blocked on any of them meanwhile.
#[derive(Default)]
pub struct Supervisor {
    engaged: AtomicBool,
    reason: Mutex<Option<String>>,
    /// The model client that engaged it, if one did (D-57).
    by_client: Mutex<Option<String>>,
    running: Mutex<Vec<Entry>>,
    next: AtomicU64,
    timed_out: Mutex<HashSet<EventId>>,
}

impl Supervisor {
    /// Engage the kill switch: no action executes from now on, and every
    /// running tool is stopped.
    pub fn engage(&self, reason: &str) {
        self.engage_by(reason, None);
    }

    /// Engage it, as the human (`None`) or as a model client.
    pub fn engage_by(&self, reason: &str, client: Option<&str>) {
        self.engaged.store(true, Ordering::SeqCst);
        let mut first = self.reason.lock().unwrap();
        if first.is_none() {
            *first = Some(reason.to_owned());
            *self.by_client.lock().unwrap() = client.map(str::to_owned);
        }
        drop(first);
        for e in self.running.lock().unwrap().iter_mut() {
            if e.kind == Kind::Tool {
                e.proc.kill();
            }
        }
    }

    pub fn release(&self) {
        self.engaged.store(false, Ordering::SeqCst);
        *self.reason.lock().unwrap() = None;
        *self.by_client.lock().unwrap() = None;
    }

    /// The model client that engaged it, while it is engaged by one.
    pub fn engaged_by_client(&self) -> Option<String> {
        self.by_client.lock().unwrap().clone()
    }

    pub fn is_engaged(&self) -> bool {
        self.engaged.load(Ordering::SeqCst)
    }

    /// Why the kill switch was engaged, while it is.
    pub fn reason(&self) -> Option<String> {
        self.reason.lock().unwrap().clone()
    }

    /// The deadline for `tag` has passed: stop every process working for it.
    pub fn interrupt(&self, tag: EventId) {
        self.timed_out.lock().unwrap().insert(tag);
        for e in self.running.lock().unwrap().iter_mut() {
            if e.tag == Some(tag) {
                e.proc.kill();
            }
        }
    }

    /// Whether `tag` was stopped by its deadline.
    pub fn timed_out(&self, tag: EventId) -> bool {
        self.timed_out.lock().unwrap().contains(&tag)
    }

    fn should_stop(&self, tag: Option<EventId>, kind: Kind) -> bool {
        (kind == Kind::Tool && self.is_engaged()) || tag.is_some_and(|t| self.timed_out(t))
    }

    fn register(&self, tag: Option<EventId>, kind: Kind, mut proc: Proc) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut running = self.running.lock().unwrap();
        // Stopped before it was registered: stop it now.
        if self.should_stop(tag, kind) {
            proc.kill();
        }
        running.push(Entry {
            id,
            tag,
            kind,
            proc,
        });
        id
    }

    fn unregister(&self, id: u64) -> Option<Proc> {
        let mut running = self.running.lock().unwrap();
        let i = running.iter().position(|e| e.id == id)?;
        Some(running.swap_remove(i).proc)
    }

    /// Watch a sandboxed agent process until the returned guard is dropped.
    pub fn watch_agent(
        self: &Arc<Self>,
        tag: EventId,
        killer: Option<ProcessKiller>,
    ) -> AgentGuard {
        AgentGuard {
            supervisor: self.clone(),
            id: killer.map(|k| self.register(Some(tag), Kind::Agent, Proc::Agent(k))),
        }
    }

    /// Stop every process the kernel is waiting on: the kernel is stopping.
    pub fn stop_all(&self) {
        for e in self.running.lock().unwrap().iter_mut() {
            e.proc.kill();
        }
    }

    /// Why a process of this tag and kind was stopped, if it was.
    fn stop_reason(&self, tag: Option<EventId>, kind: Kind) -> Option<&'static str> {
        if tag.is_some_and(|t| self.timed_out(t)) {
            Some("timed out: the deadline passed before it finished")
        } else if kind == Kind::Tool && self.is_engaged() {
            Some("stopped by the kill switch before it finished")
        } else {
            None
        }
    }
}

/// Keeps an agent process under watch while it lives.
pub struct AgentGuard {
    supervisor: Arc<Supervisor>,
    id: Option<u64>,
}

impl Drop for AgentGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.supervisor.unregister(id);
        }
    }
}

/// Run `program`, send `request` as one line, read one reply line. While it
/// runs, the process can be stopped through `watch`. `env` is added to the
/// kernel's minimal adapter environment.
fn exchange<Req: Serialize, Resp: DeserializeOwned>(
    program: &Path,
    start: (&[String], Option<&Path>),
    request: &Req,
    watch: (&Supervisor, Option<EventId>, Kind),
    env: &[(&str, &str)],
) -> Result<Resp, String> {
    let (supervisor, tag, kind) = watch;
    let (args, dir) = start;
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for k in ADAPTER_ENV {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    cmd.envs(env.iter().copied());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start adapter {}: {e}", program.display()))?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let id = supervisor.register(tag, kind, Proc::Child(child));

    let line = serde_json::to_string(request).expect("serialize request");
    if let Some(mut stdin) = stdin {
        let _ = writeln!(stdin, "{line}");
    }
    let mut reply = String::new();
    if let Some(stdout) = stdout {
        let _ = BufReader::new(stdout.take(MAX_LINE_BYTES as u64)).read_line(&mut reply);
    }
    if let Some(Proc::Child(mut child)) = supervisor.unregister(id) {
        let _ = child.wait();
    }
    match serde_json::from_str(&reply) {
        // A process that replied finished its work, even if it was stopped
        // just after: the log must say what happened.
        Ok(r) => Ok(r),
        Err(e) => match supervisor.stop_reason(tag, kind) {
            Some(reason) => Err(reason.into()),
            None if reply.is_empty() => Err(format!("adapter exited without a reply ({e})")),
            None => Err(format!("adapter reply is not valid: {e}")),
        },
    }
}

/// One model call, for the invocation `tag`.
pub fn call(
    adapter: &Path,
    call: &AdapterCall,
    supervisor: &Supervisor,
    tag: EventId,
) -> AdapterReply {
    let started = Instant::now();
    exchange(
        adapter,
        (&[], None),
        call,
        (supervisor, Some(tag), Kind::Model),
        &[],
    )
    .unwrap_or_else(|message| AdapterReply::Error {
        error: AdapterError {
            kind: "adapter".into(),
            message,
            provider_request: None,
            provider_response: None,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    })
}

/// One request to a tool adapter, for `tag`. The adapter is started as its
/// command and arguments, in the folder of its declaration, so a script it
/// names by a relative path is found. Every operation but `classify` acts, so
/// the kill switch stops it. An adapter whose declaration asks for the
/// sandbox runs in a Linux container instead (D-44, `container.rs`); the
/// project syncs that made, and the image it ran in, come back with the
/// reply, for the kernel to log.
/// An adapter on the host gets `versioning`'s variables in its environment,
/// so whatever it commits is by the installation (D-74), and what it runs on
/// a project starts nothing the project configures (D-76); the sandbox sets
/// the identity in its containers.
pub fn call_tool(
    adapter: &AdapterDecl,
    call: &ToolCall,
    supervisor: &Supervisor,
    tag: EventId,
    sandbox: Option<&ToolSandbox>,
    versioning: &HostVersioning,
) -> (ToolReply, CallRecord) {
    let kind = if call.op == "classify" {
        Kind::Classify
    } else {
        Kind::Tool
    };
    let mut record = CallRecord::default();
    let result = match sandbox {
        Some(sb) if adapter.sandbox => {
            sb.call(adapter, call, (supervisor, Some(tag), kind), &mut record)
        }
        _ if adapter.sandbox => Err(format!(
            "adapter `{}` asks for the sandbox, which is not prepared",
            adapter.name
        )),
        _ => {
            let start = (adapter.args.as_slice(), Some(adapter.dir.as_path()));
            let watch = (supervisor, Some(tag), kind);
            let env = versioning.env();
            let env: Vec<(&str, &str)> =
                env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            exchange(&adapter.command, start, call, watch, &env)
        }
    };
    (
        result.unwrap_or_else(|message| ToolReply::Error { message }),
        record,
    )
}

/// Who may stop a helper process, and for what: the supervisor, the tag of
/// the work it serves, and its kind. `None`: nothing waits on it (start-up).
pub type Watch<'a> = Option<(&'a Supervisor, Option<EventId>, Kind)>;

/// What a finished program printed.
pub struct Ran {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Run a program to its end, with `input` on its stdin, and collect what it
/// prints (at most `MAX_LINE_BYTES` of each stream). It gets the kernel's
/// minimal adapter environment. While it runs it can be stopped through
/// `watch`; if it is the client of a container named `container`, stopping
/// it stops the container too, which a killed client alone would not.
/// The tool sandbox's transport (D-44) starts every process through this.
pub fn run_program(
    program: &Path,
    args: &[String],
    input: Option<&str>,
    watch: Watch,
    container: Option<&str>,
    env: &[(String, String)],
) -> Result<Ran, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for k in ADAPTER_ENV.iter().chain(&HELPER_ENV) {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    let child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
    let mut owned = Some(child);
    let child = owned.as_mut().expect("just set");
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let id = watch.map(|(supervisor, tag, kind)| {
        let named = container.map(|n| (program.to_owned(), n.to_owned()));
        let proc = Proc::Container(owned.take().expect("just set"), named);
        (supervisor, supervisor.register(tag, kind, proc), tag, kind)
    });
    if let (Some(mut stdin), Some(text)) = (stdin, input) {
        let _ = writeln!(stdin, "{text}");
    }
    // Read both streams at once, so a full pipe never blocks the program.
    let err_reader = stderr.map(|e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = e.take(MAX_LINE_BYTES as u64).read_to_string(&mut s);
            s
        })
    });
    let mut out = String::new();
    if let Some(o) = stdout {
        let _ = o.take(MAX_LINE_BYTES as u64).read_to_string(&mut out);
    }
    let err = err_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let mut status = None;
    let mut stopped = None;
    if let Some((supervisor, id, tag, kind)) = id {
        if let Some(Proc::Container(mut child, _)) = supervisor.unregister(id) {
            status = child.wait().ok();
        }
        stopped = supervisor.stop_reason(tag, kind);
    } else if let Some(mut child) = owned {
        status = child.wait().ok();
    }
    let success = status.is_some_and(|s| s.success());
    // A program that finished its work did it, even if it was stopped just
    // after: the log must say what happened.
    if let (false, Some(reason)) = (success, stopped) {
        // Report it stopped only once its container is gone.
        if let Some(name) = container {
            let _ = Command::new(program)
                .args(["rm", "-f", name])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        return Err(reason.into());
    }
    Ok(Ran {
        success,
        stdout: out,
        stderr: err,
    })
}
