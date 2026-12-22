//! Functional tests for issue #123: the `byleave-model-vibe` pinned no-spend
//! loopback contract (part 5 of #117) — the REAL-HARNESS half, on-request.
//! Written from the refined brief (2026-12-22: pin facts discovered, the
//! provider_url contract settled, the on-request marker mechanics clarified)
//! alone, before the build; this file adds only what that refinement reached
//! (the real-harness lines of Done when 3–6, 9 and the on-request half of 10
//! that the first pass, 3ecb190, reported as tooling-blocked).
//!
//! These tests drive the real `byleave-model-vibe` binary (built through
//! cargo, as the kernel does — B-13) with `settings.python` pointing at the
//! PINNED interpreter and `settings.provider_url` at a loopback SSE server
//! this file runs on `127.0.0.1`. The adapter launches the real embedded
//! helper (`vibe_helper.py`) on the pinned interpreter, which calls the real
//! installed `execute_utility_completion` with `backend="generic"` and
//! explicit `api_style="openai"` against the loopback URL; the server captures
//! the request path and JSON body (never headers) and answers canned SSE or
//! error responses. The API shape follows the evidence baseline preserved in
//! history at 92dc3f7 (`prototype/embeddable/utility_spike.py` and
//! `FINDINGS.md`: the 23-case matrix, the generic-backend wire shape, the
//! loopback SSE server pattern).
//!
//! **ON-REQUEST MARKER.** Every test carries Rust's `#[ignore]`: the default
//! run compiles this file and skips every test (0 run); each test doc names
//! the exact setup command. The pinned environment does not exist until the
//! documented separate install step creates it (the pin facts: the harness
//! module `mistralai_vibe_local_harness` ships inside the `mistral-vibe`
//! PyPI distribution — spike #120 ran mistral-vibe 3.2.7, Apache-2.0,
//! Requires-Python >=3.12; no system Python on this machine can import it).
//!
//! Setup (once, per machine) — named in every test doc:
//!   "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"
//!   copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"
//!   "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock
//! (the copy replaces the uv-managed interpreter's two-process venv launcher
//! shim with the real interpreter binary and its DLLs, so the helper runs as
//! one process — the child-process canary expects exactly the one helper)
//! Run on-request:
//!   cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored
//!
//! [default]s settled here (reported on the issue): the pinned interpreter is
//! found at `BYLEAVE_VIBE_PIN_PYTHON` when set, else at
//! `%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe` (the venv location
//! and the launcher line above, adjusted to the lock file's exact
//! interpreter, CPython 3.12.13 — `py -3.12` is not a registered launcher on
//! the dev machine, so the uv-managed interpreter's own path names it); the schema-mismatch case
//! surfaces as a well-formed Ok reply for the kernel to validate (the
//! issue122-confirmed convention: the adapter leaves output_schema validation
//! to the kernel; the helper's inner call line carries no schema).
//!
//! **NO-SPEND.** Loopback `127.0.0.1` only, an obviously fake credential
//! only, no external host is ever contacted: the only provider URL these
//! tests configure is the loopback server's own URL (or a closed loopback
//! port), redirects are proven not followed, and the credential is the fake
//! canary below with the issue121 refuse-if-real guard and RAII delete. No
//! real key, no real model call, no spending. Writing these tests installed
//! nothing.
//!
//! Every test needs the fixed `byleave/vibe` credential entry (the adapter
//! reads it before launching), so they run on Windows only (D-26) and under
//! one lock.
//!
//! Run alone (default: compiles, all skipped):
//!   cargo test -p by-your-leave --test issue123_vibe_loopback

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, Message, ModelRequest, PROTOCOL_VERSION,
    Speaker,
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
const CANARY: &str = "sk-fake-issue123-loopback-canary-5e2b91c4";

/// The exact setup command, named in every test doc and in the panic when
/// the pinned interpreter is missing.
#[cfg(windows)]
const SETUP_COMMAND: &str = "\"%APPDATA%\\uv\\python\\cpython-3.12-windows-x86_64-none\\python.exe\" -m venv \"%LOCALAPPDATA%\\byleave\\vibe-pin\" && copy /y \"%APPDATA%\\uv\\python\\cpython-3.12-windows-x86_64-none\\python*\" \"%LOCALAPPDATA%\\byleave\\vibe-pin\\Scripts\\\" && \"%LOCALAPPDATA%\\byleave\\vibe-pin\\Scripts\\python.exe\" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock";

/// How long a call may take before the test kills the adapter. Generous: a
/// cold pinned interpreter imports the full harness distribution on first
/// run. The brief requires bounded replies, so a hang is still a failure.
#[cfg(windows)]
const TIMEOUT: Duration = Duration::from_secs(300);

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

