//! Functional tests for issue #122: the `byleave-model-vibe` helper launch and
//! sanitized mapping (part 4 of #117) — a fresh helper process per call, the
//! isolated launch environment, the helper failure modes, the timeout and
//! kill/wait, the grandchild decision, and the UtilityReply → ModelResponse /
//! AdapterError mapping. Written from the brief alone, before the build;
//! updated 2026-12-22 for the refined brief (the named `max_tokens` bound,
//! `total_tokens` as sanitized evidence only, the confirmed inner wire format,
//! and the binding #120 mapping table inlined in the body).
//!
//! Like the issue121 tests (B-13: "the kernel's tests build the other binaries
//! through cargo before using them"), these build `byleave-model-vibe` through
//! cargo and drive the real binary as the kernel does — one `AdapterCall` JSON
//! line on stdin, one `AdapterReply` JSON line on stdout.
//!
//! The helper itself is replaced by a stand-in: `settings.python` points at a
//! small Rust program this file compiles once with `rustc` (std only, no
//! Python, no network, NO-SPEND). The stand-in reads the one call line the
//! adapter writes, records it and its environment to files, and answers
//! according to a marker the test rides in the system prompt
//! (`@122:mode;tag=…;k=v…`). That proves process/supervision behavior and the
//! outer mapping with zero HTTP requests and no real Python, per the brief's
//! build notes ("one proves process/supervision behavior").
//!
//! The inner wire format the stand-in speaks is the one the brief's "Inner
//! wire format (adapter ↔ helper)" section confirms (refined 2026-12-22;
//! first settled as [default]s in the 2026-12-21 changelog comment on issue
//! #122): one JSON call line `{"system": …, "messages": [{"role":
//! "user"|"assistant", "content": …}]}` in, one JSON reply line out — success
//! `{"text": …, "finish_reason": "stop"|"length"|"content_filter", "usage":
//! {"input_tokens": n, "output_tokens": n, "total_tokens": n,
//! "cache_read_tokens": n, "cache_write_tokens": n, "reasoning_tokens": n}}`,
//! failure `{"error": {"http_status": n|null, "provider_error": s|null,
//! "message": s}}`, with the brief's error mapping done by the Rust adapter.
//! Helper/protocol failures (noise, missing, multiple, malformed, crash,
//! timeout, over-long reply) are bounded `bad_response` [default]. When the
//! kernel kills the adapter, the helper tree dies with it (Windows job
//! object, kill-on-close) [default].
//!
//! Every launch test needs the fixed `byleave/vibe` credential entry (the
//! adapter reads it before launching), so they run on Windows only (D-26) and
//! under one lock: obviously fake keys, refuse to run when a real entry
//! exists, RAII delete — the issue121 credential convention.
//!
//! Run alone: `cargo test -p by-your-leave --test issue122_vibe_helper`

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Message, ModelRequest, PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::collections::HashMap;

/// The fixed credential target of this adapter (#121).
#[cfg(windows)]
const CREDENTIAL: &str = "byleave/vibe";

/// The obviously fake key these tests store and then hunt for in every
/// payload: a secret canary. Never a real credential.
#[cfg(windows)]
const CANARY: &str = "sk-fake-issue122-canary-9f27c4d0";

/// How long a call may take before the test kills the adapter: the brief
/// requires bounded replies, so a hang is a failure.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Tests that run the adapter share the one fixed credential entry, so they
/// run one at a time.
static ENTRY: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Building and driving the real binary, as the kernel does (B-13).
// ---------------------------------------------------------------------------

fn adapter_exe() -> PathBuf {
    static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match EXE.get_or_init(build_adapter) {
        Ok(p) => p.clone(),
        Err(e) => panic!("{e}"),
    }
}

fn build_adapter() -> Result<PathBuf, String> {
    let out = Command::new(env!("CARGO"))
        .args([
            "build",
            "-p",
            "by-your-leave-model-vibe",
            "--message-format=json",
        ])
        .output()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "could not build byleave-model-vibe: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["reason"] == "compiler-artifact"
            && v["target"]["name"] == "byleave-model-vibe"
            && let Some(exe) = v["executable"].as_str()
        {
            return Ok(PathBuf::from(exe));
        }
    }
    Err("cargo built no byleave-model-vibe executable".into())
}

