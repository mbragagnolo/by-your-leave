//! Model adapter for Mistral Vibe's embeddable Python harness (#117, #121):
//! the proven generic `execute_utility_completion` path, run as its own
//! process, one call each (D-27). It speaks the same adapter protocol as the
//! other model adapters: one `AdapterCall` line in, one `AdapterReply` line
//! out.
//!
//! - `byleave-model-vibe` answers one call.
//! - `byleave-model-vibe set-key` reads the Mistral key on stdin and stores
//!   it in Windows Credential Manager as `byleave/vibe` (#121).
//!
//! Settings (from the model binding):
//! `{ "model": "mistral-large-4-0", "max_tokens": 4096,
//!   "python": "<absolute-pinned-python>", "timeout_s": 120 }`.
//! `model`, `max_tokens` and `python` are required; `python` is an absolute
//! pinned interpreter whose `requirements.lock` is installed beforehand,
//! never at call time. `max_tokens` is an integer in 1..=262144. `timeout_s`
//! is optional, defaults to 120, and when present is an integer in 1..=3600.
//! `provider_url` is optional (#123): when present it must be exactly
//! `http://127.0.0.1:<port>/v1` — scheme `http`, host exactly `127.0.0.1`,
//! any port, path `/v1`; anything else is a bounded `settings` error and
//! starts no helper. It reaches the helper as `--base-url <url>` in argv
//! after the helper path; when absent the helper answers an error reply and
//! no provider is reachable by construction (#122's settled default).
//!
//! **This part (#122) is the launcher and the mapping.** A well-formed call
//! validates the settings, reads the `byleave/vibe` credential, and runs one
//! fresh embedded helper (`python/vibe_helper.py`, materialized under the
//! call's own scratch tree) behind the Command-backed runner: the isolated
//! environment (`env_clear`, only required system variables plus the
//! adapter's own paths and the dedicated `BYLEAVE_VIBE_API_KEY`), the one
//! inner call line on stdin, one bounded reply line back under the timeout
//! with kill/wait, and — on Windows — the helper tree held in a kill-on-close
//! job object so it dies with the adapter. The helper's reply is mapped to
//! the sanitized `AdapterReply` (see `mod wire`). No real model call or
//! provider network is authorized (#117's no-spend gate); the provider URL
//! arrives with #123's loopback contract.

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, MAX_LINE_BYTES, ModelRequest, ModelResponse,
    check_protocol,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("set-key") {
        std::process::exit(match set_key() {
            Ok(()) => {
                println!("stored in Windows Credential Manager as `{CREDENTIAL}`");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    let mut line = String::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line);
    let reply = reply_for(&line);
    let _ = writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string(&reply).unwrap()
    );
}

fn fail(
    kind: &str,
    message: String,
    provider_request: Option<Value>,
    provider_response: Option<Value>,
    latency_ms: u64,
) -> AdapterReply {
    AdapterReply::Error {
        error: AdapterError {
            kind: kind.into(),
            message,
            provider_request,
            provider_response,
            latency_ms,
        },
    }
}

/// The one reply for the one call line read: parse it, check its protocol,
/// then answer the call.
fn reply_for(line: &str) -> AdapterReply {
    match serde_json::from_str::<AdapterCall>(line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => call_api(&call),
            Err(e) => fail("protocol", e, None, None, 0),
        },
        Err(e) => fail("settings", format!("bad call: {e}"), None, None, 0),
    }
}

/// Answer one call: validate the initial settings, read the `byleave/vibe`
/// credential, and run the one helper launch behind the Command-backed
/// runner (#122). The credential reaches the helper's dedicated variable
/// only and is dropped before the reply is built.
fn call_api(call: &AdapterCall) -> AdapterReply {
    let settings = match Settings::from_value(&call.settings) {
        Ok(s) => s,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    let key = match credential::read(CREDENTIAL) {
        Ok(k) => k,
        Err(e) => {
            return fail(
                "credential",
                format!(
                    "no API key in Windows Credential Manager entry `{CREDENTIAL}` ({e}). \
                     Store one with: byleave-model-vibe set-key"
                ),
                None,
                None,
                0,
            );
        }
    };
    let reply = wire::answer_call(call, &settings, &key, &mut CommandRunner);
    drop(key);
    reply
}

/// How long a call may take when `timeout_s` is absent (#121: default 120).
const DEFAULT_TIMEOUT_S: u64 = 120;
/// The longest `timeout_s` accepted (#121: an integer in 1..=3600).
const MAX_TIMEOUT_S: u64 = 3600;
/// The longest `max_tokens` accepted (#122: an integer in 1..=262144, above
/// every Mistral context window, so it never binds a legitimate call).
const MAX_TOKENS_CAP: u64 = 262144;
/// The fixed Windows Credential Manager entry of this adapter (#121).
const CREDENTIAL: &str = "byleave/vibe";
/// The longest key `set-key` stores (#121: 64 KiB).
const KEY_CAP: usize = 64 * 1024;
/// The dedicated credential variable the helper alone receives (#121).
const CREDENTIAL_ENV: &str = "BYLEAVE_VIBE_API_KEY";

/// The embedded one-shot helper (#122): `python/vibe_helper.py`, materialized
/// under the call's own temp folder and started fresh for each call by the
/// Command-backed runner.
const HELPER_SOURCE: &str = include_str!("../python/vibe_helper.py");

/// A credential's blob as the key: UTF-8, as `set-key` writes it, or
/// UTF-16LE, as Windows' `cmdkey /generic` writes it (#88).
#[cfg(any(windows, test))]
fn blob_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("the entry holds no key".into());
    }
    if !bytes.contains(&0)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return Ok(text.to_owned());
    }
    if bytes.len().is_multiple_of(2) {
        let wide: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        if let Ok(text) = String::from_utf16(&wide)
            && !text.contains('\0')
        {
            return Ok(text);
        }
    }
    Err("the entry's key is neither UTF-8 nor UTF-16".into())
}

/// The adapter's own root folder: `%LOCALAPPDATA%\byleave\vibe` (the system
/// temp folder where LOCALAPPDATA is not set). Never the user's own setup.
fn adapter_root() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("byleave")
        .join("vibe")
}

/// What #122 runs for one call, built here without side effects so its
/// contents are testable: the pinned interpreter and the helper argv, an
/// environment built from nothing (`env_clear`) carrying only the adapter's
/// own variables, the call's own scratch tree under the adapter's root, the
/// one inner call line, and the timeout. Executing it — spawn, kill/wait —
/// is the Command-backed runner's.
#[derive(Debug, Clone)]
struct LaunchSpec {
    python: PathBuf,
    /// The call's config flags, riding in argv after the helper path: the
    /// confirmed inner call line carries only system and messages, and the
    /// launch environment is restricted to system variables, the adapter's
    /// own paths and the dedicated credential variable.
    argv: Vec<String>,
    /// The one inner call line the helper reads on stdin.
    call_line: String,
    env_clear: bool,
    /// The call's own scratch tree: one call per adapter process, so the
    /// process id names it.
    run: PathBuf,
    home: PathBuf,
    temp: PathBuf,
    vibe_home: PathBuf,
    env: Vec<(String, String)>,
    timeout: Duration,
}

impl LaunchSpec {
    /// The spec for one call. The environment carries the adapter's own
    /// folders and the dedicated credential variable `BYLEAVE_VIBE_API_KEY`;
    /// the key appears nowhere else.
    fn build(settings: &Settings, key: &str, root: &Path) -> LaunchSpec {
        let run = root.join("runs").join(std::process::id().to_string());
        let home = run.join("home");
        let temp = run.join("temp");
        let vibe_home = run.join("vibe-home");
        let helper = temp.join("vibe_helper.py");
        // The call's config flags ride in argv after the helper path (the
        // #122 convention); #123 adds the provider URL as `--base-url <url>`
        // exactly when the setting is present.
        let mut argv = vec![
            helper.display().to_string(),
            "--model".into(),
            settings.model.clone(),
            "--max-tokens".into(),
            settings.max_tokens.to_string(),
            "--timeout-s".into(),
            settings.timeout.as_secs().to_string(),
        ];
        if let Some(url) = &settings.provider_url {
            argv.push("--base-url".into());
            argv.push(url.clone());
        }
        LaunchSpec {
            python: settings.python.clone(),
            argv,
            call_line: String::new(),
            env_clear: true,
            run,
            home: home.clone(),
            temp: temp.clone(),
            vibe_home: vibe_home.clone(),
            env: vec![
                ("HOME".into(), home.display().to_string()),
                ("USERPROFILE".into(), home.display().to_string()),
                ("VIBE_HOME".into(), vibe_home.display().to_string()),
                ("TEMP".into(), temp.display().to_string()),
                ("TMP".into(), temp.display().to_string()),
                (CREDENTIAL_ENV.into(), key.to_owned()),
            ],
            timeout: settings.timeout,
        }
    }

    /// The spec for one call, carrying the inner call line built from the
    /// request (#122's confirmed wire format).
    fn with_call_line(mut self, request: &ModelRequest) -> LaunchSpec {
        self.call_line = wire::inner_call_line(request);
        self
    }
}

/// The launcher boundary (#121, executed in #122): the helper is run behind
/// an injected runner so tests need no Python.
trait Runner {
    /// Run the helper the spec describes and return its whole stdout (the
    /// one reply line the wire mapping then judges), or why the launch
    /// failed.
    fn run(&mut self, spec: &LaunchSpec) -> Result<String, String>;
}

/// Hand the spec to the runner — the launcher boundary.
fn run_helper(spec: &LaunchSpec, runner: &mut dyn Runner) -> Result<String, String> {
    runner.run(spec)
}

