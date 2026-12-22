//! Functional tests for issue #124 (part 6 of #117): the no-spend kernel
//! integration test — Done when line 2. Written from the brief alone, before
//! the build.
//!
//! These drive the REAL public surface, as the launcher of this stage named
//! it: the real `byleave` kernel binary (`byleave run --data DIR --config FILE
//! --goal TEXT --pack NAME --until-idle`, the command a user runs) and the
//! real `byleave-model-vibe` binary as the kernel drives it (built through
//! cargo, B-13; one `AdapterCall` line in, one `AdapterReply` line out). The
//! helper is replaced by a stand-in: the binding's `settings.python` points at
//! a small Rust program this file compiles once with `rustc` (std only, no
//! Python, no network, NO-SPEND). The stand-in speaks the confirmed inner wire
//! format (#122), records its launch, argv, call line and environment to
//! files, and answers according to a marker the test rides in the goal text
//! (`@124:mode;tag=…;k=v…`), which reaches the inner call line inside the
//! user message.
//!
//! **NO-SPEND.** Loopback `127.0.0.1` only (the one on-request test), an
//! obviously fake credential only, no external host is ever contacted: the
//! stand-in runs no network at all, and no `provider_url` is configured in the
//! default-run tests (without it no provider is reachable by construction,
//! #123). Never a real key, never `api.mistral.ai`.
//!
//! Every test needs the fixed `byleave/vibe` credential entry (the adapter
//! reads it before launching), so they run on Windows only (D-26) and under
//! one lock: obviously fake keys, refuse to run when a real entry exists,
//! RAII delete — the issue121 credential convention. **This file shares that
//! one fixed entry with the issue121/issue122/issue123 test files: run it
//! sequentially with them, never concurrently** (a concurrent run trips the
//! refuse-if-real guard).
//!
//! The one on-request test (`#[ignore]`, the real pinned helper against a
//! loopback provider through the kernel) names its setup command in its doc,
//! the issue123 marker mechanics; the default run compiles it and skips it.
//!
//! Run alone: `cargo test -p by-your-leave --test issue124_vibe_kernel`
//! On-request: `cargo test -p by-your-leave --test issue124_vibe_kernel -- --ignored`

#![cfg(windows)]

use by_your_leave::log::{Event, EventLog};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The fixed credential target of this adapter (#121).
const CREDENTIAL: &str = "byleave/vibe";

/// The obviously fake key these tests store and then hunt for in every
/// payload: a secret canary. Never a real credential.
const CANARY: &str = "sk-fake-issue124-kernel-canary-9f31c2ab";

/// How long a kernel run may take before the test kills it. Generous: the
/// kernel's startup self-test and a cold helper both take seconds; the brief
/// requires bounded behavior, so a hang is still a failure.
const TIMEOUT: Duration = Duration::from_secs(180);

/// Tests that run the adapter share the one fixed credential entry, so they
/// run one at a time.
static ENTRY: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Building the real binaries, as the kernel's tests do (B-13).
// ---------------------------------------------------------------------------

/// The built executables, by target name.
fn exes() -> &'static std::collections::HashMap<String, PathBuf> {
    static EXES: OnceLock<Result<std::collections::HashMap<String, PathBuf>, String>> =
        OnceLock::new();
    match EXES.get_or_init(build_binaries) {
        Ok(m) => m,
        Err(e) => panic!("{e}"),
    }
}

fn build_binaries() -> Result<std::collections::HashMap<String, PathBuf>, String> {
    let out = Command::new(env!("CARGO"))
        .args([
            "build",
            "-p",
            "byleave",
            "-p",
            "by-your-leave-agent",
            "-p",
            "by-your-leave-model-vibe",
            "--message-format=json",
        ])
        .output()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "could not build the kernel and adapter binaries: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut map = std::collections::HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["reason"] == "compiler-artifact"
            && let Some(exe) = v["executable"].as_str()
            && let Some(name) = v["target"]["name"].as_str()
        {
            map.insert(name.to_owned(), PathBuf::from(exe));
        }
    }
    for name in ["byleave", "byleave-agent", "byleave-model-vibe"] {
        if !map.contains_key(name) {
            return Err(format!("cargo built no `{name}` executable"));
        }
    }
    Ok(map)
}

fn kernel_exe() -> PathBuf {
    exes()["byleave"].clone()
}

fn adapter_exe() -> PathBuf {
    exes()["byleave-model-vibe"].clone()
}

