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

use crate::log::EventId;
use crate::protocol::tool::{ToolCall, ToolReply};
use crate::protocol::{AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES};
use crate::sandbox::ProcessKiller;
use crate::tools::AdapterDecl;

/// Environment variables an adapter process receives. Nothing else from the
/// kernel's environment is passed on.
const ADAPTER_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "LOCALAPPDATA", "PATH"];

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
}

impl Proc {
    fn kill(&mut self) {
        match self {
            Proc::Child(c) => {
                let _ = c.kill();
            }
            Proc::Agent(k) => k.kill(),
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
    running: Mutex<Vec<Entry>>,
    next: AtomicU64,
    timed_out: Mutex<HashSet<EventId>>,
}

impl Supervisor {
    /// Engage the kill switch: no action executes from now on, and every
    /// running tool is stopped.
    pub fn engage(&self, reason: &str) {
        self.engaged.store(true, Ordering::SeqCst);
        self.reason
            .lock()
            .unwrap()
            .get_or_insert_with(|| reason.to_owned());
        for e in self.running.lock().unwrap().iter_mut() {
            if e.kind == Kind::Tool {
                e.proc.kill();
            }
        }
    }

    pub fn release(&self) {
        self.engaged.store(false, Ordering::SeqCst);
        *self.reason.lock().unwrap() = None;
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
/// runs, the process can be stopped through `watch`.
fn exchange<Req: Serialize, Resp: DeserializeOwned>(
    program: &Path,
    start: (&[String], Option<&Path>),
    request: &Req,
    watch: (&Supervisor, Option<EventId>, Kind),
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
/// the kill switch stops it.
pub fn call_tool(
    adapter: &AdapterDecl,
    call: &ToolCall,
    supervisor: &Supervisor,
    tag: EventId,
) -> ToolReply {
    let kind = if call.op == "classify" {
        Kind::Classify
    } else {
        Kind::Tool
    };
    let start = (adapter.args.as_slice(), Some(adapter.dir.as_path()));
    exchange(&adapter.command, start, call, (supervisor, Some(tag), kind))
        .unwrap_or_else(|message| ToolReply::Error { message })
}