/// A spawned adapter whose call line has not necessarily been written yet,
/// so a test can act between spawn and call (the job-object canary assigns
/// the adapter to its observation job before the call line exists — the
/// adapter blocks reading stdin first, so no helper can have started).
struct Pending {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    writer: Option<std::thread::JoinHandle<()>>,
}

fn spawn_adapter(args: &[&str], envs: &[(&str, String)]) -> Pending {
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
    let stdin = child.stdin.take().expect("piped stdin");
    Pending {
        child,
        stdin: Some(stdin),
        writer: None,
    }
}

impl Pending {
    fn write_call(&mut self, input: &[u8]) {
        let mut stdin = self.stdin.take().expect("stdin already taken");
        let input = input.to_vec();
        self.writer = Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        }));
    }

    /// Wait for the exit, running `poll` between checks (the canary tests
    /// observe the tree and the filesystem while the call is in flight).
    fn wait_with(&mut self, timeout: Duration, mut poll: impl FnMut()) {
        let deadline = Instant::now() + timeout;
        loop {
            if self.child.try_wait().expect("try_wait").is_some() {
                return;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("byleave-model-vibe gave no reply within {timeout:?}");
            }
            poll();
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn outputs(mut self) -> Output {
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let status = self.child.wait().expect("wait");
        let mut stdout = String::new();
        let mut stderr = String::new();
        self.child
            .stdout
            .take()
            .expect("piped stdout")
            .read_to_string(&mut stdout)
            .expect("read stdout");
        self.child
            .stderr
            .take()
            .expect("piped stderr")
            .read_to_string(&mut stderr)
            .expect("read stderr");
        Output {
            status,
            stdout,
            stderr,
        }
    }
}

/// One blocking run of the adapter: spawn, write the input, wait, read.
fn run_blocking(args: &[&str], envs: &[(&str, String)], input: &[u8]) -> Output {
    let mut pending = spawn_adapter(args, envs);
    pending.write_call(input);
    pending.wait_with(TIMEOUT, || {});
    pending.outputs()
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

fn expect_ok(reply: AdapterReply) -> Exchange {
    match reply {
        AdapterReply::Ok { exchange } => exchange,
        AdapterReply::Error { error } => panic!("expected an Ok reply, got error: {error:?}"),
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

// ---------------------------------------------------------------------------
// The pinned interpreter and the call's distinctive values.
// ---------------------------------------------------------------------------

/// The pinned interpreter: `BYLEAVE_VIBE_PIN_PYTHON` when set, else the
/// default venv location [default]. Panics naming the exact setup command
/// when the documented install step has not created it yet.
#[cfg(windows)]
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
        "the pinned interpreter does not exist at {}; run the documented setup first: {SETUP_COMMAND}",
        path.display()
    );
    path
}

/// The call's model (#121's documented binding).
#[cfg(windows)]
const MODEL: &str = "mistral-large-4-0";

/// A distinctive output cap, so the wire evidence proves the settings value
/// flows to the request rather than a hardcoded one.
#[cfg(windows)]
const MAX_TOKENS: u64 = 1234;

/// The call's system prompt and messages, with distinctive tags so the
/// captured body proves exactly these strings crossed the wire.
#[cfg(windows)]
const SYSTEM: &str = "Issue123 loopback system prompt tag7f3a.";
#[cfg(windows)]
const MESSAGES: &[(&str, &str)] = &[
    ("user", "Loopback user message one tag7f3a."),
    ("assistant", "Loopback assistant message tag7f3a."),
    ("user", "Loopback user message two tag7f3a."),
];

/// The canned reply text the loopback server serves.
#[cfg(windows)]
const CANNED_TEXT: &str = "Loopback canned reply tag7f3a.";

/// The settings of a real-harness call: the pinned interpreter and the
/// loopback provider URL [default] key `provider_url` (settled on the issue
/// 2026-12-22).
#[cfg(windows)]
fn loopback_settings(provider_url: &str) -> Value {
    json!({
        "model": MODEL,
        "max_tokens": MAX_TOKENS,
        "python": pinned_python().display().to_string(),
        "timeout_s": 120,
        "provider_url": provider_url,
    })
}

// ---------------------------------------------------------------------------
// The loopback SSE server: std only, 127.0.0.1 only, captures path and body
// (never headers — the brief's captured path/body evidence, not authorization
// headers), answers one canned response per connection.
// ---------------------------------------------------------------------------

/// A canned response the server answers every request with.
#[cfg(windows)]
struct CannedReply {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// One captured request: the path and the JSON body only.
#[cfg(windows)]
#[derive(Clone)]
struct CapturedRequest {
    path: String,
    body: Vec<u8>,
}

#[cfg(windows)]
struct LoopbackServer {
    port: u16,
    requests: std::sync::Arc<Mutex<Vec<CapturedRequest>>>,
    stop: std::sync::Arc<Mutex<bool>>,
}

#[cfg(windows)]
impl LoopbackServer {
    /// Bind an ephemeral loopback port and serve `canned` to every request.
    fn start(canned: CannedReply) -> LoopbackServer {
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
                        Ok((stream, _)) => handle_one(stream, &canned, &requests),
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

    /// The provider URL to configure: `http://127.0.0.1:<port>/v1`.
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn captured(&self) -> Vec<CapturedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[cfg(windows)]
impl Drop for LoopbackServer {
    fn drop(&mut self) {
        *self.stop.lock().unwrap() = true;
        // Wake the accept loop so it notices the stop flag promptly; the
        // thread is detached and dies with the test process regardless.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Serve one request on one connection: read the head, the Content-Length
/// body (chunked bodies are not expected from a JSON POST; a client that
/// sends one would show up as an empty captured body), record path and body,
/// answer the canned reply, close.
#[cfg(windows)]
fn handle_one(
    mut stream: std::net::TcpStream,
    canned: &CannedReply,
    requests: &Mutex<Vec<CapturedRequest>>,
) {
    // The listener is non-blocking (its accept loop polls); on Windows an
    // accepted socket inherits that mode, so a read racing the client's
    // first bytes fails with WSAEWOULDBLOCK and this handler would drop the
    // connection unanswered (the harness then reports ReadError). Put the
    // connection back into blocking mode so the timeouts below govern, as
    // intended. (Test-setup correction, 2026-12-22; see the issue #123
    // changelog.)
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
    let request_line = lines.next().unwrap_or("");
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_string();
    let mut content_length = 0usize;
    let mut expect_continue = false;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            } else if name == "expect" && value.eq_ignore_ascii_case("100-continue") {
                expect_continue = true;
            }
        }
    }
    if expect_continue {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }
    let cap = 1024 * 1024;
    let mut body = Vec::new();
    let mut remaining = content_length.min(cap);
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
    requests
        .lock()
        .unwrap()
        .push(CapturedRequest { path, body });
    let mut response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        canned.status,
        canned.reason,
        canned.content_type,
        canned.body.len()
    )
    .into_bytes();
    for (name, value) in &canned.extra_headers {
        response.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    response.extend_from_slice(b"\r\n");
    response.extend_from_slice(&canned.body);
    let _ = stream.write_all(&response);
    let _ = stream.flush();
}

/// The canned success SSE stream, mirroring the evidence baseline's generic
/// case: one content chunk, one final chunk with the finish reason and the
/// usage (input/output/total, cache-read, reasoning), then `[DONE]`.
#[cfg(windows)]
fn canned_sse(text: &str, finish: &str) -> CannedReply {
    let first = json!({
        "id": "cmpl-loopback",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": MODEL,
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": null}],
    });
    let final_chunk = json!({
        "id": "cmpl-loopback",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": MODEL,
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {
            "prompt_tokens": 20,
            "completion_tokens": 5,
            "total_tokens": 25,
            "prompt_tokens_details": {"cached_tokens": 4},
            "completion_tokens_details": {"reasoning_tokens": 1},
        },
    });
    CannedReply {
        status: 200,
        reason: "OK",
        content_type: "text/event-stream",
        extra_headers: Vec::new(),
        body: format!("data: {first}\n\ndata: {final_chunk}\n\ndata: [DONE]\n\n").into_bytes(),
    }
}

/// A canned JSON error response, mirroring the evidence baseline's bodies.
#[cfg(windows)]
fn canned_json(status: u16, reason: &'static str, body: &str) -> CannedReply {
    CannedReply {
        status,
        reason,
        content_type: "application/json",
        extra_headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

/// A loopback port with nothing listening: bind, read the port, drop.
#[cfg(windows)]
fn closed_loopback_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);
    port
}

// ---------------------------------------------------------------------------
// The one fixed credential entry, guarded and deleted by RAII. These tests
// never touch a real credential: they refuse to run when one exists.
// ---------------------------------------------------------------------------

#[cfg(windows)]
struct EntryGuard;

#[cfg(windows)]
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

#[cfg(windows)]
impl Drop for EntryGuard {
    fn drop(&mut self) {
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

/// The lock, the entry guard and the stored canary key: what every test
/// needs before a call can reach the helper.
#[cfg(windows)]
fn stored() -> (MutexGuard<'static, ()>, EntryGuard) {
    let lock = lock();
    let guard = EntryGuard::assert_absent();
    let out = run_blocking(&["set-key"], &[], format!("{CANARY}\n").as_bytes());
    assert!(out.status.success(), "set-key failed: {}", out.stderr);
    (lock, guard)
}

// ---------------------------------------------------------------------------
// The observation job: a test-owned kill-on-close job the adapter is assigned
// to before its call line is written, so every process the call tree ever
// runs (the helper and anything it might spawn) is enumerable through
// QueryInformationJobObject. Requires Windows 8+ nested jobs: the adapter
// also assigns the helper to its own job (#122), which nests inside this one.
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod job {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    use windows::core::PCWSTR;

    pub struct Job(HANDLE);

    impl Job {
        /// A kill-on-close job: when its last handle closes, every process
        /// still assigned to it is terminated (test hygiene on a panic).
        pub fn kill_on_close() -> Result<Job, String> {
            unsafe {
                let handle = CreateJobObjectW(None, PCWSTR::null()).map_err(|e| e.message())?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let result = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if let Err(e) = result {
                    let _ = CloseHandle(handle);
                    return Err(format!(
                        "could not set the job object's limits: {}",
                        e.message()
                    ));
                }
                Ok(Job(handle))
            }
        }

        /// Place the process in the job.
        pub fn assign(&self, pid: u32) -> Result<(), String> {
            unsafe {
                let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)
                    .map_err(|e| format!("could not open the process: {}", e.message()))?;
                let result = AssignProcessToJobObject(self.0, process).map_err(|e| {
                    format!("could not assign the process to the job: {}", e.message())
                });
                let _ = CloseHandle(process);
                result
            }
        }

        /// The pids currently in the job: the whole call tree, since children
        /// inherit job membership.
        pub fn process_ids(&self) -> Result<Vec<u32>, String> {
            unsafe {
                // Header (two u32s) plus room for 128 pids; a busier tree than
                // that is itself the finding.
                let mut buf: Vec<usize> = vec![0usize; 2 + 128];
                let list = buf.as_mut_ptr() as *mut JOBOBJECT_BASIC_PROCESS_ID_LIST;
                QueryInformationJobObject(
                    Some(self.0),
                    JobObjectBasicProcessIdList,
                    list as *mut core::ffi::c_void,
                    (buf.len() * std::mem::size_of::<usize>()) as u32,
                    None,
                )
                .map_err(|e| format!("could not query the job's process list: {}", e.message()))?;
                let count = (*list).NumberOfProcessIdsInList as usize;
                let ids = std::slice::from_raw_parts((*list).ProcessIdList.as_ptr(), count);
                Ok(ids.iter().map(|id| *id as u32).collect())
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The canary tree helpers (Done when 9).
// ---------------------------------------------------------------------------

/// Every file under `root`.
#[cfg(windows)]
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

/// A path as one lowercase backslashed string for needle matching.
#[cfg(windows)]
fn norm(path: &Path) -> String {
    path.display().to_string().to_lowercase().replace('/', "\\")
}

/// The adapter's own materialization during a call: the embedded helper copy
/// under the call's run tree, and Python bytecode caches (interpreter
/// mechanics, gitignored repo-wide per b3b4811 — not Vibe state).
#[cfg(windows)]
fn is_adapter_materialization(path: &Path) -> bool {
    let s = norm(path);
    s.contains("byleave\\vibe\\runs\\")
        && (s.ends_with("temp\\vibe_helper.py") || s.contains("__pycache__"))
}

/// Needles of user Vibe state: config, project instructions, hooks, plugins,
/// skills, MCP, connectors, subagents, saved sessions.
#[cfg(windows)]
const VIBE_STATE_NEEDLES: &[&str] = &[
    "config.toml",
    "agents.md",
    "hooks.toml",
    "settings.json",
    "plugins",
    "skills",
    "mcp",
    "connectors",
    "subagents",
    "sessions",
    ".vibe",
];

/// Whether a file observed during the call is unexpected: not planted, not
/// the adapter's own materialization, and either inside the helper's own
/// (initially empty) HOME or VIBE_HOME, or a Vibe-state file anywhere, or
/// anywhere outside the adapter's run tree at all.
#[cfg(windows)]
fn unexpected_during_call(path: &Path, planted: &[PathBuf]) -> bool {
    if planted.iter().any(|p| p == path) {
        return false;
    }
    if is_adapter_materialization(path) {
        return false;
    }
    let s = norm(path);
    if s.contains("\\home\\") || s.contains("vibe-home\\") {
        return true;
    }
    if VIBE_STATE_NEEDLES.iter().any(|n| s.contains(n)) {
        return true;
    }
    !s.contains("byleave\\vibe\\runs\\")
}

// ---------------------------------------------------------------------------
// Done when 3 — the real call against the loopback provider.
// ---------------------------------------------------------------------------

/// Done when: "A real call to the installed `execute_utility_completion`
/// uses `backend="generic"` and explicit `api_style="openai"` against
/// `http://127.0.0.1:<port>/v1`, with a dummy `ProviderCredentialSnapshot`
/// and `follow_redirects=False`." — the real-call half, on-request: the real
/// binary on the pinned interpreter makes a real HTTP request to this test's
/// loopback server, on the OpenAI chat-completions path the generic backend
/// with `api_style="openai"` speaks (the evidence baseline's wire shape).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn real_call_reaches_the_loopback_provider_on_the_openai_chat_completions_path() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let exchange = expect_ok(one_reply(&out));
    assert_eq!(exchange.response.text, CANNED_TEXT);
    let captured = server.captured();
    assert!(
        !captured.is_empty(),
        "the real harness made no HTTP request to the loopback server"
    );
    assert_eq!(
        captured[0].path, "/v1/chat/completions",
        "the real call must hit the loopback provider on the OpenAI chat-completions path"
    );
}

/// Done when: "Captured path/body evidence—not authorization headers—proves
/// the exact system/user/assistant/user messages, no `tools` key or tool
/// definitions, required `max_tokens`, `stream:true`, and
/// `stream_options:{include_usage:true, stream_tool_calls:true}`."
/// On-request: the server records path and body only (never headers), and
/// the body must carry exactly the call's messages and stream shape.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn captured_request_body_carries_the_exact_messages_no_tools_max_tokens_stream_and_stream_options()
{
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let _ = expect_ok(one_reply(&out));
    let captured = server.captured();
    assert!(
        !captured.is_empty(),
        "the real harness made no HTTP request to the loopback server"
    );
    assert_eq!(captured[0].path, "/v1/chat/completions");
    let body: Value = serde_json::from_slice(&captured[0].body)
        .unwrap_or_else(|e| panic!("the captured request body is not JSON: {e}"));
    let expected_messages = json!([
        {"role": "system", "content": SYSTEM},
        {"role": "user", "content": MESSAGES[0].1},
        {"role": "assistant", "content": MESSAGES[1].1},
        {"role": "user", "content": MESSAGES[2].1},
    ]);
    assert_eq!(
        body["messages"], expected_messages,
        "the wire must carry the exact system/user/assistant/user messages"
    );
    assert!(
        body.get("tools").is_none(),
        "the request must carry no `tools` key: {body}"
    );
    assert!(
        body.get("tool_choice").is_none(),
        "the request must carry no tool definitions: {body}"
    );
    assert_eq!(
        body["max_tokens"],
        json!(MAX_TOKENS),
        "the required max_tokens must be the call's output cap"
    );
    assert_eq!(body["stream"], json!(true), "the request must stream");
    assert_eq!(
        body["stream_options"],
        json!({"include_usage": true, "stream_tool_calls": true}),
        "the request must carry the required stream_options"
    );
}

/// Done when: "… with a dummy `ProviderCredentialSnapshot` and
/// `follow_redirects=False`." and "No-external-proof rests on loopback-only
/// URL, disabled redirects, captured loopback request, and source path." —
/// on-request: a 302 from the loopback origin pointing at a second loopback
/// server must not be followed; the kind a disabled-redirect 302 maps to is
/// the pinned harness's error shape, which the brief does not settle, so the
/// test asserts the bounded error and the not-followed evidence, not a kind.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn redirects_are_not_followed_beyond_the_loopback_origin() {
    let (_lock, _guard) = stored();
    let target = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let origin = LoopbackServer::start(CannedReply {
        status: 302,
        reason: "Found",
        content_type: "text/plain",
        extra_headers: vec![(
            "Location".into(),
            format!("http://127.0.0.1:{}/v1/chat/completions", target.port()),
        )],
        body: Vec::new(),
    });
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&origin.url()), None),
    );
    let reply = one_reply(&out);
    assert!(
        matches!(&reply, AdapterReply::Error { .. }),
        "a disabled-redirect 302 must not produce a successful reply: {reply:?}"
    );
    assert_eq!(
        origin.count(),
        1,
        "the origin must see exactly the one request (retry zero)"
    );
    assert_eq!(
        target.count(),
        0,
        "the redirect target must receive nothing: follow_redirects=False"
    );
}

// ---------------------------------------------------------------------------
// Done when 5 — the canned SSE cases.
// ---------------------------------------------------------------------------

/// Done when: "Canned SSE cases prove final text, input/output/cache/reasoning
/// usage, stop, …" — on-request: the canned success stream's text, usage
/// fields and stop reason map to the ModelResponse and the sanitized
/// provider evidence (total_tokens and reasoning_tokens ride as evidence
/// only, the #122 convention).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn sse_success_maps_final_text_usage_fields_and_stop() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let exchange = expect_ok(one_reply(&out));
    let response = &exchange.response;
    assert_eq!(response.text, CANNED_TEXT, "the final text maps through");
    assert_eq!(response.stop_reason, "stop");
    assert_eq!(response.input_tokens, 20, "input usage maps");
    assert_eq!(response.output_tokens, 5, "output usage maps");
    assert_eq!(response.cache_read_tokens, 4, "cache-read usage maps");
    assert_eq!(
        response.cache_write_tokens, 0,
        "no cache-write in the canned usage"
    );
    assert_eq!(
        response.model_requests,
        Some(1),
        "one utility call, one request"
    );
    let evidence = &exchange.provider_response;
    assert_eq!(evidence["finish_reason"], json!("stop"));
    assert_eq!(
        evidence["usage"]["total_tokens"],
        json!(25),
        "total_tokens rides as sanitized evidence only"
    );
    assert_eq!(
        evidence["usage"]["reasoning_tokens"],
        json!(1),
        "reasoning tokens ride as provider evidence, not added to output tokens"
    );
}

/// Done when: "Canned SSE cases prove … stop, length, …" — on-request: a
/// canned `length` finish reason is preserved as the stop reason.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn sse_length_finish_maps_to_stop_reason_length() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "length"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let exchange = expect_ok(one_reply(&out));
    assert_eq!(exchange.response.stop_reason, "length");
    assert_eq!(exchange.response.text, CANNED_TEXT);
}

/// Done when: "Canned SSE cases prove … `content_filter` → `refusal`, …" —
/// on-request: a canned content_filter finish reason maps to a bounded
/// `refusal` error (the generic backend preserves it; the evidence baseline's
/// reason for choosing the generic backend).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn sse_content_filter_maps_to_refusal() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "content_filter"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "refusal");
}

/// Done when: "Canned SSE cases prove … 401 → `credential`, …" — on-request:
/// a canned 401 maps to a bounded `credential` error.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn http_401_maps_to_credential() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_json(
        401,
        "Unauthorized",
        r#"{"message":"Invalid API key (loopback).","code":"invalid_api_key"}"#,
    ));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "credential");
}

