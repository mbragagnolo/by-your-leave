//! The model gateway's transport: one model call is one adapter process
//! (D-27). The kernel writes one `AdapterCall` line and reads one
//! `AdapterReply` line. The adapter holds its own credential; the kernel never
//! sees it, and passes the adapter only a minimal environment.
//!
//! Logging, metering and replay of calls live in the kernel, which is the only
//! caller of this module.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::protocol::{AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES};

/// Environment variables an adapter process receives. Nothing else from the
/// kernel's environment is passed on.
const ADAPTER_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "LOCALAPPDATA", "PATH"];

pub fn call(adapter: &Path, call: &AdapterCall) -> AdapterReply {
    let started = Instant::now();
    let fail = |message: String| AdapterReply::Error {
        error: AdapterError {
            kind: "adapter".into(),
            message,
            provider_request: None,
            provider_response: None,
            latency_ms: started.elapsed().as_millis() as u64,
        },
    };

    let mut cmd = Command::new(adapter);
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for k in ADAPTER_ENV {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("cannot start adapter {}: {e}", adapter.display())),
    };
    let line = serde_json::to_string(call).expect("serialize adapter call");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{line}");
    }
    let mut reply = String::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = BufReader::new(stdout.take(MAX_LINE_BYTES as u64)).read_line(&mut reply);
    }
    let _ = child.wait();
    match serde_json::from_str(&reply) {
        Ok(r) => r,
        Err(e) if reply.is_empty() => fail(format!("adapter exited without a reply ({e})")),
        Err(e) => fail(format!("adapter reply is not valid: {e}")),
    }
}