struct Output {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_adapter(args: &[&str], input: &[u8], timeout: Duration) -> Output {
    run_adapter_env(args, input, timeout, &[])
}

/// Run `byleave-model-vibe` with `args`, `input` on stdin and `envs` added to
/// its own ambient environment, killing it if it gives no reply within
/// `timeout`.
fn run_adapter_env(
    args: &[&str],
    input: &[u8],
    timeout: Duration,
    envs: &[(&str, &str)],
) -> Output {
    let input = input.to_vec();
    let mut command = Command::new(adapter_exe());
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        command.env(k, v);
    }
    let mut child = command.spawn().expect("spawn byleave-model-vibe");
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(s) = child.try_wait().expect("try_wait") {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = writer.join();
            panic!("byleave-model-vibe gave no reply within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = writer.join();
    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .stdout
        .take()
        .expect("piped")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    child
        .stderr
        .take()
        .expect("piped")
        .read_to_string(&mut stderr)
        .expect("read stderr");
    Output {
        status,
        stdout,
        stderr,
    }
}

/// The single `AdapterReply` line the brief requires on stdout, and nothing
/// else.
fn one_reply(out: &Output) -> AdapterReply {
    let text = out.stdout.trim_end_matches(['\r', '\n', ' ']);
    assert!(
        !text.is_empty(),
        "no reply on stdout; stderr: {:?}",
        out.stderr
    );
    assert_eq!(
        text.lines().count(),
        1,
        "expected exactly one AdapterReply line on stdout, got: {:?}",
        out.stdout
    );
    serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("stdout is not one AdapterReply JSON line: {e}; got: {text:?}"))
}

fn expect_error(reply: AdapterReply) -> AdapterError {
    match reply {
        AdapterReply::Error { error } => error,
        AdapterReply::Ok { .. } => panic!("expected an error reply, got Ok: {reply:?}"),
    }
}

// ---------------------------------------------------------------------------
// The call, as the kernel writes it.
// ---------------------------------------------------------------------------

fn call_line(
    system: &str,
    messages: &[(&str, &str)],
    settings: Value,
    output_schema: Option<Value>,
) -> Vec<u8> {
    let messages = messages
        .iter()
        .map(|(role, content)| Message {
            role: match *role {
                "assistant" => Speaker::Assistant,
                _ => Speaker::User,
            },
            content: (*content).to_string(),
            breaks: vec![],
        })
        .collect();
    let call = AdapterCall {
        protocol: PROTOCOL_VERSION,
        settings,
        request: ModelRequest {
            system: system.to_string(),
            messages,
            output_schema,
        },
    };
    format!(
        "{}\n",
        serde_json::to_string(&call).expect("serialize the call")
    )
    .into_bytes()
}

/// The brief's documented initial settings [default] (#121), with the
/// stand-in as the pinned interpreter and a short timeout so a call that
/// wrongly waits cannot hang the test.
fn valid_settings(python: &str, timeout_s: u64) -> Value {
    json!({
        "model": "mistral-large-4-0",
        "max_tokens": 4096,
        "python": python,
        "timeout_s": timeout_s
    })
}

// ---------------------------------------------------------------------------
// The stand-in helper: compiled once with rustc, no Python, no network.
// ---------------------------------------------------------------------------

/// The stand-in's source. `@DIR@` is replaced with the output directory at
/// compile time. It reads the one call line, records it and its environment,
/// and answers per the `@122:mode;tag=…;k=v…` marker in the call line.
#[cfg(windows)]
const STANDIN_SRC: &str = r##"
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

const DIR: &str = "@DIR@";

fn record(tag: &str, name: &str) -> PathBuf {
    PathBuf::from(DIR).join(format!("{name}.{tag}"))
}

fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

fn get<'a>(params: &'a HashMap<String, String>, k: &str, d: &'a str) -> &'a str {
    params.get(k).map(|s| s.as_str()).unwrap_or(d)
}

fn success(params: &HashMap<String, String>) -> String {
    format!(
        "{{\"text\":\"{}\",\"finish_reason\":\"{}\",\"usage\":{{\"input_tokens\":{},\"output_tokens\":{},\"total_tokens\":{},\"cache_read_tokens\":{},\"cache_write_tokens\":{},\"reasoning_tokens\":{}}}}}",
        esc(get(params, "text", "stand-in reply")),
        esc(get(params, "fin", "stop")),
        get(params, "in", "1"),
        get(params, "out", "1"),
        get(params, "tot", "2"),
        get(params, "cr", "0"),
        get(params, "cw", "0"),
        get(params, "rs", "0"),
    )
}

fn failure(params: &HashMap<String, String>) -> String {
    let status = params.get("status").cloned().unwrap_or_else(|| "null".into());
    let perr = match params.get("perr") {
        Some(s) => format!("\"{}\"", esc(s)),
        None => "null".into(),
    };
    let msg = esc(params.get("msg").map(|s| s.as_str()).unwrap_or("stand-in failure"));
    format!("{{\"error\":{{\"http_status\":{status},\"provider_error\":{perr},\"message\":\"{msg}\"}}}}")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("kid") {
        let tag = args.get(2).cloned().unwrap_or_default();
        let _ = std::fs::write(record(&tag, "kidstarted"), b"");
        std::thread::sleep(std::time::Duration::from_secs(8));
        let _ = std::fs::write(record(&tag, "kidfinished"), b"");
        return;
    }
    // Read one call line, bounded so a silent adapter cannot hang the stand-in.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .unwrap_or_default();
    let marker = line
        .find("@122:")
        .map(|i| {
            let rest = &line[i + 5..];
            let end = rest.find('"').unwrap_or(rest.len());
            rest[..end].to_string()
        })
        .unwrap_or_default();
    let mut parts = marker.split(';');
    let mode = parts.next().unwrap_or("").to_string();
    let mut params = HashMap::new();
    for p in parts {
        if let Some((k, v)) = p.split_once('=') {
            params.insert(k.to_string(), v.to_string());
        }
    }
    let tag = params.get("tag").cloned().unwrap_or_else(|| "notag".into());
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(record(&tag, "launches"))
    {
        let _ = writeln!(log, "{}", std::process::id());
    }
    let _ = std::fs::write(record(&tag, "call"), line.as_bytes());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match mode.as_str() {
        "err" => {
            let _ = writeln!(out, "{}", failure(&params));
        }
        "errleak" => {
            let mut p = params.clone();
            let key = std::env::var("BYLEAVE_VIBE_API_KEY").unwrap_or_default();
            p.insert("msg".into(), format!("provider echoed {key}"));
            let _ = writeln!(out, "{}", failure(&p));
        }
        "envdump" => {
            let mut vars: Vec<(String, String)> = std::env::vars().collect();
            vars.sort();
            let text = vars
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("\n");
            let _ = std::fs::write(record(&tag, "env"), text);
            let _ = writeln!(out, "{}", success(&params));
        }
        "noise" => {
            let _ = writeln!(out, "stand-in noise before the reply");
            let _ = writeln!(out, "{}", success(&params));
            let _ = writeln!(out, "stand-in noise after the reply");
        }
        "silent" => {}
        "multi" => {
            let _ = writeln!(out, "{}", success(&params));
            let _ = writeln!(out, "{}", success(&params));
        }
        "garbage" => {
            let _ = writeln!(out, "this is not json");
        }
        "crash" => {
            std::process::exit(3);
        }
        "sleep" => {
            let ms = params
                .get("ms")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(5000);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            let _ = std::fs::write(record(&tag, "slept"), b"");
            let _ = writeln!(out, "{}", success(&params));
        }
        "big" => {
            let pad = "x".repeat(9 * 1024 * 1024);
            let _ = writeln!(
                out,
                "{{\"text\":\"{pad}\",\"finish_reason\":\"stop\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}}"
            );
        }
        "grandchild" => {
            let exe = std::env::current_exe().expect("current exe");
            let _ = std::process::Command::new(exe).arg("kid").arg(&tag).spawn();
            std::thread::sleep(std::time::Duration::from_secs(10));
            let _ = writeln!(out, "{}", success(&params));
        }
        _ => {
            let _ = writeln!(out, "{}", success(&params));
        }
    }
}
"##;

/// The directory the stand-in writes its records to; kept for the whole
/// process so every test can read its own tagged files.
#[cfg(windows)]
fn standin_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().to_path_buf();
        std::mem::forget(dir);
        path
    })
}