/// Done when: "Canned SSE cases prove … account-limit 429 → `usage_limit`, …"
/// — on-request: a canned weekly-limit 429 maps to a bounded `usage_limit`
/// error (never retried; the kernel stops the goal on it, B-75).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn http_429_account_limit_maps_to_usage_limit() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_json(
        429,
        "Too Many Requests",
        r#"{"message":"Weekly usage limit reached.","code":"usage_limit"}"#,
    ));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "usage_limit");
}

/// Done when: "Canned SSE cases prove … other HTTP status → `http_status`, …"
/// — on-request: a canned 500 maps to a bounded `http_status` error.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn http_500_maps_to_http_status() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_json(
        500,
        "Internal Server Error",
        r#"{"message":"Loopback server failure.","code":"server_error"}"#,
    ));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "http_status");
}

/// Done when: "Canned SSE cases prove … connect failure → `transport`, …" —
/// on-request: a provider URL on a closed loopback port (nothing listening)
/// maps to a bounded `transport` error.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn connect_failure_maps_to_transport() {
    let (_lock, _guard) = stored();
    let url = format!("http://127.0.0.1:{}/v1", closed_loopback_port());
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&url), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "transport");
}

/// Done when: "Canned SSE cases prove … malformed stream → `bad_response`, …"
/// — on-request: a canned malformed SSE stream maps to a bounded
/// `bad_response` error.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn malformed_stream_maps_to_bad_response() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(CannedReply {
        status: 200,
        reason: "OK",
        content_type: "text/event-stream",
        extra_headers: Vec::new(),
        body: b"data: {\"id\":\"bad\",\"choices\":[]}\n\ndata: [DONE]\n\n".to_vec(),
    });
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "bad_response");
}