// ---------------------------------------------------------------------------
// The stand-in helper: compiled once with rustc, no Python, no network.
// ---------------------------------------------------------------------------

/// The stand-in's source. `@DIR@` is replaced with the output directory at
/// compile time. It reads the one call line the adapter writes, records its
/// pid, argv, the call line and its environment, and answers according to the
/// `@124:mode;tag=…;k=v…` marker riding in the goal text (inside the user
/// message of the call line). Modes:
/// - `work`: one well-formed success reply whose text is the work proposal
///   `{"work":{"summary":"<sum>"}}`, with the usage the params name;
/// - `bad`: one success reply whose text is not JSON (the agent cannot parse
///   a proposal from it);
/// - `seqbad`: the first launch answers `bad`, later launches answer `work`;
/// - `alwaysbad`: every launch answers `bad`;
/// - `err`: one inner error reply (`status`, `perr`, `msg` params).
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

fn work_text(params: &HashMap<String, String>) -> String {
    format!("{{\"work\":{{\"summary\":\"{}\"}}}}", esc(get(params, "sum", "a note")))
}

fn success(params: &HashMap<String, String>, text: &str) -> String {
    format!(
        "{{\"text\":\"{}\",\"finish_reason\":\"{}\",\"usage\":{{\"input_tokens\":{},\"output_tokens\":{},\"total_tokens\":{},\"cache_read_tokens\":{},\"cache_write_tokens\":{},\"reasoning_tokens\":{}}}}}",
        esc(text),
        esc(get(params, "fin", "stop")),
        get(params, "in", "1"),
        get(params, "out", "1"),
        get(params, "tot", "2"),
        get(params, "cr", "0"),
        get(params, "cw", "0"),
        get(params, "rs", "0"),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Read one call line, bounded so a silent adapter cannot hang the stand-in.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .unwrap_or_default();
    let marker = line
        .find("@124:")
        .map(|i| {
            let rest = &line[i + 5..];
            // The marker rides at the END of the goal text, inside a JSON
            // string in the call line: the next escaped character (a
            // backslash in the raw line) or the string's closing quote ends
            // it. Stopping at the next quote alone would swallow the message
            // text that follows the goal text.
            let end = rest
                .find(|c| c == '"' || c == '\\')
                .unwrap_or(rest.len());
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
    let _ = std::fs::write(record(&tag, "argv"), args.join("\n"));
    let _ = std::fs::write(record(&tag, "call"), line.as_bytes());
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    vars.sort();
    let _ = std::fs::write(
        record(&tag, "env"),
        vars.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match mode.as_str() {
        "work" => {
            let _ = writeln!(out, "{}", success(&params, &work_text(&params)));
        }
        "bad" => {
            let _ = writeln!(out, "{}", success(&params, "this is not a proposal"));
        }
        "seqbad" => {
            let count_path = record(&tag, "count");
            let n = std::fs::read_to_string(&count_path)
                .ok()
                .and_then(|t| t.trim().parse::<u32>().ok())
                .unwrap_or(0)
                + 1;
            let _ = std::fs::write(&count_path, n.to_string());
            if n == 1 {
                let _ = writeln!(out, "{}", success(&params, "this is not a proposal"));
            } else {
                let _ = writeln!(out, "{}", success(&params, &work_text(&params)));
            }
        }
        "alwaysbad" => {
            let _ = writeln!(out, "{}", success(&params, "this is not a proposal"));
        }
        "err" => {
            let status = params.get("status").cloned().unwrap_or_else(|| "null".into());
            let perr = match params.get("perr") {
                Some(s) => format!("\"{}\"", esc(s)),
                None => "null".into(),
            };
            let msg = esc(get(&params, "msg", "stand-in failure"));
            let _ = writeln!(
                out,
                "{{\"error\":{{\"http_status\":{status},\"provider_error\":{perr},\"message\":\"{msg}\"}}}}"
            );
        }
        _ => {
            let _ = writeln!(out, "{}", success(&params, &work_text(&params)));
        }
    }
}
"##;

/// The directory the stand-in writes its records to; kept for the whole
/// process so every test can read its own tagged files.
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
fn standin_exe() -> PathBuf {
    static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match EXE.get_or_init(build_standin) {
        Ok(p) => p.clone(),
        Err(e) => panic!("{e}"),
    }
}

fn build_standin() -> Result<PathBuf, String> {
    let dir = standin_dir();
    let src = dir.join("standin124.rs");
    let exe = dir.join("standin124.exe");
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
        .arg("standin124")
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

fn standin_file(tag: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(standin_dir().join(format!("{name}.{tag}"))).ok()
}

/// The pids of the helper processes launched for `tag`, in launch order.
fn launch_pids(tag: &str) -> Vec<u32> {
    standin_file(tag, "launches")
        .map(|t| {
            t.lines()
                .filter_map(|l| l.trim().parse::<u32>().ok())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The one fixed credential entry, guarded and deleted by RAII. These tests
// never touch a real credential: they refuse to run when one exists.
// ---------------------------------------------------------------------------

struct EntryGuard;

impl EntryGuard {
    fn assert_absent() -> Self {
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
        win::delete_entry(CREDENTIAL);
    }
}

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

/// Run the real adapter binary's `set-key` with the canary.
fn store_canary() {
    let out = Command::new(adapter_exe())
        .arg("set-key")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            child
                .stdin
                .take()
                .expect("piped")
                .write_all(format!("{CANARY}\n").as_bytes())?;
            child.wait_with_output()
        })
        .expect("run byleave-model-vibe set-key");
    assert!(
        out.status.success(),
        "set-key failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The lock, the entry guard and the stored canary key: what every test needs
/// before a call can reach the helper.
fn stored() -> (MutexGuard<'static, ()>, EntryGuard) {
    let lock = lock();
    let guard = EntryGuard::assert_absent();
    store_canary();
    (lock, guard)
}

// ---------------------------------------------------------------------------
// Driving the real kernel binary, as a user does.
// ---------------------------------------------------------------------------

/// The outcome of one `byleave run`: the process output and the log it left.
struct Run {
    status: ExitStatus,
    stdout: String,
    stderr: String,
    log: EventLog,
}

/// A kernel installation: the pack and configuration files under one root.
struct Installation {
    root: PathBuf,
    _dir: tempfile::TempDir,
}

impl Installation {
    /// Write the pack and the configuration. The adapter command is the bare
    /// binary name, resolved by the kernel against the directory beside its
    /// own executable (where cargo built it) — a configuration-only addition.
    fn new(settings: Value, price: Value) -> Installation {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let pack = root.join("packs").join("notes");
        std::fs::create_dir_all(&pack).expect("create the pack dir");
        std::fs::write(
            pack.join("pack.json"),
            json!({
                "format": 1, "name": "notes", "version": "1.0.0",
                "description": "Writes notes.",
                "roles": [{
                    "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "NOTES-WRITER-124",
                    "output_schema": { "type": "object", "required": ["summary"] }
                }]
            })
            .to_string(),
        )
        .expect("write pack.json");
        std::fs::write(
            root.join("byleave.json"),
            json!({
                "packs": ["notes"], "pack_dirs": ["packs"],
                "adapters": { "vibe": {
                    "command": "byleave-model-vibe",
                    "network": ["api.mistral.ai:443"]
                } },
                "models": { "m": {
                    "adapter": "vibe",
                    "settings": settings,
                    "price": price
                } }
            })
            .to_string(),
        )
        .expect("write byleave.json");
        Installation { root, _dir: dir }
    }

    fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    /// One real run of the real kernel binary, as a user runs it.
    fn run(&self, goal: &str, timeout: Duration) -> Run {
        let mut child = Command::new(kernel_exe())
            .arg("run")
            .arg("--data")
            .arg(self.data())
            .arg("--config")
            .arg(self.root.join("byleave.json"))
            .arg("--goal")
            .arg(goal)
            .arg("--pack")
            .arg("notes")
            .arg("--until-idle")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn byleave run");
        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Some(s) = child.try_wait().expect("try_wait") {
                break s;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("byleave run gave no exit within {timeout:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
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
        let log = EventLog::open(self.data().join("log.db"))
            .unwrap_or_else(|e| panic!("open the run's log: {e}"));
        Run {
            status,
            stdout,
            stderr,
            log,
        }
    }
}

/// Every event of the run's log of the given type.
fn events_of(run: &Run, ty: &str) -> Vec<Event> {
    run.log
        .read_all()
        .expect("read the log")
        .into_iter()
        .filter(|e| e.event_type == ty)
        .collect()
}

/// The settings of a stand-in call: the brief's documented binding (#121),
/// with the stand-in as the pinned interpreter. No `provider_url`: without it
/// no provider is reachable by construction (#123), and the stand-in runs no
/// network at all.
fn standin_settings() -> Value {
    json!({
        "model": "mistral-large-4-0",
        "max_tokens": 1234,
        "python": standin_exe().display().to_string(),
        "timeout_s": 60
    })
}

/// A distinctive price, so the logged cost proves the binding's price flows
/// through: input $1/MTok, output $2/MTok, cache read $0.5/MTok, cache write
/// $2/MTok (millionths of a dollar per million tokens).
fn price() -> Value {
    json!({
        "input_micros_per_mtok": 1_000_000,
        "output_micros_per_mtok": 2_000_000,
        "cache_read_micros_per_mtok": 500_000,
        "cache_write_micros_per_mtok": 2_000_000
    })
}

/// The canary must appear nowhere a kernel or adapter payload goes.
fn assert_canary_absent(run: &Run, docs: &[&Value], tag: &str) {
    for e in run.log.read_all().expect("read the log") {
        let payload = e.payload.to_string();
        assert!(
            !payload.contains(CANARY),
            "the credential canary reached the log in a {} payload: {payload}",
            e.event_type
        );
    }
    for doc in docs {
        let text = doc.to_string();
        assert!(
            !text.contains(CANARY),
            "the credential canary reached a logged request/response doc: {text}"
        );
    }
    assert!(
        !run.stdout.contains(CANARY) && !run.stderr.contains(CANARY),
        "the credential canary reached the kernel's stdout/stderr"
    );
    for name in ["call", "argv"] {
        if let Some(text) = standin_file(tag, name) {
            assert!(
                !text.contains(CANARY),
                "the credential canary reached the helper's {name} record"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Done when line 2 — configuration-only addition, the full sanitized
// model.called record, tokens, cost, latency, requested identity.
// ---------------------------------------------------------------------------

/// Done when: "A no-spend kernel integration test drives the real adapter
/// binary with stand-ins/loopback and proves: configuration-only adapter
/// addition; full sanitized `model.called` request/response; input/output/cache
/// tokens, cost, and latency; `model_version_source=\"requested\"`; …"
///
/// The adapter is added by configuration alone (a bare command name plus a
/// network declaration in the configuration file; no kernel source change),
/// and one real goal runs through the real kernel binary and the real adapter
/// binary to a logged, complete, sanitized `model.called` record.
#[test]
fn a_configuration_only_addition_logs_a_full_sanitized_model_called_record() {
    let (_lock, _guard) = stored();
    let tag = "full";
    let install = Installation::new(standin_settings(), price());
    let goal = format!(
        "Write a note @124:work;tag={tag};sum=a note;in=100;out=50;tot=150;cr=10;cw=20;rs=3"
    );
    let run = install.run(&goal, TIMEOUT);
    assert!(run.status.success(), "byleave run failed: {}", run.stderr);
    assert!(
        run.stdout.contains("work produced"),
        "the goal did not produce work through the configuration-only vibe addition; \
         stdout: {}",
        run.stdout
    );

    let called = events_of(&run, "model.called");
    assert_eq!(
        called.len(),
        1,
        "exactly one model call must be logged, got {}",
        called.len()
    );
    let payload = &called[0].payload;
    assert_eq!(payload["model"], json!("mistral-large-4-0"));
    assert_eq!(payload["model_version"], json!("mistral-large-4-0"));
    assert_eq!(payload["input_tokens"], json!(100));
    assert_eq!(payload["output_tokens"], json!(50));
    assert!(
        payload["latency_ms"].is_u64(),
        "the model.called record carries the call's latency: {payload}"
    );
    assert_eq!(
        payload["requests"],
        json!(1),
        "one utility completion, one model request (D-87, schema version 2)"
    );
    assert_eq!(called[0].schema_version, 2);

    // The full request and response, read back through the log's own hashes.
    let request_doc = run
        .log
        .get_json(payload["request"].as_str().expect("request hash"))
        .expect("read the request doc")
        .expect("the request doc exists");
    assert_eq!(request_doc["adapter"], json!("vibe"));
    assert_eq!(request_doc["settings"]["max_tokens"], json!(1234));
    assert_eq!(request_doc["settings"]["model"], json!("mistral-large-4-0"));
    assert!(
        request_doc["request"]["system"]
            .as_str()
            .unwrap_or_default()
            .contains("NOTES-WRITER-124"),
        "the logged request carries the role's system prompt"
    );
    assert!(
        request_doc["request"]["messages"][0]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("Write a note"),
        "the logged request carries the goal's message"
    );

    let response_doc = run
        .log
        .get_json(payload["response"].as_str().expect("response hash"))
        .expect("read the response doc")
        .expect("the response doc exists");
    // The sanitized provider evidence: the requested-model fallback, labelled
    // as requested, never provider-reported (#122, #124).
    assert_eq!(
        response_doc["provider_request"]["adapter"],
        json!("byleave-model-vibe")
    );
    assert_eq!(
        response_doc["provider_request"]["model_version_source"],
        json!("requested")
    );
    assert_eq!(
        response_doc["provider_response"]["model_version_source"],
        json!("requested")
    );
    assert_eq!(
        response_doc["provider_response"]["finish_reason"],
        json!("stop")
    );
    assert_eq!(
        response_doc["provider_response"]["usage"]["total_tokens"],
        json!(150),
        "total_tokens rides as sanitized evidence only"
    );
    assert_eq!(
        response_doc["provider_response"]["usage"]["reasoning_tokens"],
        json!(3),
        "reasoning tokens ride as provider evidence, not added to output tokens"
    );
    let response = &response_doc["response"];
    assert_eq!(
        response["text"],
        json!("{\"work\":{\"summary\":\"a note\"}}")
    );
    assert_eq!(response["stop_reason"], json!("stop"));
    assert_eq!(response["model_version"], json!("mistral-large-4-0"));
    assert_eq!(response["cache_read_tokens"], json!(10));
    assert_eq!(response["cache_write_tokens"], json!(20));
    assert_eq!(response["model_requests"], json!(1));

    // Sanitized: the canary appears nowhere — and the positive pair: it
    // reached the helper only through its dedicated variable.
    assert_canary_absent(&run, &[&request_doc, &response_doc], tag);
    let env = standin_file(tag, "env").expect("the stand-in recorded its environment");
    assert!(
        env.contains(&format!("BYLEAVE_VIBE_API_KEY={CANARY}")),
        "the credential must reach the helper through its dedicated variable only"
    );
}

/// Done when: "… input/output/cache tokens, cost, and latency; …" — the cost
/// half with a hand-computed expected value: the binding's price (input
/// $1/MTok, output $2/MTok, cache read $0.5/MTok, cache write $2/MTok) over
/// the stand-in's usage (input 100 of which 10 cache-read and 20 cache-write,
/// output 50) costs, by the kernel's documented pricing rule (B-73, millionths
/// of a dollar per million tokens, rounded up):
/// 70·1 + 10·0.5 + 20·2 + 50·2 = 215 microdollars.
#[test]
fn the_model_called_record_carries_tokens_cost_and_latency() {
    let (_lock, _guard) = stored();
    let tag = "cost";
    let install = Installation::new(standin_settings(), price());
    let goal = format!(
        "Write a note @124:work;tag={tag};sum=a note;in=100;out=50;tot=150;cr=10;cw=20;rs=3"
    );
    let run = install.run(&goal, TIMEOUT);
    assert!(run.stdout.contains("work produced"), "{}", run.stdout);

    let called = events_of(&run, "model.called");
    assert_eq!(called.len(), 1);
    let payload = &called[0].payload;
    assert_eq!(payload["input_tokens"], json!(100));
    assert_eq!(payload["output_tokens"], json!(50));
    // 70 plain input + 10 cache-read + 20 cache-write + 50 output, at the
    // binding's rates, in microdollars (see the test doc).
    assert_eq!(
        payload["cost_micros"],
        json!(215),
        "the logged cost must be the binding's price over the call's usage"
    );
    assert!(
        payload["latency_ms"].is_u64(),
        "the logged record carries the latency: {payload}"
    );

    // The cache tokens ride in the logged response (ModelResponse fields).
    let response_doc = run
        .log
        .get_json(payload["response"].as_str().expect("response hash"))
        .expect("read the response doc")
        .expect("the response doc exists");
    assert_eq!(response_doc["response"]["cache_read_tokens"], json!(10));
    assert_eq!(response_doc["response"]["cache_write_tokens"], json!(20));
    assert_eq!(response_doc["response"]["input_tokens"], json!(100));
    assert_eq!(response_doc["response"]["output_tokens"], json!(50));
}

// ---------------------------------------------------------------------------
// Done when line 2 — statelessness.
// ---------------------------------------------------------------------------

/// Done when: "… statelessness; …" — one utility completion is stateless
/// (#122's Behavior): each model call runs a FRESH helper process, and nothing
/// carries over between calls, even across a kernel restart (the second run
/// reopens the same data folder).
#[test]
fn each_model_call_runs_a_fresh_helper_and_carries_no_state_over() {
    let (_lock, _guard) = stored();
    let install = Installation::new(standin_settings(), price());
    let first = install.run(
        "Write the first note @124:work;tag=s1;sum=first note",
        TIMEOUT,
    );
    assert!(first.stdout.contains("work produced"), "{}", first.stdout);
    // A second run of the real kernel binary on the SAME data folder: the
    // kernel restarts, rebuilds its state by replay, and takes a new goal.
    let second = install.run(
        "Write the second note @124:work;tag=s2;sum=second note",
        TIMEOUT,
    );
    assert!(second.stdout.contains("work produced"), "{}", second.stdout);

    // Both calls really happened (no replay shortcut, no exact-repeat
    // refusal): two model.called events in the one log.
    let called = events_of(&second, "model.called");
    assert_eq!(
        called.len(),
        2,
        "two goals on one data folder must log two model calls, got {}",
        called.len()
    );

    // A fresh helper process per call.
    let pids1 = launch_pids("s1");
    let pids2 = launch_pids("s2");
    assert_eq!(pids1.len(), 1, "the first call launched one helper");
    assert_eq!(pids2.len(), 1, "the second call launched one helper");
    assert_ne!(
        pids1[0], pids2[0],
        "each call must run a fresh helper process, not reuse one"
    );

    // Nothing carries over: the second call's inner call line holds its own
    // goal and not the first one's.
    let call1 = standin_file("s1", "call").expect("the first call was recorded");
    let call2 = standin_file("s2", "call").expect("the second call was recorded");
    assert!(call1.contains("first note"));
    assert!(call2.contains("second note"));
    assert!(
        !call2.contains("first note"),
        "the second call's input carries the first call's content: no state may carry over"
    );
}

// ---------------------------------------------------------------------------
// Done when line 2 — bounded schema retry.
// ---------------------------------------------------------------------------

/// Done when: "… bounded schema retry; …" — the bound half: a reply that never
/// matches the role's output schema is retried only up to the configuration's
/// `max_attempts` (3 by default), then the goal fails. Never a loop.
#[test]
fn a_schema_rejection_retries_only_up_to_the_bound() {
    let (_lock, _guard) = stored();
    let tag = "bound";
    let install = Installation::new(standin_settings(), price());
    let run = install.run(&format!("Do the thing @124:alwaysbad;tag={tag}"), TIMEOUT);
    assert!(
        run.stdout.contains("failed"),
        "a goal whose replies never match its schema must fail at the bound; \
         stdout: {}",
        run.stdout
    );

    let invoked = events_of(&run, "role.invoked");
    assert_eq!(
        invoked.len(),
        3,
        "the kernel's default max_attempts is 3: exactly three invocations, got {}",
        invoked.len()
    );
    let attempts: Vec<u64> = invoked
        .iter()
        .map(|e| e.payload["attempt"].as_u64().unwrap_or_default())
        .collect();
    assert_eq!(
        attempts,
        vec![1, 2, 3],
        "the attempts are numbered {attempts:?}"
    );
    assert_eq!(
        events_of(&run, "model.called").len(),
        3,
        "each attempt makes exactly one model call"
    );
    assert!(
        events_of(&run, "role.output_rejected").len() >= 2,
        "the rejections that drove the retries are logged"
    );
    let failed = events_of(&run, "goal.failed");
    assert_eq!(failed.len(), 1, "the goal fails once the bound is reached");
    assert!(
        failed[0].payload["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("rejected"),
        "the failure names the rejections: {}",
        failed[0].payload
    );
    // One fresh helper per attempt, and no adapter-side retry on top:
    // three calls, three launches.
    assert_eq!(
        launch_pids(tag).len(),
        3,
        "three model calls must launch three helpers, no more"
    );
}

/// Done when: "… bounded schema retry; …" — the recovery half: a rejection
/// followed by a valid reply completes within the bound.
#[test]
fn a_schema_rejection_then_valid_work_completes_within_the_bound() {
    let (_lock, _guard) = stored();
    let tag = "recover";
    let install = Installation::new(standin_settings(), price());
    let run = install.run(
        &format!("Do the thing @124:seqbad;tag={tag};sum=recovered note"),
        TIMEOUT,
    );
    assert!(
        run.stdout.contains("work produced"),
        "a valid second reply must complete the goal; stdout: {}",
        run.stdout
    );
    assert_eq!(events_of(&run, "role.invoked").len(), 2);
    assert_eq!(events_of(&run, "model.called").len(), 2);
    assert_eq!(
        events_of(&run, "work.produced").len(),
        1,
        "the recovered work is produced"
    );
    assert_eq!(launch_pids(tag).len(), 2);
}

// ---------------------------------------------------------------------------
// Done when line 2 — usage_limit holding without adapter retry.
// ---------------------------------------------------------------------------

/// Done when: "… and `usage_limit` holding without adapter retry." — an
/// account-limit 429 maps to `usage_limit` (#122's binding table); the kernel
/// stops the goal on it instead of retrying (B-75): the work waits for the
/// human, and neither the adapter nor the kernel makes a second call.
#[test]
fn a_usage_limit_holds_the_goal_without_any_retry() {
    let (_lock, _guard) = stored();
    let tag = "limit";
    let install = Installation::new(standin_settings(), price());
    let run = install.run(
        &format!(
            "Do the thing @124:err;tag={tag};status=429;perr=account_limit;msg=Weekly usage limit reached."
        ),
        TIMEOUT,
    );

    let called = events_of(&run, "model.called");
    assert_eq!(
        called.len(),
        1,
        "a usage limit must hold after ONE call, not retry; got {} model.called events",
        called.len()
    );
    assert!(
        called[0].payload["error"]
            .as_str()
            .unwrap_or_default()
            .starts_with("usage_limit"),
        "the logged call names the usage_limit kind: {}",
        called[0].payload
    );
    assert_eq!(
        events_of(&run, "role.invoked").len(),
        1,
        "the kernel must not retry the invocation on a usage limit (B-75)"
    );
    assert_eq!(
        events_of(&run, "role.output_rejected").len(),
        0,
        "a usage limit is not a schema rejection and drives no retry"
    );
    let raised = events_of(&run, "escalation.raised");
    assert_eq!(raised.len(), 1, "the held work waits for the human (B-84)");
    assert!(
        raised[0].payload["question"]
            .as_str()
            .unwrap_or_default()
            .contains("usage limit"),
        "the escalation names the provider's usage limit: {}",
        raised[0].payload
    );
    assert_eq!(events_of(&run, "goal.failed").len(), 0);
    assert_eq!(events_of(&run, "work.produced").len(), 0);
    // No adapter retry either: exactly one helper launch for the one call.
    assert_eq!(
        launch_pids(tag).len(),
        1,
        "the adapter must not retry a usage_limit either (retry zero)"
    );
}

// ---------------------------------------------------------------------------
// Done when line 2 — the loopback half, on-request: the REAL pinned helper
// through the real kernel against a loopback provider.
// ---------------------------------------------------------------------------

/// The pinned interpreter: `BYLEAVE_VIBE_PIN_PYTHON` when set, else the
/// default venv location (#123's [default]).
fn pinned_python() -> PathBuf {
    let path = std::env::var("BYLEAVE_VIBE_PIN_PYTHON")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let local = std::env::var("LOCALAPPDATA")
                .unwrap_or_else(|_| std::env::temp_dir().display().to_string());
            PathBuf::from(local)
                .join("byleave")
                .join("vibe-pin")
                .join("Scripts")
                .join("python.exe")
        });
    assert!(
        path.is_file(),
        "the pinned interpreter does not exist at {}; run the documented setup first: {}",
        path.display(),
        SETUP_COMMAND
    );
    path
}

/// The exact setup command, named in the on-request test's doc and in the
/// panic when the pinned interpreter is missing (the issue123 mechanics).
const SETUP_COMMAND: &str = "\"%APPDATA%\\uv\\python\\cpython-3.12-windows-x86_64-none\\python.exe\" -m venv \"%LOCALAPPDATA%\\byleave\\vibe-pin\" && copy /y \"%APPDATA%\\uv\\python\\cpython-3.12-windows-x86_64-none\\python*\" \"%LOCALAPPDATA%\\byleave\\vibe-pin\\Scripts\\\" && \"%LOCALAPPDATA%\\byleave\\vibe-pin\\Scripts\\python.exe\" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock";

/// A loopback SSE server: 127.0.0.1 only, captures path and body (never
/// headers), answers one canned response per connection.
/// The captured requests of the loopback server: path and body, never
/// headers.
type CapturedRequests = std::sync::Arc<Mutex<Vec<(String, Vec<u8>)>>>;

struct LoopbackServer {
    port: u16,
    requests: CapturedRequests,
    stop: std::sync::Arc<Mutex<bool>>,
}

impl LoopbackServer {
    fn start(canned_body: Vec<u8>) -> LoopbackServer {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(Mutex::new(false));
        {
            let requests = std::sync::Arc::clone(&requests);
            let stop = std::sync::Arc::clone(&stop);
            std::thread::spawn(move || {
                loop {
                    if *stop.lock().unwrap() {
                        break;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => handle_one(stream, &canned_body, &requests),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        LoopbackServer {
            port,
            requests,
            stop,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn captured(&self) -> Vec<(String, Vec<u8>)> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        *self.stop.lock().unwrap() = true;
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn handle_one(
    mut stream: std::net::TcpStream,
    canned_body: &[u8],
    requests: &Mutex<Vec<(String, Vec<u8>)>>,
) {
    // Windows inherits the listener's non-blocking mode on accepted sockets;
    // put the connection back into blocking mode (the issue123 correction).
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => return,
            Ok(_) => {
                head.push(byte[0]);
                if head.len() >= 4 && &head[head.len() - 4..] == b"\r\n\r\n" {
                    break;
                }
                if head.len() > 64 * 1024 {
                    return;
                }
            }
            Err(_) => return,
        }
    }
    let head_text = String::from_utf8_lossy(&head);
    let mut lines = head_text.split("\r\n");
    let path = lines
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = Vec::new();
    let mut remaining = content_length.min(1024 * 1024);
    let mut buf = [0u8; 8192];
    while remaining > 0 {
        let want = remaining.min(buf.len());
        match stream.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => {
                body.extend_from_slice(&buf[..n]);
                remaining -= n;
            }
            Err(_) => break,
        }
    }
    requests.lock().unwrap().push((path, body));
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        canned_body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(canned_body);
    let _ = stream.flush();
}

/// The canned success SSE stream: one content chunk carrying a work proposal,
/// one final chunk with the finish reason and the usage, then `[DONE]`.
fn canned_sse(text: &str) -> Vec<u8> {
    let first = json!({
        "id": "cmpl-loopback",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "mistral-large-4-0",
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": null}],
    });
    let final_chunk = json!({
        "id": "cmpl-loopback",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "mistral-large-4-0",
        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
        "usage": {
            "prompt_tokens": 20,
            "completion_tokens": 5,
            "total_tokens": 25,
        },
    });
    format!("data: {first}\n\ndata: {final_chunk}\n\ndata: [DONE]\n\n").into_bytes()
}

/// Done when: "A no-spend kernel integration test drives the real adapter
/// binary with stand-ins/**loopback** and proves: …" — the loopback half
/// through the real kernel: the real `byleave` binary drives the real
/// `byleave-model-vibe` binary, which launches the REAL pinned helper
/// (`settings.python`), which calls the real installed
/// `execute_utility_completion` against this test's loopback SSE server; the
/// kernel logs the call.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue124_vibe_kernel -- --ignored`.
/// Needs the fixed `byleave/vibe` entry absent (the refuse-if-real guard) and
/// the pinned interpreter (`BYLEAVE_VIBE_PIN_PYTHON` or the default venv).
#[test]
#[ignore]
fn the_real_pinned_helper_reaches_the_loopback_provider_through_the_kernel() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse("{\"work\":{\"summary\":\"loopback note\"}}"));
    let settings = json!({
        "model": "mistral-large-4-0",
        "max_tokens": 1234,
        "python": pinned_python().display().to_string(),
        "timeout_s": 120,
        "provider_url": server.url(),
    });
    let install = Installation::new(settings, price());
    let run = install.run("Write a loopback note", Duration::from_secs(420));
    assert!(
        run.stdout.contains("work produced"),
        "the real helper's loopback reply must produce work through the kernel; \
         stdout: {} stderr: {}",
        run.stdout,
        run.stderr
    );

    let called = events_of(&run, "model.called");
    assert_eq!(called.len(), 1);
    let response_doc = run
        .log
        .get_json(
            called[0].payload["response"]
                .as_str()
                .expect("response hash"),
        )
        .expect("read the response doc")
        .expect("the response doc exists");
    assert!(
        response_doc["response"]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("loopback note"),
        "the loopback reply's text is logged through the kernel"
    );

    // Exactly one HTTP request, on the OpenAI chat-completions path, and the
    // canary nowhere in what was captured or logged.
    let captured = server.captured();
    assert_eq!(
        captured.len(),
        1,
        "retry zero: the real call makes exactly one HTTP request"
    );
    assert_eq!(captured[0].0, "/v1/chat/completions");
    let body = String::from_utf8_lossy(&captured[0].1);
    assert!(
        !body.contains(CANARY),
        "the credential never crosses the wire body"
    );
    assert_canary_absent(&run, &[&response_doc], "real");
}