/// The Command-backed runner (#122): executes the launch spec — materialize
/// the embedded helper under the call's own temp folder, spawn the pinned
/// interpreter on it with the isolated environment, write the one call line,
/// read one bounded reply line under the timeout with kill/wait, and (on
/// Windows) hold the helper tree in a kill-on-close job object so it dies
/// with the adapter.
struct CommandRunner;

impl Runner for CommandRunner {
    fn run(&mut self, spec: &LaunchSpec) -> Result<String, String> {
        run_command(spec)
    }
}

/// The only ambient variables the helper inherits (#122: "only required
/// system variables") — machine identity a pinned interpreter needs; never
/// user data, credentials or proxy settings.
#[cfg(windows)]
const SYSTEM_VARIABLES: &[&str] = &[
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
];
#[cfg(not(windows))]
const SYSTEM_VARIABLES: &[&str] = &[];

fn system_variables() -> Vec<(String, String)> {
    SYSTEM_VARIABLES
        .iter()
        .filter_map(|name| std::env::var(name).ok().map(|v| ((*name).to_owned(), v)))
        .collect()
}

/// Read a stream to EOF, retaining at most `cap` bytes and reporting whether
/// more arrived (the reply is over the line limit). Keeps draining so the
/// writer never blocks on a full pipe.
fn read_bounded(mut reader: impl Read, cap: usize) -> (Vec<u8>, bool) {
    let mut retained = Vec::new();
    let mut total = 0u64;
    let mut buf = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total += n as u64;
                let take = cap.saturating_sub(retained.len()).min(n);
                retained.extend_from_slice(&buf[..take]);
            }
            Err(_) => break,
        }
    }
    (retained, total > cap as u64)
}

fn run_command(spec: &LaunchSpec) -> Result<String, String> {
    // The call's own scratch tree and the materialized embedded helper.
    for dir in [&spec.home, &spec.temp, &spec.vibe_home] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let helper = spec.temp.join("vibe_helper.py");
    std::fs::write(&helper, HELPER_SOURCE)
        .map_err(|e| format!("could not materialize the helper: {e}"))?;

    // The job object is created before the spawn: if the helper tree cannot
    // be supervised, no helper starts (fail closed).
    #[cfg(windows)]
    let job = job::Job::kill_on_close()?;
    let mut command = std::process::Command::new(&spec.python);
    command.args(&spec.argv);
    if spec.env_clear {
        command.env_clear();
    }
    command
        .envs(spec.env.iter().cloned())
        .envs(system_variables())
        .current_dir(&spec.home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start the helper: {e}"))?;
    // Place the helper in the job immediately after spawn, before the call
    // line is written, so its whole tree is inside; fail closed and reap.
    #[cfg(windows)]
    if let Err(e) = job.assign(child.id()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let result = converse(&mut child, spec);
    // The job handle closes here: any process left in the tree dies with the
    // call (kill-on-close). The call's scratch tree is removed best-effort.
    #[cfg(windows)]
    drop(job);
    let _ = std::fs::remove_dir_all(&spec.run);
    result
}

/// Write the one call line and read the one bounded reply line under the
/// timeout; kill and wait on any overrun. The writer runs on its own thread
/// so a helper that never reads stdin cannot hang the adapter past the
/// timeout.
fn converse(child: &mut std::process::Child, spec: &LaunchSpec) -> Result<String, String> {
    let deadline = Instant::now() + spec.timeout;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let call_line = spec.call_line.clone();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(call_line.as_bytes());
        let _ = stdin.write_all(b"\n");
    });
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (bytes, over_long) = read_bounded(stdout, wire::INNER_REPLY_CAP);
        let _ = tx.send((bytes, over_long));
    });
    let remaining = deadline.saturating_duration_since(Instant::now());
    let (bytes, over_long) = match rx.recv_timeout(remaining) {
        Ok(received) => received,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "the helper overran the timeout of {}s",
                spec.timeout.as_secs()
            ));
        }
    };
    // Reap the child, still bounded by the same deadline.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(
                        "the helper closed its reply but did not exit before the timeout".into(),
                    );
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("could not wait for the helper: {e}"));
            }
        }
    };
    let _ = writer.join();
    if over_long {
        return Err("the helper reply is over the line limit".into());
    }
    if !status.success() {
        return Err(format!("the helper exited with {status} before answering"));
    }
    String::from_utf8(bytes).map_err(|_| "the helper reply is not UTF-8".into())
}

/// The Windows job object that holds the helper tree (#122's child-tree
/// decision, recorded in DECISIONS.md): kill-on-close, so when the adapter
/// exits or is killed, every process in the job — the helper and its
/// grandchildren — is terminated with it.
#[cfg(windows)]
mod job {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    use windows::core::PCWSTR;

    pub struct Job(HANDLE);

    impl Job {
        /// A kill-on-close job: when its last handle closes, every process
        /// assigned to it is terminated.
        pub fn kill_on_close() -> Result<Job, String> {
            unsafe {
                let handle = CreateJobObjectW(None, PCWSTR::null()).map_err(|e| e.message())?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let result = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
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

        /// Place the process in the job — immediately after spawn, before the
        /// call line is written, so the helper's whole tree is inside.
        pub fn assign(&self, pid: u32) -> Result<(), String> {
            unsafe {
                let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)
                    .map_err(|e| format!("could not open the helper process: {}", e.message()))?;
                let result = AssignProcessToJobObject(self.0, process).map_err(|e| {
                    format!(
                        "could not assign the helper to its job object: {}",
                        e.message()
                    )
                });
                let _ = CloseHandle(process);
                result
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // Closing the last handle kills every process still in the job.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// The inner wire format between the adapter and the helper, and the
/// sanitized mapping of the helper's one reply line to the one adapter reply
/// (#122). Pure logic: the runner is injected, so every mapping is proven
/// with zero processes, zero HTTP requests and zero grandchildren.
mod wire {
    use super::*;

    /// The longest inner reply line retained: the protocol's line limit minus
    /// headroom for the outer reply envelope, so the adapter's own reply
    /// stays within what the kernel reads.
    pub const INNER_REPLY_CAP: usize = MAX_LINE_BYTES - 64 * 1024;

    /// The longest error message written back (bounded replies).
    pub const MAX_ERROR_MESSAGE_CHARS: usize = 4096;

    /// The inner call line (#122's confirmed wire format): the request's
    /// system and messages with explicit per-message roles — no tools, no
    /// response_format, no output_schema, no breaks.
    pub fn inner_call_line(request: &ModelRequest) -> String {
        let messages: Vec<Value> = request
            .messages
            .iter()
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect();
        json!({ "system": request.system, "messages": messages }).to_string()
    }

    /// What the helper's whole stdout held: exactly one reply line, or why
    /// not. The one-line protocol is strict — noise around a well-formed
    /// reply is still noise.
    #[derive(Debug, PartialEq, Eq)]
    pub enum HelperOutput {
        /// The one reply line, trimmed of its line ending and trailing space.
        Reply(String),
        /// No line at all (a silent helper, or a crash before answering).
        Missing,
        /// More than one line (noise around a reply, or several replies).
        Multiple,
    }

    pub fn classify_output(stdout: &str) -> HelperOutput {
        let mut lines: Vec<&str> = stdout.split('\n').collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        match lines.len() {
            0 => HelperOutput::Missing,
            1 => HelperOutput::Reply(lines[0].trim_end_matches(['\r', ' ', '\t']).to_owned()),
            _ => HelperOutput::Multiple,
        }
    }

    /// The usage an inner success reply carries (confirmed wire format).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct InnerUsage {
        pub input_tokens: u64,
        pub output_tokens: u64,
        pub total_tokens: u64,
        pub cache_read_tokens: u64,
        pub cache_write_tokens: u64,
        pub reasoning_tokens: u64,
    }

    /// The one inner reply line, parsed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum InnerReply {
        Success {
            text: String,
            finish_reason: String,
            usage: InnerUsage,
        },
        Failure {
            http_status: Option<u64>,
            provider_error: Option<String>,
            message: String,
        },
    }

    fn opt_u64(value: &Value, what: &str) -> Result<Option<u64>, String> {
        match value {
            Value::Null => Ok(None),
            Value::Number(n) => n
                .as_u64()
                .map(Some)
                .ok_or_else(|| format!("{what} is not an unsigned integer")),
            _ => Err(format!("{what} is not an integer or null")),
        }
    }

    fn opt_string(value: &Value, what: &str) -> Result<Option<String>, String> {
        match value {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s.clone())),
            _ => Err(format!("{what} is not a string or null")),
        }
    }