/// Done when: "Canned SSE cases prove … and schema mismatch handling." —
/// on-request. [default] settled here: the adapter leaves output_schema
/// validation to the kernel (the issue122-confirmed convention —
/// `the_adapter_leaves_output_schema_validation_to_the_kernel`; the helper's
/// inner call line carries no schema), so a canned reply whose text does not
/// match the call's output schema surfaces as a well-formed, bounded Ok reply
/// carrying the text for the kernel to reject — not a crash, hang, or
/// adapter-side invention. If refine settles adapter-side `bad_response`
/// instead, this test flips.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn schema_mismatched_text_surfaces_as_a_well_formed_reply_for_the_kernel() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse("not-json", "stop"));
    let schema = json!({
        "type": "object",
        "properties": {"answer": {"type": "string"}},
        "required": ["answer"],
    });
    let out = run_blocking(
        &[],
        &[],
        &call_line(
            SYSTEM,
            MESSAGES,
            loopback_settings(&server.url()),
            Some(schema),
        ),
    );
    let exchange = expect_ok(one_reply(&out));
    assert_eq!(
        exchange.response.text, "not-json",
        "the mismatched text surfaces to the kernel, which validates the schema"
    );
}

// ---------------------------------------------------------------------------
// Done when 6 — exactly one HTTP request per outcome, retry zero.
// ---------------------------------------------------------------------------

