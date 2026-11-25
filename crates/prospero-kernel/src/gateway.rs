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
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::protocol::tool::{ToolCall, ToolReply};
use crate::protocol::{AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES};

/// Environment variables an adapter process receives. Nothing else from the
/// kernel's environment is passed on.
const ADAPTER_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "LOCALAPPDATA", "PATH"];

/// The kill switch's hold on execution (FR-POL-7). Shared between the
/// dispatcher and the human channel, so that engaging it takes effect at once,
/// even while the dispatcher is waiting on a tool: the flag closes the gate to
/// every later execution, and the running tool process is killed.
#[derive(Debug, Default)]
pub struct KillSwitch {
    engaged: AtomicBool,
    reason: Mutex<Option<String>>,
    running: Mutex<Option<Child>>,
}

impl KillSwitch {
    pub fn engage(&self, reason: &str) {
        self.engaged.store(true, Ordering::SeqCst);
        self.reason
            .lock()
            .unwrap()
            .get_or_insert_with(|| reason.to_owned());
        if let Some(child) = self.running.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }

    pub fn release(&self) {
        self.engaged.store(false, Ordering::SeqCst);
        *self.reason.lock().unwrap() = None;
    }

    pub fn is_engaged(&self) -> bool {
        self.engaged.load(Ordering::SeqCst)
    }

    /// Why it was engaged, while it is.
    pub fn reason(&self) -> Option<String> {
        self.reason.lock().unwrap().clone()
    }
}

/// Run `program`, send `request` as one line, read one reply line.
fn exchange<Req: Serialize, Resp: DeserializeOwned>(
    program: &Path,
    request: &Req,
    kill: Option<&KillSwitch>,
) -> Result<Resp, String> {
    let mut cmd = Command::new(program);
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
    let mut own = Some(child);
    if let Some(k) = kill {
        *k.running.lock().unwrap() = own.take();
        // Engaged between the check before this call and now: stop at once.
        if k.is_engaged()
            && let Some(c) = k.running.lock().unwrap().as_mut()
        {
            let _ = c.kill();
        }
    }

    let line = serde_json::to_string(request).expect("serialize request");
    if let Some(mut stdin) = stdin {
        let _ = writeln!(stdin, "{line}");
    }
    let mut reply = String::new();
    if let Some(stdout) = stdout {
        let _ = BufReader::new(stdout.take(MAX_LINE_BYTES as u64)).read_line(&mut reply);
    }
    let child = match kill {
        Some(k) => k.running.lock().unwrap().take(),
        None => own,
    };
    if let Some(mut child) = child {
        let _ = child.wait();
    }
    match serde_json::from_str(&reply) {
        // A tool that replied finished its work, even if the switch was
        // engaged just after: the log must say what happened.
        Ok(r) => Ok(r),
        Err(_) if kill.is_some_and(KillSwitch::is_engaged) => {
            Err("stopped by the kill switch before it finished".into())
        }
        Err(e) if reply.is_empty() => Err(format!("adapter exited without a reply ({e})")),
        Err(e) => Err(format!("adapter reply is not valid: {e}")),
    }
}

pub fn call(adapter: &Path, call: &AdapterCall) -> AdapterReply {
    let started = Instant::now();
    exchange(adapter, call, None).unwrap_or_else(|message| AdapterReply::Error {
        error: AdapterError {
            kind: "adapter".into(),
            message,
            provider_request: None,
            provider_response: None,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    })
}

/// One request to a tool adapter. With `kill`, the process can be stopped by
/// the kill switch while it runs.
pub fn call_tool(adapter: &Path, call: &ToolCall, kill: Option<&KillSwitch>) -> ToolReply {
    exchange(adapter, call, kill).unwrap_or_else(|message| ToolReply::Error { message })
}