    /// Parse the one inner reply line. Absent optional fields read as null;
    /// wrong types are malformed, never guessed at.
    pub fn parse_inner_reply(line: &str) -> Result<InnerReply, String> {
        let value: Value = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or("the reply line is not a JSON object")?;
        if let Some(error) = object.get("error") {
            let error = error.as_object().ok_or("the error is not an object")?;
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .ok_or("the error has no message string")?;
            let http_status = opt_u64(
                error.get("http_status").unwrap_or(&Value::Null),
                "http_status",
            )?;
            let provider_error = opt_string(
                error.get("provider_error").unwrap_or(&Value::Null),
                "provider_error",
            )?;
            return Ok(InnerReply::Failure {
                http_status,
                provider_error,
                message: message.to_owned(),
            });
        }
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .ok_or("the reply has no text string")?;
        let finish_reason = object
            .get("finish_reason")
            .and_then(Value::as_str)
            .ok_or("the reply has no finish_reason string")?;
        let usage = object
            .get("usage")
            .and_then(Value::as_object)
            .ok_or("the reply has no usage object")?;
        let required = |key: &str| -> Result<u64, String> {
            usage
                .get(key)
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("usage.{key} is required, an unsigned integer"))
        };
        let optional = |key: &str| -> Result<u64, String> {
            Ok(opt_u64(
                usage.get(key).unwrap_or(&Value::Null),
                &format!("usage.{key}"),
            )?
            .unwrap_or(0))
        };
        Ok(InnerReply::Success {
            text: text.to_owned(),
            finish_reason: finish_reason.to_owned(),
            usage: InnerUsage {
                input_tokens: required("input_tokens")?,
                output_tokens: required("output_tokens")?,
                total_tokens: optional("total_tokens")?,
                cache_read_tokens: optional("cache_read_tokens")?,
                cache_write_tokens: optional("cache_write_tokens")?,
                reasoning_tokens: optional("reasoning_tokens")?,
            },
        })
    }

    /// The adapter kind for an inner error reply (#122's binding mapping
    /// table): 401 or `http_unauthorized` → `credential`; `account_limit` →
    /// `usage_limit` (never retried); `connect` → `transport";
    /// `malformed_stream` / `empty_provider_response` → `bad_response`; any
    /// other HTTP status → `http_status`; anything unmapped → `bad_response`.
    pub fn error_kind(http_status: Option<u64>, provider_error: Option<&str>) -> &'static str {
        match (http_status, provider_error) {
            (Some(401), _) | (_, Some("http_unauthorized")) => "credential",
            (_, Some("account_limit")) => "usage_limit",
            (_, Some("connect")) => "transport",
            (_, Some("malformed_stream" | "empty_provider_response")) => "bad_response",
            (Some(_), _) => "http_status",
            (None, _) => "bad_response",
        }
    }

    /// Bound a message to the written-back cap.
    pub fn bounded_message(text: &str) -> String {
        let mut out: String = text.chars().take(MAX_ERROR_MESSAGE_CHARS).collect();
        if text.chars().count() > MAX_ERROR_MESSAGE_CHARS {
            out.push('…');
        }
        out
    }

    /// Remove the credential value from anything the helper echoed, and bound
    /// the result (#122: the credential is scrubbed from helper error echoes
    /// before they reach the kernel).
    pub fn scrub(text: &str, key: &str) -> String {
        let scrubbed = if key.is_empty() {
            text.to_owned()
        } else {
            text.replace(key, "(scrubbed)")
        };
        bounded_message(&scrubbed)
    }

    /// The sanitized settings/messages evidence of the call: what
    /// `Exchange.provider_request` carries — never the credential
    /// environment, never a header. The requested-model fallback is labelled
    /// `model_version_source="requested"`, never provider-reported.
    pub fn request_evidence(settings: &Settings, request: &ModelRequest) -> Value {
        let messages: Vec<Value> = request
            .messages
            .iter()
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect();
        json!({
            "adapter": "byleave-model-vibe",
            "model": settings.model,
            "max_tokens": settings.max_tokens,
            "model_version": settings.model,
            "model_version_source": "requested",
            "system": request.system,
            "messages": messages,
        })
    }

    /// The sanitized result evidence of a reply: the finish reason and the
    /// full usage. `total_tokens` and `reasoning_tokens` ride here as
    /// evidence only — `ModelResponse` has no field for them, and reasoning
    /// tokens are not added to output tokens.
    pub fn result_evidence(finish_reason: &str, usage: &InnerUsage, settings: &Settings) -> Value {
        json!({
            "finish_reason": finish_reason,
            "usage": {
                "input_tokens": usage.input_tokens,
                "output_tokens": usage.output_tokens,
                "total_tokens": usage.total_tokens,
                "cache_read_tokens": usage.cache_read_tokens,
                "cache_write_tokens": usage.cache_write_tokens,
                "reasoning_tokens": usage.reasoning_tokens,
            },
            "model_version": settings.model,
            "model_version_source": "requested",
        })
    }

    /// Map the helper's whole stdout to the one adapter reply (#122's
    /// sanitized mapping). Helper/protocol failures — noise, missing,
    /// multiple, malformed or over-long replies — are bounded `bad_response`
    /// errors; the credential is scrubbed from anything the helper echoed.
    pub fn map_helper_stdout(
        stdout: &str,
        settings: &Settings,
        request: &ModelRequest,
        key: &str,
        latency_ms: u64,
    ) -> AdapterReply {
        let request_ev = || request_evidence(settings, request);
        if stdout.len() > INNER_REPLY_CAP {
            return fail(
                "bad_response",
                "the helper reply is over the line limit".into(),
                Some(request_ev()),
                None,
                latency_ms,
            );
        }
        let line = match classify_output(stdout) {
            HelperOutput::Missing => {
                return fail(
                    "bad_response",
                    "the helper gave no reply line".into(),
                    Some(request_ev()),
                    None,
                    latency_ms,
                );
            }
            HelperOutput::Multiple => {
                return fail(
                    "bad_response",
                    "the helper gave more than one reply line".into(),
                    Some(request_ev()),
                    None,
                    latency_ms,
                );
            }
            HelperOutput::Reply(line) => line,
        };
        match parse_inner_reply(&line) {
            Err(e) => fail(
                "bad_response",
                bounded_message(&format!("the helper reply is malformed: {e}")),
                Some(request_ev()),
                None,
                latency_ms,
            ),
            Ok(InnerReply::Failure {
                http_status,
                provider_error,
                message,
            }) => {
                let kind = error_kind(http_status, provider_error.as_deref());
                let evidence = json!({
                    "error": {
                        "http_status": http_status,
                        "provider_error": provider_error,
                    }
                });
                fail(
                    kind,
                    scrub(&message, key),
                    Some(request_ev()),
                    Some(evidence),
                    latency_ms,
                )
            }
            Ok(InnerReply::Success {
                text,
                finish_reason,
                usage,
            }) => {
                if finish_reason == "content_filter" {
                    return fail(
                        "refusal",
                        "the provider's content filter refused the request".into(),
                        Some(request_ev()),
                        Some(result_evidence(&finish_reason, &usage, settings)),
                        latency_ms,
                    );
                }
                if finish_reason != "stop" && finish_reason != "length" {
                    return fail(
                        "bad_response",
                        bounded_message(&format!(
                            "the helper reply names an unknown finish_reason `{finish_reason}`"
                        )),
                        Some(request_ev()),
                        Some(result_evidence(&finish_reason, &usage, settings)),
                        latency_ms,
                    );
                }
                AdapterReply::Ok {
                    exchange: Exchange {
                        provider_request: request_ev(),
                        provider_response: result_evidence(&finish_reason, &usage, settings),
                        response: ModelResponse {
                            text,
                            stop_reason: finish_reason,
                            model_version: settings.model.clone(),
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            cache_read_tokens: usage.cache_read_tokens,
                            cache_write_tokens: usage.cache_write_tokens,
                            model_requests: Some(1),
                        },
                        latency_ms,
                    },
                }
            }
        }
    }

    /// Answer one call past the credential read: build the launch spec, run
    /// the helper behind the injected runner, and map its stdout (or its
    /// failure) to the one reply. Exactly one run per call — retry is zero.
    pub fn answer_call(
        call: &AdapterCall,
        settings: &Settings,
        key: &str,
        runner: &mut dyn Runner,
    ) -> AdapterReply {
        let spec = LaunchSpec::build(settings, key, &adapter_root()).with_call_line(&call.request);
        let started = Instant::now();
        let result = run_helper(&spec, runner);
        let latency_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(stdout) => map_helper_stdout(&stdout, settings, &call.request, key, latency_ms),
            Err(e) => fail(
                "bad_response",
                bounded_message(&format!("the helper launch failed: {e}")),
                Some(request_evidence(settings, &call.request)),
                None,
                latency_ms,
            ),
        }
    }
}

/// The key on stdin for `set-key`: at most `KEY_CAP` bytes once one trailing
/// CR/LF pair is stripped (the read runs to `KEY_CAP + 3` bytes so an
/// over-long input is seen), then trimmed, non-empty, UTF-8.
fn read_key_from(r: impl Read) -> Result<String, String> {
    let mut buf = Vec::new();
    r.take((KEY_CAP + 3) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read the key: {e}"))?;
    if buf.ends_with(b"\r\n") {
        buf.truncate(buf.len() - 2);
    } else if buf.ends_with(b"\n") || buf.ends_with(b"\r") {
        buf.truncate(buf.len() - 1);
    }
    if buf.len() > KEY_CAP {
        return Err(format!(
            "the key is longer than {} KiB: nothing stored",
            KEY_CAP / 1024
        ));
    }
    let key = String::from_utf8(buf).map_err(|_| "the key is not UTF-8: nothing stored")?;
    let key = key.trim();
    if key.is_empty() {
        return Err("no key on stdin: nothing stored".into());
    }
    Ok(key.to_owned())
}

/// `byleave-model-vibe set-key`: the key on stdin, never in an argument
/// (invariant 13), stored as UTF-8 under this adapter's one fixed entry
/// `byleave/vibe` (#121). The command takes no target argument.
fn set_key() -> Result<(), String> {
    let key = read_key_from(io::stdin().lock())?;
    credential::write(CREDENTIAL, &key).map_err(|e| format!("could not store the key: {e}"))
}

/// The provider URL contract (#123's loopback-only boundary): when present,
/// exactly `http://127.0.0.1:<port>/v1` — scheme `http`, host exactly
/// `127.0.0.1` (a lookalike DNS name such as `127.0.0.1.evil.com` is
/// external and refused), an explicit numeric port, path exactly `/v1`,
/// nothing else. Anything else is a bounded `settings` error and starts no
/// helper, so no external destination can be configured through a call.
/// Returns the URL unchanged when it matches; the parse is the boundary.
fn parse_provider_url(raw: &str) -> Result<String, String> {
    const SHAPE: &str = "settings.provider_url must be exactly http://127.0.0.1:<port>/v1";
    let rest = raw.strip_prefix("http://").ok_or(SHAPE)?;
    let rest = rest.strip_suffix("/v1").ok_or(SHAPE)?;
    let (host, port) = rest.split_once(':').ok_or(SHAPE)?;
    if host != "127.0.0.1" {
        return Err(format!("{SHAPE}: host `{host}` is not exactly 127.0.0.1"));
    }
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{SHAPE}: port `{port}` is not a number"));
    }
    let port: u16 = port.parse().map_err(|_| SHAPE)?;
    if port == 0 {
        return Err(format!("{SHAPE}: port 0 is not connectable"));
    }
    Ok(raw.to_owned())
}