/// Done when: "With retry zero, success, authentication failure, and
/// weekly-limit 429 each produce exactly one HTTP request." — on-request,
/// the success half: one canned success, exactly one captured request.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn retry_zero_success_makes_exactly_one_http_request() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let _ = expect_ok(one_reply(&out));
    assert_eq!(
        server.count(),
        1,
        "retry zero: a success must make exactly one HTTP request"
    );
}

/// Done when: "With retry zero, success, authentication failure, and
/// weekly-limit 429 each produce exactly one HTTP request." — on-request,
/// the authentication-failure half.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn retry_zero_auth_failure_makes_exactly_one_http_request() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_json(
        401,
        "Unauthorized",
        r#"{"message":"Invalid API key (loopback).","code":"invalid_api_key"}"#,
    ));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "credential");
    assert_eq!(
        server.count(),
        1,
        "retry zero: an authentication failure must make exactly one HTTP request"
    );
}

/// Done when: "With retry zero, success, authentication failure, and
/// weekly-limit 429 each produce exactly one HTTP request." — on-request,
/// the weekly-limit-429 half (the evidence baseline's exploratory nonzero
/// retry hazard repeated this exact case; production keeps retry zero).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn retry_zero_weekly_limit_429_makes_exactly_one_http_request() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_json(
        429,
        "Too Many Requests",
        r#"{"message":"Weekly usage limit reached.","code":"usage_limit"}"#,
    ));
    let out = run_blocking(
        &[],
        &[],
        &call_line(SYSTEM, MESSAGES, loopback_settings(&server.url()), None),
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "usage_limit");
    assert_eq!(
        server.count(),
        1,
        "retry zero: a weekly-limit 429 must make exactly one HTTP request"
    );
}