/// The compiled stand-in "pinned interpreter".
#[cfg(windows)]
fn standin_exe() -> PathBuf {
    static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match EXE.get_or_init(build_standin) {
        Ok(p) => p.clone(),
        Err(e) => panic!("{e}"),
    }
}

#[cfg(windows)]
fn build_standin() -> Result<PathBuf, String> {
    let dir = standin_dir();
    let src = dir.join("standin122.rs");
    let exe = dir.join("standin122.exe");
    let escaped = dir.display().to_string().replace('\\', "\\\\");
    std::fs::write(&src, STANDIN_SRC.replace("@DIR@", &escaped))
        .map_err(|e| format!("could not write the stand-in source: {e}"))?;
    let cargo = Path::new(env!("CARGO"));
    let sibling = cargo.parent().map(|p| p.join("rustc.exe"));
    let rustc = sibling
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rustc"));
    let out = Command::new(rustc)
        .arg("--edition")
        .arg("2024")
        .arg("--crate-name")
        .arg("standin122")
        .arg("-o")
        .arg(&exe)
        .arg(&src)
        .output()
        .map_err(|e| format!("could not run rustc: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "could not compile the stand-in helper: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(exe)
}

/// The system prompt carrying the stand-in marker: `@122:mode;tag=…;k=v…`.
#[cfg(windows)]
fn marked_system(tag: &str, mode: &str, params: &[(&str, &str)]) -> String {
    let mut marker = format!("@122:{mode};tag={tag}");
    for (k, v) in params {
        marker.push_str(&format!(";{k}={v}"));
    }
    format!("Issue122 stand-in marker {marker}")
}

/// One call against the stand-in helper, with the credential stored.
#[cfg(windows)]
fn standin_call(tag: &str, mode: &str, params: &[(&str, &str)], timeout_s: u64) -> Output {
    let system = marked_system(tag, mode, params);
    let settings = valid_settings(&standin_exe().display().to_string(), timeout_s);
    let input = call_line(&system, &[("user", "List the files.")], settings, None);
    run_adapter(&[], &input, TIMEOUT)
}

#[cfg(windows)]
fn standin_file(tag: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(standin_dir().join(format!("{name}.{tag}"))).ok()
}

#[cfg(windows)]
fn wait_for_file(tag: &str, name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if standin_file(tag, name).is_some() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The pids of the helper processes launched for `tag`, in launch order.
#[cfg(windows)]
fn launch_pids(tag: &str) -> Vec<u32> {
    standin_file(tag, "launches")
        .map(|t| {
            t.lines()
                .filter_map(|l| l.trim().parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The environment the stand-in dumped for `tag`.
#[cfg(windows)]
fn helper_env(tag: &str) -> HashMap<String, String> {
    standin_file(tag, "env")
        .expect("the stand-in dumped its environment")
        .lines()
        .filter_map(|l| {
            l.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The one fixed credential entry, guarded and deleted by RAII. These tests
// never touch a real credential: they refuse to run when one exists.
// ---------------------------------------------------------------------------

struct EntryGuard;

impl EntryGuard {
    fn assert_absent() -> Self {
        #[cfg(windows)]
        if win::read_entry(CREDENTIAL).is_ok() {
            panic!(
                "a `{CREDENTIAL}` entry already exists; these tests never touch a real \
                 credential — remove it, or run where none exists"
            );
        }
        EntryGuard
    }
}

impl Drop for EntryGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        win::delete_entry(CREDENTIAL);
    }
}

#[cfg(windows)]
mod win {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    };
    use windows::core::HSTRING;

    pub fn read_entry(target: &str) -> Result<(u32, u32, Vec<u8>), String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                .to_vec();
            let out = (c.Type.0, c.Persist.0, blob);
            CredFree(cred as *const _);
            Ok(out)
        }
    }

    pub fn delete_entry(target: &str) {
        unsafe {
            let _ = CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None);
        }
    }
}

/// The lock, the entry guard and the stored canary key: what every launch
/// test needs before a call can reach the helper.
#[cfg(windows)]
fn stored() -> (MutexGuard<'static, ()>, EntryGuard) {
    let lock = lock();
    let guard = EntryGuard::assert_absent();
    let out = run_adapter(&["set-key"], format!("{CANARY}\n").as_bytes(), TIMEOUT);
    assert!(out.status.success(), "set-key failed: {}", out.stderr);
    (lock, guard)
}

// ---------------------------------------------------------------------------
// The helper launch: a fresh process per call, one call line in, one reply
// line out, and the bounded failure modes.
// ---------------------------------------------------------------------------

/// Done when: "`python/vibe_helper.py` is embedded with `include_str!` and
/// started as a fresh process for each `AdapterCall`. It reads one call line
/// and writes one reply line". Behavior: "One utility completion is
/// stateless: no saved session, resume, agent loop, prompt cache, plugin,
/// skill, hook, MCP, connector, or subagent" — at the process level: each
/// call starts its own helper, which receives that call's one line.
#[cfg(windows)]
#[test]
fn a_call_launches_exactly_one_fresh_helper_process() {
    let (_lock, _guard) = stored();
    let first = standin_call("fresh", "count", &[], 30);
    let _ = one_reply(&first);
    assert_eq!(
        launch_pids("fresh").len(),
        1,
        "one call starts exactly one helper process"
    );
    let second = standin_call("fresh", "count", &[], 30);
    let _ = one_reply(&second);
    let pids = launch_pids("fresh");
    assert_eq!(
        pids.len(),
        2,
        "each call starts its own helper; nothing is reused between calls"
    );
    assert_ne!(pids[0], pids[1], "a fresh process per call");
    let call = standin_file("fresh", "call").expect("the helper recorded the call line it read");
    assert!(
        call.contains("@122:count;tag=fresh"),
        "the helper received the call line: {call:?}"
    );
}

/// Done when: "stdout noise, missing/multiple/malformed replies, helper
/// crash, and timeout become bounded adapter errors." [default] the kind is
/// `bad_response` (settled on the issue). Noise around a well-formed reply is
/// still noise: the one-line protocol is strict.
#[cfg(windows)]
#[test]
fn helper_stdout_noise_is_a_bounded_bad_response_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("noise", "noise", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "stdout noise, missing/multiple/malformed replies, helper
/// crash, and timeout become bounded adapter errors."
#[cfg(windows)]
#[test]
fn a_missing_helper_reply_is_a_bounded_bad_response_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("missing", "silent", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "stdout noise, missing/multiple/malformed replies, helper
/// crash, and timeout become bounded adapter errors."
#[cfg(windows)]
#[test]
fn multiple_helper_replies_are_a_bounded_bad_response_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("multi", "multi", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "stdout noise, missing/multiple/malformed replies, helper
/// crash, and timeout become bounded adapter errors."
#[cfg(windows)]
#[test]
fn a_malformed_helper_reply_is_a_bounded_bad_response_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("garbage", "garbage", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "stdout noise, missing/multiple/malformed replies, helper
/// crash, and timeout become bounded adapter errors."
#[cfg(windows)]
#[test]
fn a_helper_crash_is_a_bounded_bad_response_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("crash", "crash", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "`LocalRuntimeAdapterConfig` uses … `retry_max_elapsed_time_s=0`,
/// `retry_max_time_with_sleep_s=0`" and "Budget behavior is explicit: …
/// retry is zero" — a failed helper is not launched again.
#[cfg(windows)]
#[test]
fn a_failed_helper_is_not_retried() {
    let (_lock, _guard) = stored();
    let out = standin_call("noretry", "crash", &[], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
    assert_eq!(
        launch_pids("noretry").len(),
        1,
        "retry is zero: exactly one launch, no second attempt"
    );
}

/// Done when: "Rust enforces the helper timeout and kill/wait." The helper
/// overrun is killed at the timeout, not waited out, and the reply is bounded.
#[cfg(windows)]
#[test]
fn a_helper_that_overruns_the_timeout_is_killed_and_bounded() {
    let (_lock, _guard) = stored();
    let started = Instant::now();
    let out = standin_call("slow", "sleep", &[("ms", "8000")], 1);
    let elapsed = started.elapsed();
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
    assert!(
        elapsed < Duration::from_secs(6),
        "the adapter did not enforce the 1s timeout; it waited {elapsed:?}"
    );
    assert_eq!(
        launch_pids("slow").len(),
        1,
        "exactly one helper launch before the timeout"
    );
    assert!(
        !wait_for_file("slow", "slept", Duration::from_secs(10)),
        "the helper ran to completion: it was not killed at the timeout"
    );
}

/// Build notes: "Cover … missing/multiple/malformed helper replies, timeout,
/// grandchild termination, oversized input, and secret canaries." A helper
/// reply line over the protocol's line limit is a bounded error, not a hang.
#[cfg(windows)]
#[test]
fn an_over_long_helper_reply_is_a_bounded_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("big", "big", &[], 10);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response", "{err:?}");
}

/// Done when: "A Windows test proves what happens to the Python grandchild
/// when the kernel kills the Rust adapter; any job-object or child-tree
/// decision is recorded in `DECISIONS.md`." [default] settled on the issue:
/// the helper tree dies with the adapter (a Windows job object with
/// kill-on-close).
#[cfg(windows)]
#[test]
fn killing_the_adapter_kills_the_helper_tree() {
    let (_lock, _guard) = stored();
    let tag = "tree";
    let system = marked_system(tag, "grandchild", &[]);
    let settings = valid_settings(&standin_exe().display().to_string(), 60);
    let input = call_line(&system, &[("user", "List the files.")], settings, None);
    let mut child = Command::new(adapter_exe())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn byleave-model-vibe");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(&input)
        .expect("write the call");
    assert!(
        wait_for_file(tag, "kidstarted", Duration::from_secs(15)),
        "the helper never started its grandchild: no launch happened"
    );
    child.kill().expect("kill the adapter");
    let _ = child.wait();
    assert!(
        !wait_for_file(tag, "kidfinished", Duration::from_secs(14)),
        "the Python grandchild outlived the killed adapter"
    );
}

// ---------------------------------------------------------------------------
// The launch environment.
// ---------------------------------------------------------------------------

/// Done when: "Launch uses `Command::env_clear()` with only required system
/// variables, adapter-owned `HOME`/`USERPROFILE`/`VIBE_HOME`/temp paths, and
/// the dedicated credential variable. Ambient `MISTRAL_API_KEY` and proxy
/// variables are absent." The ambient canaries are set on the adapter's own
/// environment, so their absence in the helper proves the clear.
#[cfg(windows)]
#[test]
fn the_helper_environment_is_cleared_and_adapter_owned() {
    let (_lock, _guard) = stored();
    let tag = "env";
    let system = marked_system(tag, "envdump", &[]);
    let settings = valid_settings(&standin_exe().display().to_string(), 30);
    let input = call_line(&system, &[("user", "List the files.")], settings, None);
    let ambient = [
        ("MISTRAL_API_KEY", "sk-fake-ambient-mistral-key"),
        ("HTTP_PROXY", "http://127.0.0.1:9/"),
        ("HTTPS_PROXY", "http://127.0.0.1:9/"),
        ("ALL_PROXY", "http://127.0.0.1:9/"),
        ("NO_PROXY", "127.0.0.1"),
        ("http_proxy", "http://127.0.0.1:9/"),
        ("BYLEAVE_TEST_AMBIENT_CANARY", "ambient-canary-value"),
        ("VIBE_HOME", "C:\\ambient\\vibe-home-canary"),
    ];
    let out = run_adapter_env(&[], &input, TIMEOUT, &ambient);
    let _ = one_reply(&out);
    let env = helper_env(tag);
    assert_eq!(
        env.get("BYLEAVE_VIBE_API_KEY").map(|s| s.as_str()),
        Some(CANARY),
        "the dedicated credential variable reaches the helper"
    );
    for absent in [
        "MISTRAL_API_KEY",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "BYLEAVE_TEST_AMBIENT_CANARY",
    ] {
        assert!(
            !env.contains_key(absent),
            "ambient {absent} leaked into the helper environment; env_clear failed"
        );
    }
    assert_ne!(
        env.get("VIBE_HOME").map(|s| s.as_str()),
        Some("C:\\ambient\\vibe-home-canary"),
        "the ambient VIBE_HOME leaked into the helper"
    );
    for owned in ["HOME", "USERPROFILE", "VIBE_HOME", "TEMP", "TMP"] {
        let v = env
            .get(owned)
            .unwrap_or_else(|| panic!("the helper environment lacks {owned}"));
        assert!(
            v.to_lowercase().contains("byleave"),
            "adapter-owned {owned} points outside the adapter's root: {v}"
        );
    }
    let user_profile = std::env::var("USERPROFILE").unwrap_or_default();
    assert_ne!(
        env.get("USERPROFILE").map(|s| s.as_str()),
        Some(user_profile.as_str()),
        "the helper got the user's own USERPROFILE"
    );
}

// ---------------------------------------------------------------------------
// The mapping: UtilityReply → ModelResponse, and the error kinds.
// (The inner wire format is the settled [default] named in the file header.)
// ---------------------------------------------------------------------------

/// Done when: "`UtilityReply.text`, `usage`, and `finish_reason` map to
/// `ModelResponse`: text; input/output tokens to the corresponding fields;
/// cache-read/cache-write fields; reasoning tokens as provider evidence;
/// `model_requests=1`; stop and length preserved." (Refined 2026-12-22: the
/// old "input/output/total tokens" read as a total field that does not
/// exist; `total_tokens` is covered by its own test below.)
#[cfg(windows)]
#[test]
fn a_well_formed_helper_reply_maps_to_the_model_response() {
    let (_lock, _guard) = stored();
    let out = standin_call(
        "map",
        "reply",
        &[
            ("text", "Hello from the stand-in"),
            ("fin", "stop"),
            ("in", "11"),
            ("out", "7"),
            ("tot", "18"),
            ("cr", "3"),
            ("cw", "2"),
            ("rs", "5"),
        ],
        30,
    );
    let exchange = match one_reply(&out) {
        AdapterReply::Ok { exchange } => exchange,
        other => panic!("expected an Ok reply, got {other:?}"),
    };
    let r = &exchange.response;
    assert_eq!(r.text, "Hello from the stand-in");
    assert_eq!(r.input_tokens, 11);
    assert_eq!(r.output_tokens, 7);
    assert_eq!(r.cache_read_tokens, 3);
    assert_eq!(r.cache_write_tokens, 2);
    assert_eq!(r.model_requests, Some(1));
    assert_eq!(r.stop_reason, "stop");
    // Reasoning tokens ride as provider evidence, not as a ModelResponse
    // field, and are not added to output tokens: output_tokens stays 7 with
    // reasoning_tokens 5 (mapping table, binding).
    let evidence = format!(
        "{}{}",
        exchange.provider_request, exchange.provider_response
    );
    assert!(
        evidence.contains("\"reasoning_tokens\":5"),
        "reasoning tokens as provider evidence: {evidence}"
    );
    // The sanitized settings evidence names the requested model.
    assert!(
        exchange
            .provider_request
            .to_string()
            .contains("mistral-large-4-0"),
        "settings evidence in provider_request: {}",
        exchange.provider_request
    );
}

/// Done when (refined 2026-12-22): "`usage.total_tokens` has no
/// `ModelResponse` field and the protocol shape does not change, so it is
/// carried as sanitized provider evidence only `[default]`." Mapping table
/// (binding, from #120, inlined in the body): "`usage.total_tokens` →
/// Sanitized provider evidence only — no `ModelResponse` field `[default]`."
#[cfg(windows)]
#[test]
fn usage_total_tokens_is_carried_as_sanitized_provider_evidence_only() {
    let (_lock, _guard) = stored();
    let out = standin_call(
        "tot",
        "reply",
        &[
            ("text", "Hello from the stand-in"),
            ("fin", "stop"),
            ("in", "11"),
            ("out", "7"),
            ("tot", "18"),
        ],
        30,
    );
    let exchange = match one_reply(&out) {
        AdapterReply::Ok { exchange } => exchange,
        other => panic!("expected an Ok reply, got {other:?}"),
    };
    // It lands in the sanitized provider evidence of the successful reply.
    let evidence = format!(
        "{}{}",
        exchange.provider_request, exchange.provider_response
    );
    assert!(
        evidence.contains("\"total_tokens\":18"),
        "usage.total_tokens as sanitized provider evidence: {evidence}"
    );
    // And not as a ModelResponse field: the protocol shape does not change.
    let response = serde_json::to_string(&exchange.response).expect("serialize the response");
    assert!(
        !response.contains("\"total_tokens\""),
        "usage.total_tokens became a ModelResponse field: {response}"
    );
}

/// Done when: "`UtilityReply.text`, `usage`, and `finish_reason` map to
/// `ModelResponse`: … stop and length preserved."
#[cfg(windows)]
#[test]
fn a_length_finish_reason_is_preserved() {
    let (_lock, _guard) = stored();
    let out = standin_call(
        "len",
        "reply",
        &[("text", "cut off"), ("fin", "length")],
        30,
    );
    let exchange = match one_reply(&out) {
        AdapterReply::Ok { exchange } => exchange,
        other => panic!("expected an Ok reply, got {other:?}"),
    };
    assert_eq!(exchange.response.stop_reason, "length");
    assert_eq!(exchange.response.text, "cut off");
}

/// Done when: "`content_filter` returns `AdapterError.kind=\"refusal\"`."
#[cfg(windows)]
#[test]
fn a_content_filter_finish_reason_is_a_refusal() {
    let (_lock, _guard) = stored();
    let out = standin_call("filter", "reply", &[("fin", "content_filter")], 30);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "refusal", "{err:?}");
}

/// Done when: "[default] when provider identity is unavailable:
/// `model_version=settings.model` and sanitized evidence includes
/// `model_version_source=\"requested\"`. It is never labelled
/// provider-reported."
#[cfg(windows)]
#[test]
fn the_requested_model_fallback_is_labelled_in_the_evidence() {
    let (_lock, _guard) = stored();
    let out = standin_call("fallback", "reply", &[("text", "hi"), ("fin", "stop")], 30);
    let exchange = match one_reply(&out) {
        AdapterReply::Ok { exchange } => exchange,
        other => panic!("expected an Ok reply, got {other:?}"),
    };
    assert_eq!(exchange.response.model_version, "mistral-large-4-0");
    let evidence = format!(
        "{}{}",
        exchange.provider_request, exchange.provider_response
    );
    assert!(
        evidence.contains("\"model_version_source\":\"requested\""),
        "the evidence labels the requested fallback: {evidence}"
    );
    let lower = evidence.to_lowercase();
    assert!(
        !lower.contains("provider-reported") && !lower.contains("provider_reported"),
        "the fallback is never labelled provider-reported: {evidence}"
    );
}

/// Done when: "Error mapping is covered: 401/`http_unauthorized` →
/// `credential`."
#[cfg(windows)]
#[test]
fn a_401_from_the_provider_maps_to_a_credential_error() {
    let (_lock, _guard) = stored();
    let out = standin_call("auth", "err", &[("status", "401")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "credential");
    let out = standin_call("auth2", "err", &[("perr", "http_unauthorized")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "credential");
}

/// Done when: "Error mapping is covered: … account-limit 429 with provider
/// evidence → `usage_limit` and no retry."
#[cfg(windows)]
#[test]
fn an_account_limit_429_maps_to_usage_limit_without_retry() {
    let (_lock, _guard) = stored();
    let out = standin_call(
        "limit",
        "err",
        &[("status", "429"), ("perr", "account_limit")],
        30,
    );
    assert_eq!(expect_error(one_reply(&out)).kind, "usage_limit");
    assert_eq!(
        launch_pids("limit").len(),
        1,
        "an account-limit 429 is not retried"
    );
}

/// Done when: "Error mapping is covered: … other 429/500 → `http_status`."
#[cfg(windows)]
#[test]
fn another_429_or_500_maps_to_http_status() {
    let (_lock, _guard) = stored();
    let out = standin_call("http", "err", &[("status", "429")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "http_status");
    let out = standin_call("http2", "err", &[("status", "500")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "http_status");
}

/// Done when: "Error mapping is covered: … connect failure → `transport`."
#[cfg(windows)]
#[test]
fn a_connect_failure_maps_to_transport() {
    let (_lock, _guard) = stored();
    let out = standin_call("conn", "err", &[("perr", "connect")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "transport");
}

/// Done when: "Error mapping is covered: … malformed stream → `bad_response`."
#[cfg(windows)]
#[test]
fn a_malformed_stream_maps_to_bad_response() {
    let (_lock, _guard) = stored();
    let out = standin_call("stream", "err", &[("perr", "malformed_stream")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "bad_response");
}

/// Mapping table (binding, from #120, inlined in the body 2026-12-22):
/// "`cause_type=EmptyProviderResponse` → `bad_response`." [default] the inner
/// error reply signals it as `provider_error` "empty_provider_response" —
/// snake_case, like the confirmed `http_unauthorized`, `account_limit`,
/// `connect` and `malformed_stream`; the brief names no string for this row
/// (flagged for refine on the issue).
#[cfg(windows)]
#[test]
fn an_empty_provider_response_maps_to_bad_response() {
    let (_lock, _guard) = stored();
    let out = standin_call("empty", "err", &[("perr", "empty_provider_response")], 30);
    assert_eq!(expect_error(one_reply(&out)).kind, "bad_response");
}

// ---------------------------------------------------------------------------
// The request mapping and the schema boundary.
// ---------------------------------------------------------------------------

/// Done when: "`AdapterCall.request.system` and `messages` map to explicit
/// `RustSystemMessage`/`RustUserMessage`/`RustAssistantMessage` values
/// without CLI flattening. The provider call receives no tools or tool
/// definitions." Behavior: "No native output-schema field is assumed."
#[cfg(windows)]
#[test]
fn the_system_and_messages_reach_the_helper_with_explicit_roles() {
    let (_lock, _guard) = stored();
    let tag = "msg";
    let system = marked_system(tag, "reply", &[("text", "ok")]);
    let settings = valid_settings(&standin_exe().display().to_string(), 30);
    let input = call_line(
        &system,
        &[
            ("user", "first question"),
            ("assistant", "first answer"),
            ("user", "second question"),
        ],
        settings,
        Some(json!({ "type": "object" })),
    );
    let out = run_adapter(&[], &input, TIMEOUT);
    let _ = one_reply(&out);
    let call = standin_file(tag, "call").expect("the helper recorded the call line it received");
    let v: Value = serde_json::from_str(call.trim()).expect("the call line is one JSON line");
    assert_eq!(
        v["system"].as_str(),
        Some(system.as_str()),
        "the system prompt arrives as its own value, not flattened into a message"
    );
    let messages = v["messages"].as_array().expect("a messages array");
    assert_eq!(messages.len(), 3, "every message arrives");
    let roles: Vec<&str> = messages
        .iter()
        .map(|m| m["role"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        roles,
        ["user", "assistant", "user"],
        "explicit per-message roles, in order"
    );
    assert_eq!(messages[0]["content"].as_str(), Some("first question"));
    assert_eq!(messages[1]["content"].as_str(), Some("first answer"));
    assert_eq!(messages[2]["content"].as_str(), Some("second question"));
    for absent in ["\"tools\"", "\"response_format\"", "\"output_schema\""] {
        assert!(
            !call.contains(absent),
            "no {absent} field reaches the provider call: {call}"
        );
    }
}

/// Behavior: "No native output-schema field is assumed. Schema instructions
/// may be sent, but the kernel validates the final reply." The adapter
/// returns the helper's text even when it does not match the schema.
#[cfg(windows)]
#[test]
fn the_adapter_leaves_output_schema_validation_to_the_kernel() {
    let (_lock, _guard) = stored();
    let tag = "schema";
    let system = marked_system(
        tag,
        "reply",
        &[("text", "not json at all"), ("fin", "stop")],
    );
    let settings = valid_settings(&standin_exe().display().to_string(), 30);
    let input = call_line(
        &system,
        &[("user", "Give a summary.")],
        settings,
        Some(json!({
            "type": "object",
            "properties": { "summary": { "type": "string" } }
        })),
    );
    let out = run_adapter(&[], &input, TIMEOUT);
    match one_reply(&out) {
        AdapterReply::Ok { exchange } => {
            assert_eq!(exchange.response.text, "not json at all")
        }
        other => panic!(
            "the adapter validated the reply against the output schema; the kernel validates it: {other:?}"
        ),
    }
}

// ---------------------------------------------------------------------------
// Sanitization: the credential canary never reaches a payload.
// ---------------------------------------------------------------------------

/// Done when: "`Exchange.provider_request` and `provider_response` contain
/// the sanitized settings/messages/result evidence only. Credential
/// environment, authorization headers, `ProviderCredentialSnapshot.headers`,
/// and secret canaries are absent from every reply, error, and log payload."
#[cfg(windows)]
#[test]
fn the_credential_never_appears_in_a_successful_reply() {
    let (_lock, _guard) = stored();
    // The key must actually reach the helper, or the absence proves nothing.
    let out = standin_call("canary", "envdump", &[], 30);
    let _ = one_reply(&out);
    assert_eq!(
        helper_env("canary")
            .get("BYLEAVE_VIBE_API_KEY")
            .map(|s| s.as_str()),
        Some(CANARY),
        "the dedicated variable reaches the helper"
    );
    let out = standin_call(
        "canary",
        "reply",
        &[("text", "clean reply"), ("fin", "stop")],
        30,
    );
    let text = format!("{}{}", out.stdout, out.stderr);
    assert!(
        !text.contains(CANARY),
        "the canary appears in the adapter's output: {text}"
    );
    let payload = serde_json::to_string(&one_reply(&out)).expect("serialize the reply");
    assert!(
        !payload.contains(CANARY),
        "the canary appears in the reply payload: {payload}"
    );
    assert!(
        !payload.to_lowercase().contains("authorization"),
        "an authorization header enters the payload: {payload}"
    );
}

/// Done when: "… secret canaries are absent from every reply, error, and log
/// payload." [default] settled on the issue: the adapter scrubs the
/// credential value out of helper-provided error messages before they reach
/// the kernel.
#[cfg(windows)]
#[test]
fn the_credential_is_scrubbed_from_helper_error_echoes() {
    let (_lock, _guard) = stored();
    let out = standin_call("leak", "envdump", &[], 30);
    let _ = one_reply(&out);
    assert_eq!(
        helper_env("leak")
            .get("BYLEAVE_VIBE_API_KEY")
            .map(|s| s.as_str()),
        Some(CANARY),
        "the key reaches the helper, or the scrub proves nothing"
    );
    // The stand-in echoes the credential from its own environment into the
    // error message, as a leaky helper would.
    let out = standin_call("leak", "errleak", &[("status", "500")], 30);
    let err = expect_error(one_reply(&out));
    let text = format!(
        "{}{}{}{}{}",
        err.message,
        out.stdout,
        out.stderr,
        serde_json::to_string(&err.provider_request).unwrap_or_default(),
        serde_json::to_string(&err.provider_response).unwrap_or_default(),
    );
    assert!(
        !text.contains(CANARY),
        "the helper echoed the credential and it reached the kernel: {text}"
    );
}

// ---------------------------------------------------------------------------
// The `max_tokens` bound named by the 2026-12-22 refinement.
// ---------------------------------------------------------------------------

/// Done when (refined 2026-12-22): "Rust validates `settings.python` as an
/// absolute pinned interpreter, `model` as nonempty, `max_tokens` as an
/// integer in 1..=262144 `[default]` (the bound #121 left unnamed; above
/// every Mistral context window, so it never binds a legitimate call), and
/// `timeout_s` as positive and bounded (1..=3600 per #121)." The `timeout_s`
/// analog is the issue121 test `a_timeout_s_above_3600_is_a_bounded_settings_error`;
/// what was missing is the upper bound #121 never named — the lower half
/// (required, a positive integer) is already enforced and tested by #121, so
/// only the bound is tested here. The credential is stored so the call would
/// reach the launch, and the stand-in proves no helper starts for a rejected
/// call.
#[cfg(windows)]
#[test]
fn a_max_tokens_above_262144_is_a_bounded_settings_error() {
    let (_lock, _guard) = stored();
    for (tag, max_tokens) in [("mt262145", 262145i64), ("mt2p40", 1i64 << 40)] {
        let mut settings = valid_settings(&standin_exe().display().to_string(), 30);
        settings["max_tokens"] = json!(max_tokens);
        let input = call_line(
            &marked_system(tag, "reply", &[]),
            &[("user", "List the files.")],
            settings,
            None,
        );
        let out = run_adapter(&[], &input, TIMEOUT);
        let err = expect_error(one_reply(&out));
        assert_eq!(err.kind, "settings", "max_tokens {max_tokens}: {err:?}");
        assert_eq!(
            launch_pids(tag).len(),
            0,
            "max_tokens {max_tokens} started a helper; a bounded settings error starts none"
        );
    }
}

// ---------------------------------------------------------------------------
// Off Windows the credential store does not exist (D-26), so no helper can
// start; that guard is met today and must keep passing.
// ---------------------------------------------------------------------------

/// Guard (met today by #121's D-26 behavior): off Windows a well-formed call
/// still fails at the credential store, before anything could launch.
#[cfg(not(windows))]
#[test]
fn on_non_windows_a_call_still_fails_at_the_credential_store() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let settings = valid_settings(&adapter_exe().display().to_string(), 5);
    let input = call_line("Be brief.", &[("user", "List the files.")], settings, None);
    let out = run_adapter(&[], &input, TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "credential", "{err:?}");
    assert!(
        err.message.to_lowercase().contains("windows"),
        "the D-26 unsupported-store error: {err:?}"
    );
}