/// The initial settings, parsed and validated once at the boundary:
/// everything the call path needs, already checked.
struct Settings {
    model: String,
    max_tokens: u64,
    python: PathBuf,
    timeout: Duration,
    /// The loopback provider URL (#123), present only when it parsed as
    /// exactly `http://127.0.0.1:<port>/v1`; absent keeps #122's behavior
    /// (the helper answers an error reply, no provider reachable).
    provider_url: Option<String>,
}

impl Settings {
    /// The settings of a call, or what is wrong with them. `python` must be
    /// an absolute path; the interpreter is not required to exist yet.
    fn from_value(s: &Value) -> Result<Settings, String> {
        let model = s["model"]
            .as_str()
            .filter(|m| !m.trim().is_empty())
            .ok_or("settings.model is required, a non-empty string")?;
        let max_tokens = s["max_tokens"]
            .as_u64()
            .filter(|n| (1..=MAX_TOKENS_CAP).contains(n))
            .ok_or("settings.max_tokens must be an integer in 1..=262144")?;
        let python = s["python"]
            .as_str()
            .filter(|p| !p.is_empty())
            .ok_or("settings.python is required, an absolute path")?;
        let python = PathBuf::from(python);
        if !python.is_absolute() {
            return Err(format!(
                "settings.python `{}` is not an absolute path",
                python.display()
            ));
        }
        let timeout_s = match &s["timeout_s"] {
            Value::Null => DEFAULT_TIMEOUT_S,
            v => v
                .as_u64()
                .filter(|n| (1..=MAX_TIMEOUT_S).contains(n))
                .ok_or("settings.timeout_s must be an integer in 1..=3600")?,
        };
        let provider_url = match &s["provider_url"] {
            Value::Null => None,
            Value::String(url) => Some(parse_provider_url(url)?),
            _ => return Err("settings.provider_url must be a string".into()),
        };
        Ok(Settings {
            model: model.to_owned(),
            max_tokens,
            python,
            timeout: Duration::from_secs(timeout_s),
            provider_url,
        })
    }
}

#[cfg(windows)]
mod credential {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// Read the entry's blob as the key: UTF-8, as `set-key` writes it, or
    /// UTF-16LE, as `cmdkey /generic` writes it (#88).
    pub fn read(target: &str) -> Result<String, String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let key = super::blob_text(bytes);
            CredFree(cred as *const _);
            key
        }
    }

    /// Store `secret` as UTF-8 under the adapter's fixed entry, as
    /// `byleave-model-chat set-key` does (#88, #121).
    pub fn write(target: &str, secret: &str) -> Result<(), String> {
        let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let mut blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0).map_err(|e| e.message()) }
    }
}

