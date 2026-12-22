//! Functional tests for issue #123: the `byleave-model-vibe` pinned no-spend
//! loopback contract (part 5 of #117) — the adapter-surface half: the
//! provider URL arriving with the call and the loopback-only boundary that
//! keeps every call on `127.0.0.1`. Written from the brief alone, before the
//! build.
//!
//! Like the issue121/issue122 tests (B-13: "the kernel's tests build the
//! other binaries through cargo before using them"), these build
//! `byleave-model-vibe` through cargo and drive the real binary as the kernel
//! does — one `AdapterCall` JSON line on stdin, one `AdapterReply` JSON line
//! on stdout.
//!
//! The helper is replaced by a stand-in: `settings.python` points at a small
//! Rust program this file compiles once with `rustc` (std only, no Python, no
//! network, NO-SPEND). The stand-in reads the one call line the adapter
//! writes, records its argv, the call line and its launch to files, and
//! answers one well-formed success reply. A marker the test rides in the
//! system prompt (`@123:tag=…`) tags the records.
//!
//! **NO-SPEND.** These tests never contact `api.mistral.ai` or any external
//! host, never use real credentials, and never require a real Mistral API
//! key. No loopback HTTP server is run here: the brief's loopback server
//! belongs to the real-harness on-request suite (Done when 3–6, 9, 10),
//! which needs a pinned interpreter with the Vibe harness installed — none
//! exists on the machine this stage ran on, so those lines are reported as
//! tooling-blocked rather than tested (see the issue #123 report).
//!
//! [default]s settled on the issue 2026-12-22 (changelog comment):
//! - the provider URL's settings key is `provider_url` (the briefs name no
//!   key; the helper's `--base-url` argv flag already exists);
//! - loopback-only validation lives at the Rust settings boundary: scheme
//!   `http`, host exactly `127.0.0.1`, any port, path `/v1`; anything else
//!   is a bounded `settings` error and starts no helper.
//!
//! Every launch test needs the fixed `byleave/vibe` credential entry (the
//! adapter reads it before launching), so they run on Windows only (D-26)
//! and under one lock: obviously fake keys, refuse to run when a real entry
//! exists, RAII delete — the issue121 credential convention.
//!
//! Run alone: `cargo test -p by-your-leave --test issue123_vibe_adapter`

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Message, ModelRequest, PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The fixed credential target of this adapter (#121).
#[cfg(windows)]
const CREDENTIAL: &str = "byleave/vibe";

/// The obviously fake key these tests store and then hunt for in every
/// payload: a secret canary. Never a real credential.
#[cfg(windows)]
const CANARY: &str = "sk-fake-issue123-canary-4c81e2a7";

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
    let input = input.to_vec();
    let mut command = Command::new(adapter_exe());
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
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

fn call_line(system: &str, messages: &[(&str, &str)], settings: Value) -> Vec<u8> {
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
            output_schema: None,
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
#[cfg(windows)]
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
/// compile time. It reads the one call line, records its argv (everything
/// after the interpreter path — the helper path and the call's config
/// flags), the call line and its launch, and answers one well-formed success
/// reply. The `@123:tag=…` marker in the call line tags the records.
#[cfg(windows)]
const STANDIN_SRC: &str = r##"
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

const DIR: &str = "@DIR@";

fn record(tag: &str, name: &str) -> PathBuf {
    PathBuf::from(DIR).join(format!("{name}.{tag}"))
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
        .recv_timeout(std::time::Duration::from_secs(15))
        .unwrap_or_default();
    let marker = line
        .find("@123:")
        .map(|i| {
            let rest = &line[i + 5..];
            let end = rest.find('"').unwrap_or(rest.len());
            rest[..end].to_string()
        })
        .unwrap_or_default();
    let mut params = HashMap::new();
    for p in marker.split(';') {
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
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(
        out,
        "{{\"text\":\"stand-in reply\",\"finish_reason\":\"stop\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}}"
    );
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
    let src = dir.join("standin123.rs");
    let exe = dir.join("standin123.exe");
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
        .arg("standin123")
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

/// The system prompt carrying the stand-in marker: `@123:tag=…`.
#[cfg(windows)]
fn marked_system(tag: &str) -> String {
    format!("Issue123 stand-in marker @123:tag={tag}")
}

/// One call against the stand-in helper, with the credential stored and an
/// optional provider URL in the settings.
#[cfg(windows)]
fn standin_call(tag: &str, provider_url: Option<&str>, timeout_s: u64) -> Output {
    let mut settings = valid_settings(&standin_exe().display().to_string(), timeout_s);
    if let Some(url) = provider_url {
        settings["provider_url"] = json!(url);
    }
    let input = call_line(
        &marked_system(tag),
        &[("user", "List the files.")],
        settings,
    );
    run_adapter(&[], &input, TIMEOUT)
}

#[cfg(windows)]
fn standin_file(tag: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(standin_dir().join(format!("{name}.{tag}"))).ok()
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

/// The argv the stand-in recorded for `tag`: everything after the
/// interpreter path — the materialized helper path, then the call's config
/// flags, one per line.
#[cfg(windows)]
fn helper_argv(tag: &str) -> Vec<String> {
    standin_file(tag, "argv")
        .expect("the stand-in recorded its argv")
        .lines()
        .map(|l| l.to_string())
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
// The provider URL arriving with the call (#123's loopback contract).
// ---------------------------------------------------------------------------

/// Done when: "A real call to the installed `execute_utility_completion`
/// uses `backend=\"generic\"` and **explicit `api_style=\"openai\"`** against
/// `http://127.0.0.1:<port>/v1`" — the URL half, provable at the adapter
/// surface today: the call's provider URL reaches the helper as its
/// `--base-url` argv flag (#122's confirmed wire format: "the provider URL
/// arrives with #123's loopback contract"; the helper already defines
/// `--base-url`). [default] the settings key is `provider_url` (settled on
/// the issue 2026-12-22). The real installed-harness call itself needs the
/// pinned interpreter, which this machine does not have — reported as
/// tooling-blocked, not tested here.
#[cfg(windows)]
#[test]
fn a_loopback_provider_url_reaches_the_helper_as_base_url() {
    let (_lock, _guard) = stored();
    let tag = "baseurl";
    let url = "http://127.0.0.1:8137/v1";
    let out = standin_call(tag, Some(url), 30);
    let _ = one_reply(&out);
    let argv = helper_argv(tag);
    assert!(
        argv.windows(2).any(|w| w == ["--base-url", url]),
        "the call's provider URL must reach the helper as `--base-url <url>`; argv: {argv:?}"
    );
}

/// Done when: "… against `http://127.0.0.1:<port>/v1`" and "No-external-proof
/// rests on loopback-only URL" — the no-spend boundary (Boundary Discipline):
/// any provider URL that is not loopback http is refused at the settings
/// boundary with a bounded `settings` error and starts no helper, so no
/// external destination can be configured through a call. [default] the
/// accepted shape is scheme `http`, host exactly `127.0.0.1`, any port, path
/// `/v1` — a host that merely starts with `127.0.0.1` (a DNS name) is
/// external and must be refused too.
#[cfg(windows)]
#[test]
fn a_non_loopback_provider_url_is_a_bounded_settings_error_and_starts_no_helper() {
    let (_lock, _guard) = stored();
    for (tag, url) in [
        ("extmistral", "https://api.mistral.ai/v1"),
        ("extlan", "http://192.168.1.20:8000/v1"),
        ("exthost", "http://example.com/v1"),
        ("extprefix", "http://127.0.0.1.evil.com/v1"),
        ("extgarbage", "not a url"),
    ] {
        let out = standin_call(tag, Some(url), 30);
        let err = expect_error(one_reply(&out));
        assert_eq!(err.kind, "settings", "provider_url {url:?}: {err:?}");
        assert_eq!(
            launch_pids(tag).len(),
            0,
            "provider_url {url:?} started a helper; a refused URL starts none"
        );
    }
}

// ---------------------------------------------------------------------------
// Guards that pass today and must keep passing.
// ---------------------------------------------------------------------------

/// Done when: "Installation is a separate documented step; no call-time
/// install or network occurs." Guard (met today): the helper launch argv
/// carries only the materialized helper path and the call's config flags —
/// no installer — so a call can never trigger an installation. The network
/// half belongs to the on-request loopback suite (tooling-blocked here).
#[cfg(windows)]
#[test]
fn the_launch_argv_never_carries_an_install_command() {
    let (_lock, _guard) = stored();
    let tag = "noinstall";
    let out = standin_call(tag, Some("http://127.0.0.1:8137/v1"), 30);
    let _ = one_reply(&out);
    let argv = helper_argv(tag);
    // Skip the helper path itself (argv[0]); the config flags must carry no
    // installer.
    for arg in argv.iter().skip(1) {
        let lower = arg.to_lowercase();
        assert!(
            !lower.contains("pip") && !lower.contains("install"),
            "the launch argv carries an install command: {arg:?}"
        );
    }
}