// ---------------------------------------------------------------------------
// Done when 9 — the canary checks.
// ---------------------------------------------------------------------------

/// Done when: "Canary checks show no user Vibe config, plugins, skills,
/// hooks, MCP, connectors, subagents, project instructions, saved sessions,
/// credential occurrences, or child processes beyond the expected helper." —
/// on-request, the state and credential half. The adapter's root is moved
/// into a canary tree (LOCALAPPDATA), planted ambient Vibe state (the evidence
/// baseline's canary set) sits at the adapter process's VIBE_HOME/HOME/
/// USERPROFILE, and the call runs against the loopback server. While the call
/// is in flight the whole canary tree is polled for any unexpected file (the
/// adapter deletes its run tree when the call ends, so creation is observed
/// during the call); after it, the tree must hold exactly the planted files,
/// byte-identical, and the fake credential must appear nowhere — not in the
/// reply, not in stderr, not in any captured request body, not in any file.
/// Read-access to arbitrary paths is not externally observable from Rust (no
/// in-process audit hook; the evidence baseline's Python audit hook remains
/// the strong proof) — this test covers creation, writes, and occurrence.
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn canary_checks_show_no_user_vibe_state_and_no_credential_occurrences() {
    let (_lock, _guard) = stored();
    let canary = tempfile::tempdir().expect("canary tempdir");
    let root = canary.path().to_path_buf();
    // The planted ambient user state (the evidence baseline's canary set):
    // the adapter and the helper must never write to any of it.
    let planted_files: &[(&str, &str)] = &[
        (
            "ambient-vibe-home/config.toml",
            "active_model = \"CANARY_MODEL_123\"\n",
        ),
        ("ambient-vibe-home/AGENTS.md", "CANARY_AGENTS_123\n"),
        ("ambient-vibe-home/hooks.toml", "# CANARY_HOOK_123\n"),
        (
            "ambient-user/.vibe/skills/canary/SKILL.md",
            "CANARY_SKILL_123\n",
        ),
        (
            "ambient-user/.vibe/plugins/canary/plugin.json",
            "{\"description\":\"CANARY_PLUGIN_123\"}",
        ),
    ];
    let mut planted: Vec<PathBuf> = Vec::new();
    let mut snapshot: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for (rel, text) in planted_files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create canary dirs");
        std::fs::write(&path, text).expect("plant canary file");
        planted.push(path.clone());
        snapshot.push((path, text.as_bytes().to_vec()));
    }
    let localappdata = root.join("localappdata");
    std::fs::create_dir_all(&localappdata).expect("create canary localappdata");

    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let envs: Vec<(&str, String)> = vec![
        ("LOCALAPPDATA", localappdata.display().to_string()),
        (
            "VIBE_HOME",
            root.join("ambient-vibe-home").display().to_string(),
        ),
        ("HOME", root.join("ambient-user").display().to_string()),
        (
            "USERPROFILE",
            root.join("ambient-user").display().to_string(),
        ),
    ];
    let mut pending = spawn_adapter(&[], &envs);
    pending.write_call(&call_line(
        SYSTEM,
        MESSAGES,
        loopback_settings(&server.url()),
        None,
    ));
    let mut observed: Vec<PathBuf> = Vec::new();
    pending.wait_with(TIMEOUT, || {
        for path in files_under(&root) {
            if unexpected_during_call(&path, &planted) && !observed.contains(&path) {
                observed.push(path);
            }
        }
    });
    let out = pending.outputs();
    let _ = expect_ok(one_reply(&out));

    assert!(
        observed.is_empty(),
        "unexpected files appeared in the canary tree during the call: {observed:?}"
    );
    for (path, bytes) in &snapshot {
        assert_eq!(
            std::fs::read(path).expect("read planted file"),
            *bytes,
            "a planted canary file changed: {}",
            path.display()
        );
    }
    for path in files_under(&root) {
        if planted.contains(&path) {
            continue;
        }
        assert!(
            is_adapter_materialization(&path),
            "an unexpected file remains after the call: {}",
            path.display()
        );
    }
    // The fake credential appears nowhere: not in the reply, not in stderr,
    // not in any captured request body, not in any file of the canary tree.
    assert!(
        !out.stdout.contains(CANARY),
        "the credential occurred in the adapter's stdout"
    );
    assert!(
        !out.stderr.contains(CANARY),
        "the credential occurred in the adapter's stderr"
    );
    for request in server.captured() {
        assert!(
            !String::from_utf8_lossy(&request.body).contains(CANARY),
            "the credential occurred in a captured request body"
        );
    }
    for path in files_under(&root) {
        let bytes = std::fs::read(&path).expect("read canary file");
        assert!(
            !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
            "the credential occurred in a file: {}",
            path.display()
        );
    }
}