#[cfg(not(windows))]
mod credential {
    pub fn read(_target: &str) -> Result<String, String> {
        Err("credential storage is only implemented on Windows so far (D-26)".into())
    }
    pub fn write(_target: &str, _secret: &str) -> Result<(), String> {
        Err("credential storage is only implemented on Windows so far (D-26)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use by_your_leave_protocol::{Message, ModelRequest, PROTOCOL_VERSION, Speaker};
    use serde_json::json;

    fn call_line(protocol: u32, settings: Value) -> String {
        let call = AdapterCall {
            protocol,
            settings,
            request: ModelRequest {
                system: "Be brief.".into(),
                messages: vec![Message {
                    role: Speaker::User,
                    content: "List the files.".into(),
                    breaks: vec![],
                }],
                output_schema: Some(json!({ "type": "object" })),
            },
        };
        serde_json::to_string(&call).unwrap()
    }

    fn error_kind(reply: &AdapterReply) -> &str {
        match reply {
            AdapterReply::Error { error } => &error.kind,
            AdapterReply::Ok { .. } => panic!("expected an error reply, got Ok"),
        }
    }

    /// Done when: "Malformed JSON … return[s a] bounded `settings` error".
    #[test]
    fn malformed_json_is_a_bounded_settings_error() {
        let reply = reply_for("this is not json");
        assert_eq!(error_kind(&reply), "settings");
    }

    /// Done when: "an unsupported protocol returns a bounded `protocol`
    /// error, matching the existing adapters".
    #[test]
    fn an_unsupported_protocol_is_a_bounded_protocol_error() {
        let reply = reply_for(&call_line(PROTOCOL_VERSION + 1, json!({})));
        assert_eq!(error_kind(&reply), "protocol");
    }

    // -- The initial settings (piece c) ------------------------------------

    /// An absolute interpreter path on this platform; existence is not
    /// required at settings time.
    fn absolute_python() -> String {
        if cfg!(windows) {
            r"C:\Python312\python.exe".into()
        } else {
            "/usr/bin/python3".into()
        }
    }

    fn valid_settings() -> Value {
        json!({
            "model": "mistral-large-4-0",
            "max_tokens": 4096,
            "python": absolute_python(),
            "timeout_s": 5
        })
    }

    /// Done when: "`model`, `max_tokens`, and `python` are required;
    /// `timeout_s` is optional, defaults to 120 when absent, and when present
    /// must be an integer in 1..=3600."
    #[test]
    fn valid_settings_parse_with_every_field() {
        let s = Settings::from_value(&valid_settings()).expect("valid settings");
        assert_eq!(s.model, "mistral-large-4-0");
        assert_eq!(s.max_tokens, 4096);
        assert_eq!(s.python, PathBuf::from(absolute_python()));
        assert_eq!(s.timeout, Duration::from_secs(5));
    }

    /// Done when: "`timeout_s` … defaults to 120 when absent".
    #[test]
    fn a_missing_timeout_s_defaults_to_120() {
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("timeout_s");
        let s = Settings::from_value(&settings).expect("valid settings");
        assert_eq!(s.timeout, Duration::from_secs(120));
        // The bounds of the named range are accepted.
        for timeout_s in [1u64, 3600] {
            let mut settings = valid_settings();
            settings["timeout_s"] = json!(timeout_s);
            assert!(Settings::from_value(&settings).is_ok(), "{timeout_s}");
        }
    }

    /// Done when: "`model` [is] required", a non-empty string.
    #[test]
    fn a_missing_or_empty_model_is_refused() {
        for bad in [Value::Null, json!(""), json!("   "), json!(42)] {
            let mut settings = valid_settings();
            settings["model"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "model {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("model");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when: "`max_tokens` [is] required", a positive integer.
    #[test]
    fn a_missing_or_non_positive_max_tokens_is_refused() {
        for bad in [Value::Null, json!(0), json!(-5), json!(1.5), json!("4096")] {
            let mut settings = valid_settings();
            settings["max_tokens"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "max_tokens {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("max_tokens");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when (refined 2026-12-22): "`max_tokens` as an integer in
    /// 1..=262144" — the upper bound #121 left unnamed, above every Mistral
    /// context window so it never binds a legitimate call.
    #[test]
    fn a_max_tokens_above_262144_is_refused() {
        for bad in [json!(262145u64), json!(1u64 << 40)] {
            let mut settings = valid_settings();
            settings["max_tokens"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "max_tokens {bad} was accepted"
            );
        }
        // The bounds of the named range are accepted.
        for ok in [1u64, 262144] {
            let mut settings = valid_settings();
            settings["max_tokens"] = json!(ok);
            assert!(Settings::from_value(&settings).is_ok(), "{ok}");
        }
    }

    /// Done when: "`python` [is] required", an absolute path (existence not
    /// required at settings time).
    #[test]
    fn a_missing_empty_or_relative_python_is_refused() {
        for bad in [
            Value::Null,
            json!(""),
            json!("python.exe"),
            json!("bin/python"),
        ] {
            let mut settings = valid_settings();
            settings["python"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "python {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("python");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when: "`timeout_s` … when present must be an integer in
    /// 1..=3600" — zero, negatives, values above the bound and non-integers
    /// are outside it.
    #[test]
    fn a_timeout_s_outside_1_to_3600_is_refused() {
        for bad in [
            json!(0),
            json!(-5),
            json!(3601),
            json!(1u64 << 40),
            json!(1.5),
            json!("120"),
        ] {
            let mut settings = valid_settings();
            settings["timeout_s"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "timeout_s {bad} was accepted"
            );
        }
    }

    /// Done when: "invalid initial settings return bounded `settings`
    /// errors" — the call path answers a bad-settings call with one, before
    /// anything else is tried.
    #[test]
    fn a_call_with_bad_settings_is_a_bounded_settings_error() {
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("model");
        let reply = reply_for(&call_line(PROTOCOL_VERSION, settings));
        assert_eq!(error_kind(&reply), "settings");
    }

    // -- The provider URL (#123's loopback contract) -------------------------

    /// Done when: "When `settings.provider_url` is present it must be exactly
    /// `http://127.0.0.1:<port>/v1` — scheme `http`, host exactly `127.0.0.1`,
    /// any port, path `/v1`" — a loopback URL of that exact shape is accepted
    /// and carried, and the setting is optional (absent reads as None, so the
    /// #121/#122 call shapes keep working).
    #[test]
    fn a_loopback_provider_url_of_the_exact_shape_is_accepted() {
        for url in [
            "http://127.0.0.1:8137/v1",
            "http://127.0.0.1:1/v1",
            "http://127.0.0.1:65535/v1",
        ] {
            let mut settings = valid_settings();
            settings["provider_url"] = json!(url);
            let s = Settings::from_value(&settings).expect("a loopback provider_url");
            assert_eq!(s.provider_url.as_deref(), Some(url), "{url}");
        }
        // Absent (and explicit null) reads as no provider URL.
        let s = Settings::from_value(&valid_settings()).expect("valid settings");
        assert_eq!(s.provider_url, None);
        let mut settings = valid_settings();
        settings["provider_url"] = Value::Null;
        assert_eq!(
            Settings::from_value(&settings)
                .expect("null reads as absent")
                .provider_url,
            None
        );
    }

    /// Done when: "anything else (including lookalike hosts such as
    /// `127.0.0.1.evil.com`) is a bounded `settings` error and starts no
    /// helper" — every deviation from the exact shape is refused at the
    /// settings boundary: a different scheme, a different or lookalike host,
    /// a missing or malformed port, a different path, extra URL parts, and
    /// non-string values.
    #[test]
    fn a_provider_url_outside_the_exact_loopback_shape_is_refused() {
        for bad in [
            "https://api.mistral.ai/v1",
            "https://127.0.0.1:8137/v1",
            "http://192.168.1.20:8000/v1",
            "http://example.com/v1",
            "http://127.0.0.1.evil.com/v1",
            "http://localhost:8137/v1",
            "http://[::1]:8137/v1",
            "http://127.0.0.1:8137",
            "http://127.0.0.1:8137/v1/",
            "http://127.0.0.1:8137/v1?x=1",
            "http://127.0.0.1:8137/v1#frag",
            "http://127.0.0.1/v1",
            "http://127.0.0.1:/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:65536/v1",
            "http://127.0.0.1:+8137/v1",
            "http://127.0.0.1:81:37/v1",
            "http://user@127.0.0.1:8137/v1",
            "HTTP://127.0.0.1:8137/v1",
            "not a url",
            "",
        ] {
            let mut settings = valid_settings();
            settings["provider_url"] = json!(bad);
            assert!(
                Settings::from_value(&settings).is_err(),
                "provider_url {bad:?} was accepted"
            );
        }
        for bad in [json!(42), json!(true), json!(["http://127.0.0.1:8137/v1"])] {
            let mut settings = valid_settings();
            settings["provider_url"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "provider_url {bad} was accepted"
            );
        }
    }

    /// Done when: a refused provider URL "is a bounded `settings` error and
    /// starts no helper" — the call path answers it before the credential
    /// read and before anything is launched.
    #[test]
    fn a_call_with_a_bad_provider_url_is_a_bounded_settings_error() {
        let mut settings = valid_settings();
        settings["provider_url"] = json!("https://api.mistral.ai/v1");
        let reply = reply_for(&call_line(PROTOCOL_VERSION, settings));
        assert_eq!(error_kind(&reply), "settings");
    }

    /// Done when: "Pass it to the helper as `--base-url <url>` in argv after
    /// the helper path (the #122 argv convention)" — the launch spec carries
    /// the flag exactly when the setting is present, and never otherwise.
    #[test]
    fn the_launch_spec_passes_the_provider_url_as_base_url_after_the_helper_path() {
        let root = if cfg!(windows) {
            std::path::Path::new(r"C:\byleave-test\vibe")
        } else {
            std::path::Path::new("/tmp/byleave-test/vibe")
        };
        let mut settings = valid_settings();
        settings["provider_url"] = json!("http://127.0.0.1:8137/v1");
        let settings = Settings::from_value(&settings).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", root);
        assert!(spec.argv[0].ends_with("vibe_helper.py"), "{:?}", spec.argv);
        let flag = spec
            .argv
            .windows(2)
            .position(|w| w == ["--base-url", "http://127.0.0.1:8137/v1"])
            .expect("the provider URL rides as --base-url <url>");
        assert!(
            flag >= 1,
            "the flag follows the helper path: {:?}",
            spec.argv
        );

        // Absent: the #122 argv is unchanged, no --base-url.
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", root);
        assert!(
            !spec.argv.iter().any(|a| a == "--base-url"),
            "no provider_url means no --base-url: {:?}",
            spec.argv
        );
    }

    // -- The key on stdin for `set-key` (piece d) ---------------------------

    /// Done when: "It reads a trimmed nonempty key from stdin".
    #[test]
    fn the_key_is_trimmed_and_one_trailing_line_ending_is_stripped() {
        assert_eq!(
            read_key_from(&b"  sk-fake-key  \r\n"[..]).as_deref(),
            Ok("sk-fake-key")
        );
        assert_eq!(
            read_key_from(&b"sk-fake-key\n"[..]).as_deref(),
            Ok("sk-fake-key")
        );
        assert_eq!(
            read_key_from(&b"sk-fake-key"[..]).as_deref(),
            Ok("sk-fake-key")
        );
    }

    /// Done when: "a trimmed nonempty key" — an empty or blank key is
    /// rejected.
    #[test]
    fn an_empty_or_blank_key_is_rejected() {
        for input in [&b""[..], &b"   \r\n"[..], &b"\n"[..]] {
            assert!(read_key_from(input).is_err(), "{input:?} was accepted");
        }
    }

    /// Done when: "capped at 64 KiB", the cap applied to the key after
    /// stripping one trailing CR/LF pair.
    #[test]
    fn the_key_is_capped_at_64_kib() {
        let exact = vec![b'a'; KEY_CAP];
        assert_eq!(
            read_key_from(&exact[..]).unwrap().len(),
            KEY_CAP,
            "a 64 KiB key is within the cap"
        );
        // 64 KiB plus the CR/LF pair stripped before the cap is applied.
        let mut with_ending = exact.clone();
        with_ending.extend_from_slice(b"\r\n");
        assert_eq!(read_key_from(&with_ending[..]).unwrap().len(), KEY_CAP);
        // One byte over, with or without a line ending, is rejected.
        let mut over = exact.clone();
        over.push(b'a');
        assert!(read_key_from(&over[..]).is_err());
        let mut over_with_ending = over.clone();
        over_with_ending.extend_from_slice(b"\r\n");
        assert!(read_key_from(&over_with_ending[..]).is_err());
        // Far over: the read itself is capped, and the overflow is seen.
        let far_over = vec![b'a'; KEY_CAP + 100];
        assert!(read_key_from(&far_over[..]).is_err());
    }

    /// The key is stored as UTF-8, so a key that is not UTF-8 is rejected.
    #[test]
    fn a_key_that_is_not_utf8_is_rejected() {
        assert!(read_key_from(&[0xff, 0xfe, 0xfd][..]).is_err());
    }

    // -- The credential blob and the launch spec (pieces e, f) --------------

    /// #88: a key stored as UTF-8 (by `set-key`) or as UTF-16LE (by
    /// `cmdkey /generic`) reads back the same.
    #[test]
    fn a_key_stored_as_utf8_or_utf16_reads_back_the_same() {
        let key = "sk-fake-1234";
        assert_eq!(blob_text(key.as_bytes()).as_deref(), Ok(key));
        let wide: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(blob_text(&wide).as_deref(), Ok(key));
        assert!(blob_text(&[0xff, 0xfe, 0xfd]).is_err());
        assert!(blob_text(b"").is_err());
    }

    /// Done when: the launcher boundary "specifies `Command::env_clear()`, an
    /// absolute `settings.python`, adapter-owned home/temp paths, a dedicated
    /// credential variable (`BYLEAVE_VIBE_API_KEY`), timeout" — and #122 adds
    /// the adapter-owned `VIBE_HOME`, the per-call scratch tree and the
    /// helper argv.
    #[test]
    fn the_launch_spec_carries_the_isolated_environment() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let root = if cfg!(windows) {
            std::path::Path::new(r"C:\byleave-test\vibe")
        } else {
            std::path::Path::new("/tmp/byleave-test/vibe")
        };
        let spec = LaunchSpec::build(&settings, "sk-fake-key", root);
        // One call per adapter process, so the process id names the call's
        // own scratch tree under the adapter's root.
        let run = root.join("runs").join(std::process::id().to_string());
        assert!(spec.env_clear, "the environment is built from nothing");
        assert_eq!(spec.python, PathBuf::from(absolute_python()));
        assert!(spec.python.is_absolute());
        assert_eq!(spec.run, run);
        assert_eq!(spec.home, run.join("home"));
        assert_eq!(spec.temp, run.join("temp"));
        assert_eq!(spec.vibe_home, run.join("vibe-home"));
        assert_eq!(spec.timeout, Duration::from_secs(5));
        let env: std::collections::HashMap<_, _> = spec.env.iter().cloned().collect();
        assert_eq!(env[CREDENTIAL_ENV], "sk-fake-key");
        assert_eq!(env["HOME"], spec.home.display().to_string());
        assert_eq!(env["USERPROFILE"], spec.home.display().to_string());
        assert_eq!(env["VIBE_HOME"], spec.vibe_home.display().to_string());
        assert_eq!(env["TEMP"], spec.temp.display().to_string());
        assert_eq!(env["TMP"], spec.temp.display().to_string());
        // Nothing else rides along: no inherited variable.
        assert_eq!(
            env.len(),
            6,
            "the environment carries only our own: {env:?}"
        );
        // argv: the materialized helper, then the call's config flags (the
        // confirmed inner call line carries only system and messages, and the
        // launch environment is restricted, so the config rides in argv).
        assert!(spec.argv[0].ends_with("vibe_helper.py"), "{:?}", spec.argv);
        assert!(
            spec.argv
                .windows(2)
                .any(|w| w == ["--model", "mistral-large-4-0"]),
            "{:?}",
            spec.argv
        );
        assert!(
            spec.argv.windows(2).any(|w| w == ["--max-tokens", "4096"]),
            "{:?}",
            spec.argv
        );
        assert!(
            spec.argv.windows(2).any(|w| w == ["--timeout-s", "5"]),
            "{:?}",
            spec.argv
        );
    }

    /// Done when: the spec carries the one inner call line the helper reads
    /// on stdin — the request's system and messages with explicit roles.
    #[test]
    fn the_spec_carries_the_inner_call_line_for_the_call() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", std::path::Path::new("root"))
            .with_call_line(&test_request());
        assert!(spec.call_line.contains("\"system\":\"Be brief.\""));
        assert!(spec.call_line.contains("\"role\":\"user\""));
        assert!(spec.call_line.contains("\"role\":\"assistant\""));
        assert!(!spec.call_line.contains("output_schema"));
    }

    /// A fake runner: it records the spec it was handed and gives a fixed
    /// answer. No Python, no process.
    struct FakeRunner {
        seen: Option<LaunchSpec>,
        calls: usize,
        answer: Result<String, String>,
    }

    impl Runner for FakeRunner {
        fn run(&mut self, spec: &LaunchSpec) -> Result<String, String> {
            self.calls += 1;
            self.seen = Some(spec.clone());
            self.answer.clone()
        }
    }

    /// Done when: "The launcher boundary is expressed behind an injected
    /// runner so tests need no Python" — the spec reaches the runner whole,
    /// and the runner's answer (or failure) is what the call gets.
    #[test]
    fn the_spec_reaches_the_runner_whole() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", std::path::Path::new("root"));
        let mut fake = FakeRunner {
            seen: None,
            calls: 0,
            answer: Ok("helper reply".into()),
        };
        let out = run_helper(&spec, &mut fake).expect("the fake answers");
        assert_eq!(out, "helper reply");
        assert_eq!(fake.calls, 1);
        let seen = fake.seen.expect("the runner was handed the spec");
        assert_eq!(seen.python, spec.python);
        assert!(seen.env_clear);
        assert_eq!(seen.home, spec.home);
        assert_eq!(seen.temp, spec.temp);
        assert_eq!(seen.timeout, spec.timeout);
        assert_eq!(
            seen.env
                .iter()
                .find(|(k, _)| k == CREDENTIAL_ENV)
                .map(|(_, v)| v.as_str()),
            Some("sk-fake-key")
        );
        // A runner's failure is passed through.
        let mut fake = FakeRunner {
            seen: None,
            calls: 0,
            answer: Err("no helper".into()),
        };
        assert_eq!(run_helper(&spec, &mut fake).unwrap_err(), "no helper");
        assert_eq!(fake.calls, 1);
    }

    // -- The embedded helper's internal lines (piece: python/vibe_helper.py) --
    //
    // The functional tests drive the real binary with a compiled stand-in, so
    // the helper's own lines are proven here, on the embedded source. No real
    // Python execution is part of this suite (the pinned interpreter arrives
    // in #123); behavioral proof with an injected `complete` stand-in against
    // the pinned harness lands with #123. These check substance markers, not
    // wording.

    /// Done when: "The helper passes `api_style=\"openai\"` explicitly and
    /// re-verifies it against the pinned harness signature. #120 relied on the
    /// default and recorded that correction; production must not repeat the
    /// omission."
    #[test]
    fn the_helper_passes_api_style_openai_explicitly_and_reverifies_the_signature() {
        assert!(
            HELPER_SOURCE.contains("\"api_style\": \"openai\""),
            "the helper passes api_style=\"openai\" explicitly, not by default"
        );
        assert!(
            HELPER_SOURCE.contains("inspect.signature"),
            "the helper re-verifies the pinned harness signature before relying on it"
        );
    }

    /// Done when: "`LocalRuntimeAdapterConfig` uses `backend=\"generic\"`,
    /// `api_style=\"openai\"`, the configured provider URL, required
    /// `max_tokens`, `retry_max_elapsed_time_s=0`, `retry_max_time_with_sleep_s=0`,
    /// `base_env=lambda: {}`, `process_authority=\"disabled\"`, and
    /// `follow_redirects=False`. No inner `SharedCompletionBudget` is used by
    /// default."
    #[test]
    fn the_helper_config_is_the_settled_generic_shape() {
        for marker in [
            "\"backend\": \"generic\"",
            "\"retry_max_elapsed_time_s\": 0",
            "\"retry_max_time_with_sleep_s\": 0",
            "lambda: {}",
            "\"process_authority\": \"disabled\"",
            "follow_redirects",
            "False",
            "\"completion_budget\": None",
            "max_tokens",
            "base_url",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper config carries {marker}"
            );
        }
        assert!(
            !HELPER_SOURCE.contains("SharedCompletionBudget("),
            "no inner SharedCompletionBudget is constructed"
        );
    }

    /// Done when: "The helper constructs an explicit
    /// `ProviderCredentialSnapshot` from the dedicated variable, removes that
    /// variable from its own environment after reading, and never prints or
    /// serializes it. `revision` has documented semantics; no credential hash
    /// or header enters provider evidence."
    #[test]
    fn the_helper_takes_the_credential_from_the_dedicated_variable_only() {
        for marker in [
            "BYLEAVE_VIBE_API_KEY",
            "ProviderCredentialSnapshot(",
            "os.environ.pop",
            "revision",
            "def scrub",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's credential handling carries {marker}"
            );
        }
        assert!(
            !HELPER_SOURCE.contains("hashlib"),
            "no credential hash is derived"
        );
    }

    /// Done when: "`AdapterCall.request.system` and `messages` map to explicit
    /// `RustSystemMessage`/`RustUserMessage`/`RustAssistantMessage` values
    /// without CLI flattening. The provider call receives no tools or tool
    /// definitions."
    #[test]
    fn the_helper_maps_explicit_role_messages_and_calls_the_utility_completion() {
        for marker in [
            "RustSystemMessage",
            "RustUserMessage",
            "RustAssistantMessage",
            "execute_utility_completion",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's call path carries {marker}"
            );
        }
    }

    /// Done when: "`python/vibe_helper.py` … reads one call line and writes
    /// one reply line" — a bounded read of the one call line and a single
    /// JSON reply line on stdout.
    #[test]
    fn the_helper_speaks_the_bounded_one_line_wire_format() {
        for marker in ["stdin.buffer.read", "json.dumps", "json.loads"] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's wire format carries {marker}"
            );
        }
    }

    // -- The inner wire format and the sanitized mapping (#122) -------------

    use super::wire::{
        HelperOutput, INNER_REPLY_CAP, InnerReply, InnerUsage, MAX_ERROR_MESSAGE_CHARS,
        answer_call, classify_output, error_kind as inner_error_kind, inner_call_line,
        map_helper_stdout, parse_inner_reply, request_evidence, result_evidence, scrub,
    };

    /// A request with both roles, a break and an output schema: everything
    /// the inner call line must NOT flatten or leak.
    fn test_request() -> ModelRequest {
        ModelRequest {
            system: "Be brief.".into(),
            messages: vec![
                Message {
                    role: Speaker::User,
                    content: "first question".into(),
                    breaks: vec![],
                },
                Message {
                    role: Speaker::Assistant,
                    content: "first answer".into(),
                    breaks: vec![3],
                },
                Message {
                    role: Speaker::User,
                    content: "second question".into(),
                    breaks: vec![],
                },
            ],
            output_schema: Some(json!({ "type": "object" })),
        }
    }

    fn test_settings() -> Settings {
        Settings::from_value(&valid_settings()).expect("valid settings")
    }

    fn test_call() -> AdapterCall {
        AdapterCall {
            protocol: PROTOCOL_VERSION,
            settings: valid_settings(),
            request: test_request(),
        }
    }

    fn ok_exchange(reply: &AdapterReply) -> &Exchange {
        match reply {
            AdapterReply::Ok { exchange } => exchange,
            other => panic!("expected an Ok reply, got {other:?}"),
        }
    }

    fn err_of(reply: &AdapterReply) -> &AdapterError {
        match reply {
            AdapterReply::Error { error } => error,
            other => panic!("expected an error reply, got {other:?}"),
        }
    }

    /// Done when (confirmed inner wire format): the call line is
    /// `{"system": …, "messages": [{"role": "user"|"assistant", "content":
    /// …}]}` — explicit per-message roles, no tools, no response_format, no
    /// output_schema, no breaks.
    #[test]
    fn the_inner_call_line_carries_explicit_roles_and_nothing_else() {
        let line = inner_call_line(&test_request());
        assert!(!line.contains('\n'), "one line: {line:?}");
        let v: Value = serde_json::from_str(&line).expect("one JSON line");
        assert_eq!(v["system"].as_str(), Some("Be brief."));
        let messages = v["messages"].as_array().expect("a messages array");
        assert_eq!(messages.len(), 3, "every message arrives");
        let roles: Vec<&str> = messages
            .iter()
            .map(|m| m["role"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            roles,
            ["user", "assistant", "user"],
            "explicit roles, in order"
        );
        assert_eq!(messages[1]["content"].as_str(), Some("first answer"));
        for absent in [
            "\"tools\"",
            "\"response_format\"",
            "\"output_schema\"",
            "\"breaks\"",
        ] {
            assert!(
                !line.contains(absent),
                "no {absent} on the inner call line: {line}"
            );
        }
    }

    /// The one-line protocol is strict: exactly one reply line, whatever else
    /// the helper writes.
    #[test]
    fn the_helper_output_is_classified_as_strictly_one_line() {
        assert!(matches!(classify_output(""), HelperOutput::Missing));
        assert!(matches!(
            classify_output("{\"a\":1}\n"),
            HelperOutput::Reply(ref l) if l == "{\"a\":1}"
        ));
        assert!(matches!(
            classify_output("{\"a\":1}"),
            HelperOutput::Reply(ref l) if l == "{\"a\":1}"
        ));
        assert!(matches!(
            classify_output("{\"a\":1}\r\n"),
            HelperOutput::Reply(ref l) if l == "{\"a\":1}"
        ));
        assert!(matches!(
            classify_output("noise\n{\"a\":1}\n"),
            HelperOutput::Multiple
        ));
        assert!(matches!(
            classify_output("{\"a\":1}\n{\"b\":2}\n"),
            HelperOutput::Multiple
        ));
        assert!(matches!(
            classify_output("{\"a\":1}\n\n"),
            HelperOutput::Multiple
        ));
    }

    /// The inner success reply parses with the full usage and with only the
    /// required fields (the optional ones read as zero).
    #[test]
    fn the_inner_success_reply_parses_with_full_and_minimal_usage() {
        let full = parse_inner_reply("{\"text\":\"hi\",\"finish_reason\":\"stop\",\"usage\":{\"input_tokens\":11,\"output_tokens\":7,\"total_tokens\":18,\"cache_read_tokens\":3,\"cache_write_tokens\":2,\"reasoning_tokens\":5}}")
            .expect("the full success reply parses");
        let InnerReply::Success {
            text,
            finish_reason,
            usage,
        } = full
        else {
            panic!("expected a success reply")
        };
        assert_eq!(text, "hi");
        assert_eq!(finish_reason, "stop");
        assert_eq!(
            usage,
            InnerUsage {
                input_tokens: 11,
                output_tokens: 7,
                total_tokens: 18,
                cache_read_tokens: 3,
                cache_write_tokens: 2,
                reasoning_tokens: 5,
            }
        );

        let minimal = parse_inner_reply(
            "{\"text\":\"hi\",\"finish_reason\":\"length\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}",
        )
        .expect("the minimal success reply parses");
        let InnerReply::Success { usage, .. } = minimal else {
            panic!("expected a success reply")
        };
        assert_eq!(usage.total_tokens, 0);
        assert_eq!(usage.cache_read_tokens, 0);
        assert_eq!(usage.reasoning_tokens, 0);
    }

    /// The inner error reply parses with values, with nulls, and with the
    /// optional fields absent (the shape a foreign JSON error leaves them).
    #[test]
    fn the_inner_error_reply_parses_with_nulls_and_absent_optionals() {
        assert_eq!(
            parse_inner_reply(
                "{\"error\":{\"http_status\":429,\"provider_error\":\"account_limit\",\"message\":\"weekly limit\"}}"
            )
            .expect("the error reply parses"),
            InnerReply::Failure {
                http_status: Some(429),
                provider_error: Some("account_limit".into()),
                message: "weekly limit".into(),
            }
        );
        assert_eq!(
            parse_inner_reply("{\"error\":{\"message\":\"bad call\"}}")
                .expect("absent optionals read as null"),
            InnerReply::Failure {
                http_status: None,
                provider_error: None,
                message: "bad call".into(),
            }
        );
        assert_eq!(
            parse_inner_reply(
                "{\"error\":{\"http_status\":null,\"provider_error\":null,\"message\":\"m\"}}"
            )
            .expect("nulls read as None"),
            InnerReply::Failure {
                http_status: None,
                provider_error: None,
                message: "m".into(),
            }
        );
    }

    /// A malformed inner reply is refused, not guessed at.
    #[test]
    fn a_malformed_inner_reply_is_refused() {
        for bad in [
            "this is not json",
            "42",
            "\"a string\"",
            "{\"text\":\"hi\"}",
            "{\"text\":\"hi\",\"finish_reason\":\"stop\"}",
            "{\"text\":\"hi\",\"finish_reason\":\"stop\",\"usage\":{}}",
            "{\"text\":\"hi\",\"finish_reason\":\"stop\",\"usage\":{\"input_tokens\":\"many\",\"output_tokens\":1}}",
            "{\"error\":\"a string\"}",
            "{\"error\":{\"http_status\":\"401\",\"message\":\"m\"}}",
            "{\"error\":{\"provider_error\":5,\"message\":\"m\"}}",
            "{\"error\":{\"http_status\":401}}",
            "{\"foo\":1}",
        ] {
            assert!(parse_inner_reply(bad).is_err(), "{bad} was accepted");
        }
    }

    /// The binding mapping table (#120, inlined in #122): every row.
    #[test]
    fn the_inner_error_maps_to_the_settled_kinds() {
        assert_eq!(inner_error_kind(Some(401), None), "credential");
        assert_eq!(
            inner_error_kind(None, Some("http_unauthorized")),
            "credential"
        );
        assert_eq!(
            inner_error_kind(Some(401), Some("http_unauthorized")),
            "credential"
        );
        assert_eq!(
            inner_error_kind(Some(429), Some("account_limit")),
            "usage_limit"
        );
        assert_eq!(inner_error_kind(Some(429), None), "http_status");
        assert_eq!(inner_error_kind(Some(500), None), "http_status");
        assert_eq!(inner_error_kind(None, Some("connect")), "transport");
        assert_eq!(
            inner_error_kind(None, Some("malformed_stream")),
            "bad_response"
        );
        assert_eq!(
            inner_error_kind(None, Some("empty_provider_response")),
            "bad_response"
        );
        assert_eq!(inner_error_kind(None, None), "bad_response");
        assert_eq!(
            inner_error_kind(None, Some("something_else")),
            "bad_response"
        );
    }

    /// Done when: the credential is scrubbed from helper error echoes and
    /// every message is bounded.
    #[test]
    fn the_credential_is_scrubbed_and_messages_are_bounded() {
        assert_eq!(
            scrub("provider echoed sk-fake-key here", "sk-fake-key"),
            "provider echoed (scrubbed) here"
        );
        assert_eq!(scrub("no key here", ""), "no key here");
        let long = "x".repeat(MAX_ERROR_MESSAGE_CHARS + 100);
        assert_eq!(
            scrub(&long, "").chars().count(),
            MAX_ERROR_MESSAGE_CHARS + 1,
            "bounded, plus the ellipsis"
        );
    }

    /// Done when: the sanitized evidence names the requested model with
    /// `model_version_source="requested"` and carries the usage fields as
    /// evidence only.
    #[test]
    fn the_evidence_is_sanitized_and_labels_the_requested_fallback() {
        let settings = test_settings();
        let request_ev = request_evidence(&settings, &test_request()).to_string();
        assert!(request_ev.contains("mistral-large-4-0"), "{request_ev}");
        assert!(
            request_ev.contains("\"model_version_source\":\"requested\""),
            "{request_ev}"
        );
        assert!(request_ev.contains("Be brief."), "{request_ev}");
        assert!(
            !request_ev.to_lowercase().contains("authorization"),
            "{request_ev}"
        );

        let usage = InnerUsage {
            input_tokens: 11,
            output_tokens: 7,
            total_tokens: 18,
            cache_read_tokens: 3,
            cache_write_tokens: 2,
            reasoning_tokens: 5,
        };
        let result_ev = result_evidence("stop", &usage, &settings).to_string();
        assert!(result_ev.contains("\"total_tokens\":18"), "{result_ev}");
        assert!(result_ev.contains("\"reasoning_tokens\":5"), "{result_ev}");
        assert!(
            result_ev.contains("\"model_version_source\":\"requested\""),
            "{result_ev}"
        );
    }

    /// The stand-in's well-formed success line.
    const SUCCESS_LINE: &str = "{\"text\":\"Hello from the stand-in\",\"finish_reason\":\"stop\",\"usage\":{\"input_tokens\":11,\"output_tokens\":7,\"total_tokens\":18,\"cache_read_tokens\":3,\"cache_write_tokens\":2,\"reasoning_tokens\":5}}";

    /// Done when: `UtilityReply.text`, `usage` and `finish_reason` map to
    /// `ModelResponse` — input/output tokens to the corresponding fields,
    /// cache-read/cache-write fields, reasoning tokens as provider evidence
    /// (not added to output tokens), `model_requests=1`, stop preserved;
    /// `total_tokens` as sanitized provider evidence only.
    #[test]
    fn a_well_formed_helper_reply_maps_to_the_model_response() {
        let reply = map_helper_stdout(
            SUCCESS_LINE,
            &test_settings(),
            &test_request(),
            "sk-fake-key",
            12,
        );
        let exchange = ok_exchange(&reply);
        let r = &exchange.response;
        assert_eq!(r.text, "Hello from the stand-in");
        assert_eq!(r.input_tokens, 11);
        assert_eq!(r.output_tokens, 7);
        assert_eq!(r.cache_read_tokens, 3);
        assert_eq!(r.cache_write_tokens, 2);
        assert_eq!(r.model_requests, Some(1));
        assert_eq!(r.stop_reason, "stop");
        assert_eq!(r.model_version, "mistral-large-4-0");
        assert_eq!(exchange.latency_ms, 12);
        let evidence = format!(
            "{}{}",
            exchange.provider_request, exchange.provider_response
        );
        assert!(evidence.contains("\"reasoning_tokens\":5"), "{evidence}");
        assert!(evidence.contains("\"total_tokens\":18"), "{evidence}");
        assert!(
            evidence.contains("\"model_version_source\":\"requested\""),
            "{evidence}"
        );
        // total_tokens is evidence only: the protocol shape does not change.
        let response = serde_json::to_string(&exchange.response).expect("serialize");
        assert!(!response.contains("total_tokens"), "{response}");
        // The credential appears nowhere in the reply.
        let payload = serde_json::to_string(&reply).expect("serialize");
        assert!(!payload.contains("sk-fake-key"), "{payload}");
        assert!(
            !payload.to_lowercase().contains("authorization"),
            "{payload}"
        );
    }

    /// Done when: stop and length are preserved.
    #[test]
    fn a_length_finish_reason_is_preserved() {
        let line = "{\"text\":\"cut off\",\"finish_reason\":\"length\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}";
        let reply = map_helper_stdout(line, &test_settings(), &test_request(), "sk-fake-key", 0);
        assert_eq!(ok_exchange(&reply).response.stop_reason, "length");
        assert_eq!(ok_exchange(&reply).response.text, "cut off");
    }

    /// Done when: `content_filter` returns `AdapterError.kind="refusal"`.
    #[test]
    fn a_content_filter_finish_reason_is_a_refusal() {
        let line = "{\"text\":\"\",\"finish_reason\":\"content_filter\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}";
        let reply = map_helper_stdout(line, &test_settings(), &test_request(), "sk-fake-key", 0);
        assert_eq!(err_of(&reply).kind, "refusal");
    }

    /// The confirmed wire format names only stop/length/content_filter; any
    /// other finish reason is a bounded bad_response, not a guessed mapping.
    #[test]
    fn an_unknown_finish_reason_is_a_bounded_bad_response() {
        let line = "{\"text\":\"hi\",\"finish_reason\":\"tool_calls\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}";
        let reply = map_helper_stdout(line, &test_settings(), &test_request(), "sk-fake-key", 0);
        assert_eq!(err_of(&reply).kind, "bad_response");
    }

    /// Every inner error row maps to its kind through the whole mapping.
    #[test]
    fn every_inner_error_row_maps_to_its_kind() {
        for (line, kind) in [
            (
                "{\"error\":{\"http_status\":401,\"provider_error\":null,\"message\":\"no\"}}",
                "credential",
            ),
            (
                "{\"error\":{\"http_status\":null,\"provider_error\":\"http_unauthorized\",\"message\":\"no\"}}",
                "credential",
            ),
            (
                "{\"error\":{\"http_status\":429,\"provider_error\":\"account_limit\",\"message\":\"limit\"}}",
                "usage_limit",
            ),
            (
                "{\"error\":{\"http_status\":429,\"provider_error\":null,\"message\":\"slow down\"}}",
                "http_status",
            ),
            (
                "{\"error\":{\"http_status\":500,\"provider_error\":null,\"message\":\"oops\"}}",
                "http_status",
            ),
            (
                "{\"error\":{\"http_status\":null,\"provider_error\":\"connect\",\"message\":\"refused\"}}",
                "transport",
            ),
            (
                "{\"error\":{\"http_status\":null,\"provider_error\":\"malformed_stream\",\"message\":\"bad stream\"}}",
                "bad_response",
            ),
            (
                "{\"error\":{\"http_status\":null,\"provider_error\":\"empty_provider_response\",\"message\":\"empty\"}}",
                "bad_response",
            ),
            (
                "{\"error\":{\"http_status\":null,\"provider_error\":null,\"message\":\"unknown\"}}",
                "bad_response",
            ),
        ] {
            let reply =
                map_helper_stdout(line, &test_settings(), &test_request(), "sk-fake-key", 0);
            assert_eq!(err_of(&reply).kind, kind, "{line}");
        }
    }

    /// Done when: stdout noise, missing/multiple/malformed/over-long replies
    /// are bounded `bad_response` errors.
    #[test]
    fn helper_protocol_failures_are_bounded_bad_response_errors() {
        for (stdout, what) in [
            ("", "a missing reply"),
            ("noise before\n{}\nnoise after\n", "stdout noise"),
            ("{}\n{}\n", "multiple replies"),
            ("this is not json\n", "a malformed reply"),
        ] {
            let reply =
                map_helper_stdout(stdout, &test_settings(), &test_request(), "sk-fake-key", 0);
            assert_eq!(err_of(&reply).kind, "bad_response", "{what}");
        }
        let big = format!(
            "{{\"text\":\"{}\",\"finish_reason\":\"stop\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}",
            "x".repeat(INNER_REPLY_CAP)
        );
        let reply = map_helper_stdout(&big, &test_settings(), &test_request(), "sk-fake-key", 0);
        assert_eq!(err_of(&reply).kind, "bad_response", "an over-long reply");
    }

    /// Done when: the credential is scrubbed from helper error echoes before
    /// they reach the kernel — in the message and in every payload.
    #[test]
    fn the_credential_is_scrubbed_from_helper_error_echoes() {
        let line = "{\"error\":{\"http_status\":500,\"provider_error\":null,\"message\":\"provider echoed sk-fake-key verbatim\"}}";
        let reply = map_helper_stdout(line, &test_settings(), &test_request(), "sk-fake-key", 0);
        let error = err_of(&reply);
        assert_eq!(error.kind, "http_status");
        assert!(!error.message.contains("sk-fake-key"), "{}", error.message);
        assert!(error.message.contains("(scrubbed)"), "{}", error.message);
        let payload = serde_json::to_string(&reply).expect("serialize");
        assert!(!payload.contains("sk-fake-key"), "{payload}");
    }

    /// Done when: "Vibe's `complete` injection and Rust's injected process
    /// runner prove every mapping with zero HTTP requests and zero
    /// grandchildren" — the call path runs the helper exactly once behind the
    /// injected runner, handing it the whole spec, and maps the answer.
    #[test]
    fn the_call_path_runs_the_helper_once_behind_the_injected_runner() {
        let call = test_call();
        let settings = test_settings();
        let mut fake = FakeRunner {
            seen: None,
            calls: 0,
            answer: Ok(SUCCESS_LINE.into()),
        };
        let reply = answer_call(&call, &settings, "sk-fake-key", &mut fake);
        assert!(matches!(reply, AdapterReply::Ok { .. }));
        assert_eq!(fake.calls, 1, "exactly one run: retry is zero");
        let seen = fake.seen.expect("the runner was handed the spec");
        assert!(seen.call_line.contains("\"system\":\"Be brief.\""));
        assert!(seen.call_line.contains("\"role\":\"assistant\""));
        assert_eq!(
            seen.env.iter().filter(|(k, _)| k == CREDENTIAL_ENV).count(),
            1,
            "the dedicated credential variable reaches the helper"
        );
        assert!(seen.argv[0].ends_with("vibe_helper.py"));

        // A launch failure is a bounded bad_response — and still one run.
        let mut fake = FakeRunner {
            seen: None,
            calls: 0,
            answer: Err("no helper".into()),
        };
        let reply = answer_call(&call, &settings, "sk-fake-key", &mut fake);
        assert_eq!(err_of(&reply).kind, "bad_response");
        assert_eq!(fake.calls, 1, "a failed helper is not retried");
    }

    // -- The Command-backed runner's bounded read and environment -----------

    /// The bounded read retains at most the cap, flags over-long input, and
    /// keeps draining so the writer never blocks on a full pipe.
    #[test]
    fn the_bounded_read_caps_and_flags_over_long_input() {
        let data = vec![b'x'; 1000];
        let (retained, over) = read_bounded(&data[..], 1000);
        assert_eq!(retained.len(), 1000);
        assert!(!over, "exactly at the cap is not over");
        let (retained, over) = read_bounded(&data[..], 999);
        assert_eq!(retained.len(), 999);
        assert!(over, "one byte over the cap is seen");
        let big = vec![b'y'; 100_000];
        let (retained, over) = read_bounded(&big[..], 1024);
        assert_eq!(retained.len(), 1024, "retained is capped");
        assert!(over, "a stream far over the cap is drained and flagged");
        let (retained, over) = read_bounded(&b"one line\n"[..], 1024);
        assert_eq!(retained, b"one line\n");
        assert!(!over);
    }

    /// Done when: launch uses `env_clear()` with "only required system
    /// variables" — the allowlist cannot carry credentials, proxies or user
    /// data.
    #[test]
    fn the_system_variable_allowlist_cannot_leak_credentials_or_proxies() {
        for name in SYSTEM_VARIABLES {
            let lower = name.to_lowercase();
            for bad in [
                "key",
                "token",
                "secret",
                "proxy",
                "credential",
                "pass",
                "user",
            ] {
                assert!(!lower.contains(bad), "the allowlist carries {name}");
            }
        }
        // What is passed through is a subset of the allowlist, nothing else.
        for (name, _) in system_variables() {
            assert!(
                SYSTEM_VARIABLES
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&name)),
                "{name} is not in the allowlist"
            );
        }
    }
}