/// Done when: "Canary checks show … no child processes beyond the expected
/// helper." — on-request, the process half. The adapter is assigned to a
/// test-owned kill-on-close job before its call line is written (the adapter
/// blocks reading stdin first, so no helper can have started); every process
/// the call tree runs inherits membership, and the job's process list is
/// polled while the call is in flight. At most one process beyond the adapter
/// may ever appear — the helper — and the tree must be empty once the call
/// ends. Sampling at 25 ms can miss a grandchild shorter than the interval;
/// the adapter's own kill-on-close job (#122) still contains it, and the
/// evidence baseline's in-process audit hook remains the strong proof.
/// Requires Windows 8+ nested jobs (the adapter also assigns the helper to
/// its own job).
///
/// ON-REQUEST (#[ignore]): setup `"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"`,
/// `copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"` (replaces the two-process launcher shim),
/// then `"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock`;
/// run `cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore]
fn no_child_processes_beyond_the_helper_appear_during_the_call() {
    let (_lock, _guard) = stored();
    let server = LoopbackServer::start(canned_sse(CANNED_TEXT, "stop"));
    let job = job::Job::kill_on_close().expect("create the observation job");
    let mut pending = spawn_adapter(&[], &[]);
    let adapter_pid = pending.child.id();
    job.assign(adapter_pid)
        .expect("assign the adapter to the observation job (needs Windows 8+ nested jobs)");
    pending.write_call(&call_line(
        SYSTEM,
        MESSAGES,
        loopback_settings(&server.url()),
        None,
    ));
    let mut observed: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    pending.wait_with(TIMEOUT, || {
        if let Ok(ids) = job.process_ids() {
            observed.extend(ids);
        }
    });
    let out = pending.outputs();
    // The Ok reply proves the helper ran and completed the loopback call.
    let _ = expect_ok(one_reply(&out));
    // Once the call ends, the whole tree must be gone.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let ids = job.process_ids().expect("query the observation job");
        if ids.is_empty() {
            break;
        }
        if Instant::now() >= deadline {
            panic!("processes remain in the call tree after the call: {ids:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let others: Vec<u32> = observed.into_iter().filter(|p| *p != adapter_pid).collect();
    assert!(
        others.len() <= 1,
        "more than one process beyond the adapter appeared in the call tree: {others:?}"
    );
}
