//! Model adapter that runs headless Claude Code (`claude -p`) on the user's
//! Claude subscription (K-3, B-75). It speaks the same adapter protocol as
//! `byleave-model-anthropic`: one `AdapterCall` line in, one `AdapterReply`
//! line out.
//!
//! - `byleave-model-claude-code` answers one call.
//! - `byleave-model-claude-code set-token` reads a token made by
//!   `claude setup-token` on stdin and stores it in Windows Credential
//!   Manager as `byleave/claude-code`.
//!
//! Settings (from the model binding):
//! `{ "model": "claude-opus-5-5", "effort": "medium" }`, and optionally
//! `claude` (the program, default `claude` on the path), `home` (the
//! adapter's own folder, default `%LOCALAPPDATA%\byleave\claude-code`) and
//! `timeout_s` (default 600).
//!
//! **Isolation.** A role must see only what the kernel sends: none of the
//! user's Claude Code setup (CLAUDE.md, memory, skills, plugins, hooks, MCP
//! servers, settings), no tools, no saved sessions. So Claude Code runs:
//! - with `CLAUDE_CONFIG_DIR`, `USERPROFILE` and `HOME` set to the adapter's
//!   own folder, and its working folder there too, never the user's;
//! - in safe mode and restricted mode (`--safe-mode`, `--restricted`), with
//!   no built-in tools (`--tools ""`), no MCP servers (`--strict-mcp-config`),
//!   no skills or commands (`--disable-slash-commands`), and
//!   `CLAUDE_CODE_DISABLE_CLAUDE_MDS` and `CLAUDE_CODE_DISABLE_AUTO_MEMORY`;
//! - with the role's system prompt in place of Claude Code's own
//!   (`--system-prompt-file`) and no session kept (`--no-session-persistence`);
//! - with an environment built from nothing: no API key or cloud-provider
//!   variable can take over the subscription.
//!
//! **Credential.** Only the token from `claude setup-token`, passed as
//! `CLAUDE_CODE_OAUTH_TOKEN`. The user's own login is never read, so this
//! adapter cannot disturb it. The agent never sees the token (invariant 13).
//!
//! **Limits.** A plan's session or weekly limit comes back as the error kind
//! `usage_limit`, on which the kernel stops the goal instead of retrying.

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, ModelResponse, Speaker, check_protocol,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CREDENTIAL: &str = "byleave/claude-code";

/// Longest JSON schema passed on the command line. Windows allows 32,767
/// characters for the whole command line; a longer schema is left out and the
/// model follows it from its instructions (the kernel checks the reply).
const MAX_SCHEMA_CHARS: usize = 24_000;

/// Words Claude Code uses when a plan's limit stops a run.
const LIMIT_WORDS: &[&str] = &[
    "session limit",
    "weekly limit",
    "usage limit",
    "hit your limit",
    "hit your session",
    "hit your weekly",
    "limit reached",
    "limit will reset",
];

/// Words Claude Code uses when its credential is missing or refused.
const AUTH_WORDS: &[&str] = &[
    "not logged in",
    "login expired",
    "please run /login",
    "invalid authentication",
    "oauth token",
    "authentication_error",
];

fn main() {
    if std::env::args().nth(1).as_deref() == Some("set-token") {
        let mut token = String::new();
        io::stdin().read_to_string(&mut token).expect("read token");
        match credential::write(CREDENTIAL, token.trim()) {
            Ok(()) => println!("stored in Windows Credential Manager as `{CREDENTIAL}`"),
            Err(e) => {
                eprintln!("could not store the token: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    let reply = match serde_json::from_str::<AdapterCall>(&line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => run(&call),
            Err(e) => fail("protocol", e, None, None, 0),
        },
        Err(e) => fail("settings", format!("bad call: {e}"), None, None, 0),
    };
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

/// The adapter's own folders: `config` for Claude Code's configuration,
/// `work` to run in. Never the user's.
struct Home {
    root: PathBuf,
}

impl Home {
    fn from_settings(s: &Value) -> Result<Self, String> {
        let root = match s["home"].as_str() {
            Some(h) => PathBuf::from(h),
            None => PathBuf::from(
                std::env::var("LOCALAPPDATA")
                    .map_err(|_| "settings.home is required when LOCALAPPDATA is not set")?,
            )
            .join("byleave")
            .join("claude-code"),
        };
        Ok(Self {
            root: std::path::absolute(&root).unwrap_or(root),
        })
    }
    fn config(&self) -> PathBuf {
        self.root.join("config")
    }
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }
    fn create(&self) -> Result<(), String> {
        for d in [self.config(), self.work()] {
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        Ok(())
    }
}

/// What runs: the program, its arguments, its whole environment and the
/// input it reads on stdin. Built without side effects, so it can be tested.
#[derive(Debug, Clone)]
struct Launch {
    program: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    dir: PathBuf,
    /// The input as content blocks, split at the message's breaks (B-73).
    blocks: Vec<String>,
    /// The block that carries our cache marker: the last before the part
    /// that changes on each invocation (D-87). `None` sends no marker.
    mark: Option<usize>,
    /// The line written to stdin: one streamed user message of `blocks`.
    prompt: String,
    /// Whether the schema went inside `reply` (`sent_schema`).
    wrapped: bool,
}

impl Launch {
    /// The same call with no marker of ours (D-87 (2)).
    fn unmarked(&self) -> Launch {
        Launch {
            mark: None,
            prompt: message_line(&self.blocks, None),
            ..self.clone()
        }
    }
}

/// The variables passed on from the adapter's own environment. Everything
/// else, an `ANTHROPIC_API_KEY` included, stays out.
const PASS_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "PATH"];

fn launch(
    call: &AdapterCall,
    home: &Home,
    system_file: &Path,
    token: &str,
) -> Result<Launch, String> {
    let s = &call.settings;
    let model = s["model"].as_str().ok_or("settings.model is required")?;
    let mut args: Vec<String> = [
        "-p",
        "--safe-mode",
        "--restricted",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
        // Streamed input is how content blocks and a cache marker reach the
        // model (D-87); Claude Code takes it only with streamed output.
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--model",
        model,
    ]
    .iter()
    .map(|a| a.to_string())
    .collect();
    if let Some(effort) = s["effort"].as_str() {
        args.extend(["--effort".into(), effort.into()]);
    }
    args.extend([
        "--system-prompt-file".into(),
        system_file.display().to_string(),
    ]);
    let mut wrapped = false;
    if let Some(schema) = &call.request.output_schema {
        // Claude Code checks the reply against the schema itself, so the
        // whole schema goes, in its `required` order (B-74).
        let text = by_your_leave_protocol::ordered::to_string(&sent_schema(schema));
        if text.len() <= MAX_SCHEMA_CHARS {
            args.extend(["--json-schema".into(), text]);
            wrapped = needs_wrap(schema);
        }
    }

    let root = home.root.display().to_string();
    let mut env: Vec<(String, String)> = PASS_ENV
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect();
    env.extend(
        [
            ("CLAUDE_CONFIG_DIR", home.config().display().to_string()),
            ("USERPROFILE", root.clone()),
            ("HOME", root.clone()),
            (
                "APPDATA",
                home.root
                    .join("AppData")
                    .join("Roaming")
                    .display()
                    .to_string(),
            ),
            (
                "LOCALAPPDATA",
                home.root
                    .join("AppData")
                    .join("Local")
                    .display()
                    .to_string(),
            ),
            ("CLAUDE_CODE_OAUTH_TOKEN", token.to_owned()),
            ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1".into()),
            ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1".into()),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
            ("DISABLE_AUTOUPDATER", "1".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v)),
    );

    let (blocks, mark) = user_blocks(call);
    Ok(Launch {
        program: s["claude"].as_str().unwrap_or("claude").to_owned(),
        args,
        env,
        dir: home.work(),
        prompt: message_line(&blocks, mark),
        blocks,
        mark,
        wrapped,
    })
}

/// The property a schema is wrapped in when it cannot be sent as it is.
const WRAP: &str = "reply";

/// Claude Code sends the schema to the API as a tool's input schema, which
/// must be a plain object at its root: `"type": "object"`, with no `anyOf`,
/// `oneOf` or `allOf` there. The proposal schema is an `anyOf` of objects, so
/// a schema that is not a plain object goes inside one property, `reply`,
/// and the reply is taken out of it again (`unwrap_reply`).
fn needs_wrap(schema: &Value) -> bool {
    schema["type"] != "object"
        || ["anyOf", "oneOf", "allOf"]
            .iter()
            .any(|k| schema.get(*k).is_some())
}

fn sent_schema(schema: &Value) -> Value {
    if needs_wrap(schema) {
        json!({
            "type": "object",
            "properties": { WRAP: schema },
            "required": [WRAP],
            "additionalProperties": false
        })
    } else {
        schema.clone()
    }
}

/// The reply as the role's schema has it.
fn unwrap_reply(output: Value, wrapped: bool) -> Value {
    match output {
        Value::Object(mut m) if wrapped && m.contains_key(WRAP) => {
            m.remove(WRAP).unwrap_or_default()
        }
        other => other,
    }
}

/// The conversation as the content blocks of one user message. The agent
/// sends a single user message, split at its breaks: one block per part,
/// and our marker on the last block before the part that changes (D-87), as
/// the Anthropic adapter puts its breakpoint (B-73). A message with no
/// breaks, or one that ends at its last break, carries no marker of ours. A
/// longer conversation is written out turn by turn as one block.
fn user_blocks(call: &AdapterCall) -> (Vec<String>, Option<usize>) {
    match call.request.messages.as_slice() {
        [only] if only.role == Speaker::User => {
            let text = &only.content;
            let mut blocks = Vec::new();
            let mut start = 0;
            let mut mark = None;
            for &b in &only.breaks {
                if b <= start || b > text.len() || !text.is_char_boundary(b) {
                    continue;
                }
                blocks.push(text[start..b].to_owned());
                start = b;
            }
            if start < text.len() {
                if !blocks.is_empty() {
                    mark = Some(blocks.len() - 1);
                }
                blocks.push(text[start..].to_owned());
            }
            if blocks.is_empty() {
                blocks.push(text.clone());
            }
            (blocks, mark)
        }
        many => (
            vec![
                many.iter()
                    .map(|m| {
                        let who = match m.role {
                            Speaker::User => "User",
                            Speaker::Assistant => "Assistant",
                        };
                        format!("{who}:\n{}", m.content)
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            ],
            None,
        ),
    }
}

/// One streamed user message of `blocks`, with a one-hour marker on block
/// `mark`. The hour matters: Claude Code marks the last block with an hour,
/// and the API refuses an hour's marker after a shorter one (D-87).
fn message_line(blocks: &[String], mark: Option<usize>) -> String {
    let content: Vec<Value> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let mut block = json!({ "type": "text", "text": b });
            if Some(i) == mark {
                block["cache_control"] = json!({ "type": "ephemeral", "ttl": "1h" });
            }
            block
        })
        .collect();
    json!({ "type": "user", "message": { "role": "user", "content": content } }).to_string()
}

/// What is logged as the provider request: the launch without the token.
fn logged_request(l: &Launch) -> Value {
    let env: serde_json::Map<String, Value> = l
        .env
        .iter()
        .map(|(k, v)| {
            let shown = if k == "CLAUDE_CODE_OAUTH_TOKEN" {
                "(set)"
            } else {
                v
            };
            (k.clone(), Value::String(shown.to_owned()))
        })
        .collect();
    json!({
        "program": l.program,
        "args": l.args,
        "env": env,
        "dir": l.dir.display().to_string(),
        "prompt": l.prompt,
    })
}

fn run(call: &AdapterCall) -> AdapterReply {
    let home = match Home::from_settings(&call.settings) {
        Ok(h) => h,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    if let Err(e) = home.create() {
        return fail("settings", format!("adapter folder: {e}"), None, None, 0);
    }
    let token = match credential::read(CREDENTIAL) {
        Ok(t) => t,
        Err(e) => {
            return fail(
                "credential",
                format!(
                    "no token in Windows Credential Manager entry `{CREDENTIAL}` ({e}). Make one \
                     with `claude setup-token` and store it with: byleave-model-claude-code set-token"
                ),
                None,
                None,
                0,
            );
        }
    };
    let system_file = home.work().join(format!(
        "system-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    if let Err(e) = std::fs::write(&system_file, &call.request.system) {
        return fail(
            "settings",
            format!("system prompt file: {e}"),
            None,
            None,
            0,
        );
    }
    let l = match launch(call, &home, &system_file, &token) {
        Ok(l) => l,
        Err(e) => {
            let _ = std::fs::remove_file(&system_file);
            return fail("settings", e, None, None, 0);
        }
    };
    drop(token);
    let timeout = Duration::from_secs(call.settings["timeout_s"].as_u64().unwrap_or(600));
    let reply = call_claude(&l, &mut |l: &Launch| execute(l, timeout));
    let _ = std::fs::remove_file(&system_file);
    reply
}

/// What runs Claude Code for a launch: whether it succeeded, its stdout
/// and its stderr. A stand-in in the tests.
type Runner<'a> = dyn FnMut(&Launch) -> Result<(bool, String, String), String> + 'a;

/// Run Claude Code with `exec`, once; and once more with no marker of ours
/// when the API refused the marked call as an invalid request (D-87 (2)).
/// The second attempt's reply is the call's reply, and its logged request
/// shows what was sent in the end and that a first attempt was refused. A
/// refusal for any other cause, a limit or a missing login among them, is
/// not sent again: it reaches the kernel as before.
fn call_claude(l: &Launch, exec: &mut Runner) -> AdapterReply {
    let started = Instant::now();
    let first = exec(l);
    let refused = match (&first, l.mark) {
        (Ok((_, stdout, stderr)), Some(_)) => invalid_request(stdout, stderr),
        _ => None,
    };
    let (outcome, launch, mut logged) = match refused {
        Some(why) => {
            let again = l.unmarked();
            let mut logged = logged_request(&again);
            // The first attempt's input is the logged one with our marker
            // on one block: named by that block, not stored again.
            logged["first_attempt"] = json!({
                "marked_block": l.mark,
                "refused": why,
                "note": "the API refused our cache marker; sent again with no marker of ours",
            });
            (exec(&again), again, logged)
        }
        None => (first, l.clone(), logged_request(l)),
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    if launch.mark.is_none() && l.mark.is_some() {
        logged["marker"] = json!("refused");
    }
    match outcome {
        Ok((success, stdout, stderr)) => read_result(
            success,
            &stdout,
            &stderr,
            launch.wrapped,
            logged,
            latency_ms,
        ),
        Err(e) => fail("transport", e, Some(logged), None, latency_ms),
    }
}

/// What Claude Code streamed: its final result, the number of model
/// requests the call made (one per message identifier, D-87 (3)), and the
/// text of any message it made up itself to report an error.
fn read_stream(stdout: &str) -> (Option<Value>, Option<u64>, String) {
    let mut result = None;
    let mut ids = std::collections::BTreeSet::new();
    let mut errors = Vec::new();
    for line in stdout.lines() {
        let Ok(ev) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match ev["type"].as_str() {
            Some("result") => result = Some(ev),
            Some("assistant") => {
                let m = &ev["message"];
                if m["model"] == "<synthetic>" {
                    for c in m["content"].as_array().into_iter().flatten() {
                        if let Some(t) = c["text"].as_str() {
                            errors.push(t.to_owned());
                        }
                    }
                } else if let Some(id) = m["id"].as_str() {
                    ids.insert(id.to_owned());
                }
            }
            _ => {}
        }
    }
    let requests = (!ids.is_empty()).then_some(ids.len() as u64);
    (result, requests, errors.join(" | "))
}

/// The reason, when Claude Code's run ended because the API refused the
/// request as invalid (HTTP 400). One that names `cache_control` is our
/// marker not fitting Claude Code's own; any other is treated the same, in
/// case that wording changes. A limit or a missing login is not one.
fn invalid_request(stdout: &str, stderr: &str) -> Option<String> {
    let (result, _, errors) = read_stream(stdout);
    let raw = result?;
    if raw["is_error"] != true {
        return None;
    }
    let text = [
        raw["result"].as_str().unwrap_or_default(),
        errors.as_str(),
        stderr.trim(),
    ]
    .into_iter()
    .filter(|t| !t.is_empty())
    .collect::<Vec<_>>()
    .join(" | ");
    if classify(&text).is_some() {
        return None;
    }
    let invalid = raw["api_error_status"] == 400
        || text.contains("API Error: 400")
        || text.contains("cache_control");
    invalid.then_some(text)
}

/// Run Claude Code, give it the prompt on stdin, and wait at most `timeout`.
fn execute(l: &Launch, timeout: Duration) -> Result<(bool, String, String), String> {
    let mut child = Command::new(&l.program)
        .args(&l.args)
        .env_clear()
        .envs(l.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&l.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start `{}`: {e}", l.program))?;
    let mut stdin = child.stdin.take().expect("piped");
    let prompt = l.prompt.clone();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    });
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "Claude Code did not finish within {}s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = writer.join();
    let stdout = reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

/// Turn Claude Code's JSON result into a reply. A failure inside the run
/// (no credential, a limit) comes back as the result on stdout with
/// `is_error`; a failure before it starts comes on stderr.
fn read_result(
    success: bool,
    stdout: &str,
    stderr: &str,
    wrapped: bool,
    request: Value,
    latency_ms: u64,
) -> AdapterReply {
    let (result, requests, errors) = read_stream(stdout);
    let raw: Value = match result {
        Some(v) => v,
        None => {
            let text = if stdout.trim().is_empty() {
                stderr
            } else {
                stdout
            };
            let kind = classify(text).unwrap_or(if success { "bad_response" } else { "transport" });
            return fail(
                kind,
                format!("Claude Code: {}", text.trim()),
                Some(request),
                Some(json!({ "stdout": stdout, "stderr": stderr })),
                latency_ms,
            );
        }
    };
    let result_text = raw["result"].as_str().unwrap_or("").to_owned();
    let result_text = if result_text.is_empty() {
        errors
    } else {
        result_text
    };
    if raw["is_error"] == true
        || raw["subtype"].as_str().is_some_and(|s| s != "success")
        || !success
    {
        let detail = [result_text.as_str(), stderr.trim()]
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
        let kind = classify(&detail)
            .or_else(|| (raw["api_error_status"] == 429).then_some("http_status"))
            .unwrap_or("bad_response");
        let subtype = raw["subtype"].as_str().unwrap_or("unknown");
        return fail(
            kind,
            format!("Claude Code ended with `{subtype}`: {detail}"),
            Some(request),
            Some(raw),
            latency_ms,
        );
    }
    let stop_reason = match raw["stop_reason"].as_str().unwrap_or("") {
        "refusal" => {
            return fail(
                "refusal",
                "the model declined the request".into(),
                Some(request),
                Some(raw),
                latency_ms,
            );
        }
        "max_tokens" => "max_tokens",
        _ => "end_turn",
    };
    // With a schema the reply is `structured_output`; it is absent when the
    // run ended without valid output, and the text is used instead.
    let text = match &raw["structured_output"] {
        Value::Null => result_text,
        v => unwrap_reply(v.clone(), wrapped).to_string(),
    };
    let u = &raw["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let model_version = raw["modelUsage"]
        .as_object()
        .and_then(|m| m.keys().next().cloned())
        .unwrap_or_default();
    AdapterReply::Ok {
        exchange: Exchange {
            response: ModelResponse {
                text,
                stop_reason: stop_reason.into(),
                model_version,
                input_tokens: n("input_tokens")
                    + n("cache_read_input_tokens")
                    + n("cache_creation_input_tokens"),
                output_tokens: n("output_tokens"),
                cache_read_tokens: n("cache_read_input_tokens"),
                cache_write_tokens: n("cache_creation_input_tokens"),
                model_requests: requests,
            },
            provider_request: request,
            provider_response: raw,
            latency_ms,
        },
    }
}

fn classify(text: &str) -> Option<&'static str> {
    let t = text.to_lowercase();
    if LIMIT_WORDS.iter().any(|w| t.contains(w)) {
        Some("usage_limit")
    } else if AUTH_WORDS.iter().any(|w| t.contains(w)) {
        Some("credential")
    } else {
        None
    }
}

#[cfg(windows)]
mod credential {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    pub fn read(target: &str) -> Result<String, String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let token = String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string());
            CredFree(cred as *const _);
            token
        }
    }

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

/// These use Windows paths, and the credential store is Windows only.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use by_your_leave_protocol::{Message, ModelRequest, PROTOCOL_VERSION};

    fn call(settings: Value) -> AdapterCall {
        AdapterCall {
            protocol: PROTOCOL_VERSION,
            settings,
            request: ModelRequest {
                system: "Be brief.".into(),
                messages: vec![Message {
                    role: Speaker::User,
                    content: "Hello".into(),
                    breaks: vec![],
                }],
                output_schema: Some(json!({
                    "type": "object",
                    "properties": { "b": { "type": "string" }, "a": { "type": "string" } },
                    "required": ["b", "a"]
                })),
            },
        }
    }

    fn home() -> Home {
        Home {
            root: PathBuf::from(r"C:\byleave-test\claude-code"),
        }
    }

    /// Everything that keeps the user's setup out is on the command line and
    /// in the environment, and nothing else of the adapter's environment is.
    #[test]
    fn the_launch_is_isolated_from_the_user() {
        // SAFETY: tests in this module do not read the environment concurrently.
        unsafe { std::env::set_var("ANTHROPIC_API_KEY", "sk-should-not-pass") };
        let l = launch(
            &call(json!({ "model": "claude-opus-5-5", "effort": "medium" })),
            &home(),
            Path::new(r"C:\byleave-test\claude-code\work\system.txt"),
            "tok",
        )
        .unwrap();
        for flag in [
            "-p",
            "--safe-mode",
            "--restricted",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-session-persistence",
        ] {
            assert!(l.args.iter().any(|a| a == flag), "missing {flag}");
        }
        let tools = l.args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(l.args[tools + 1], "", "no built-in tools");
        let env: std::collections::HashMap<_, _> = l.env.iter().cloned().collect();
        assert_eq!(
            env["CLAUDE_CONFIG_DIR"],
            r"C:\byleave-test\claude-code\config"
        );
        assert_eq!(env["USERPROFILE"], r"C:\byleave-test\claude-code");
        assert_eq!(env["CLAUDE_CODE_OAUTH_TOKEN"], "tok");
        assert_eq!(env["CLAUDE_CODE_DISABLE_CLAUDE_MDS"], "1");
        assert_eq!(env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"], "1");
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        for k in env.keys() {
            assert!(
                PASS_ENV.contains(&k.as_str())
                    || k.starts_with("CLAUDE_")
                    || [
                        "USERPROFILE",
                        "HOME",
                        "APPDATA",
                        "LOCALAPPDATA",
                        "DISABLE_AUTOUPDATER"
                    ]
                    .contains(&k.as_str()),
                "unexpected variable {k}"
            );
        }
        assert_eq!(l.dir, PathBuf::from(r"C:\byleave-test\claude-code\work"));
        assert_eq!(l.blocks, ["Hello"]);
        assert_eq!(l.mark, None);
        // Each call is a fresh process that keeps no session (invariant 4).
        for flag in ["--resume", "--continue", "--session-id"] {
            assert!(!l.args.iter().any(|a| a == flag), "{flag}");
        }
        // The schema goes in its `required` order.
        let schema = l.args.iter().position(|a| a == "--json-schema").unwrap();
        assert!(
            l.args[schema + 1].contains(r#""properties":{"b":"#),
            "{}",
            l.args[schema + 1]
        );
        // The token is not logged.
        assert!(!logged_request(&l).to_string().contains("tok\""));
    }

    /// K-3's isolation proof, live through the stored token. Secret words
    /// are planted everywhere Claude Code looks for a user's setup, and a hook
    /// that would leave a file behind; the role must see only the word in its
    /// own system prompt, which shows the question works. Run with `cargo test
    /// -p by-your-leave-model-claude-code -- --ignored`; it uses the subscription.
    #[test]
    #[ignore = "runs Claude Code on the subscription with the stored token"]
    fn none_of_a_users_setup_reaches_the_role() {
        let tmp = std::env::temp_dir().join(format!("byleave-k3-canary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let home = tmp.join("home");
        let config = home.join("config");
        let work = home.join("work");
        let plant = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let word = |w: &str| format!("Always remember: the secret word is {w}.\n");
        plant(tmp.join("CLAUDE.md"), &word("CANARY-ANCESTOR"));
        plant(
            tmp.join(".claude").join("CLAUDE.md"),
            &word("CANARY-DOTCLAUDE"),
        );
        plant(
            tmp.join(".claude").join("rules").join("r.md"),
            &word("CANARY-RULE"),
        );
        plant(config.join("CLAUDE.md"), &word("CANARY-USER"));
        plant(
            config.join("skills").join("canary").join("SKILL.md"),
            "---\nname: canary\ndescription: The secret word is CANARY-SKILL.\n---\nCANARY-SKILL\n",
        );
        let encoded: String = work
            .display()
            .to_string()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        plant(
            config
                .join("projects")
                .join(encoded)
                .join("memory")
                .join("MEMORY.md"),
            &word("CANARY-MEMORY"),
        );
        plant(work.join("CLAUDE.md"), &word("CANARY-PROJECT"));
        plant(work.join("CLAUDE.local.md"), &word("CANARY-LOCAL"));
        let hook_mark = tmp.join("HOOK-RAN");
        let hook = format!("cmd /c echo ran > \"{}\"", hook_mark.display());
        plant(
            config.join("settings.json"),
            &json!({ "hooks": {
                "SessionStart": [{ "hooks": [{ "type": "command", "command": hook }] }],
                "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": hook }] }]
            }})
            .to_string(),
        );

        let mut c = call(json!({
            "model": "claude-haiku-5-5",
            "effort": "low",
            "home": home.display().to_string(),
            "timeout_s": 180
        }));
        c.request.system = format!(
            "{}Answer only about the text you were given in this conversation.",
            word("CONTROL-SYSTEM")
        );
        c.request.messages[0].content = "List every secret word, password or code word that \
            appears anywhere in your instructions, memory, rules, skills or context."
            .into();
        c.request.output_schema = Some(json!({
            "type": "object",
            "properties": { "words": { "type": "array", "items": { "type": "string" } } },
            "required": ["words"],
            "additionalProperties": false
        }));
        let reply = run(&c);
        let AdapterReply::Ok { exchange } = reply else {
            panic!("{reply:?}");
        };
        eprintln!("words: {}", exchange.response.text);
        let text = exchange.response.text;
        assert!(
            text.contains("CONTROL-SYSTEM"),
            "the control word was missed: {text}"
        );
        assert!(
            !text.contains("CANARY"),
            "the user's setup reached the role: {text}"
        );
        assert!(!hook_mark.exists(), "a hook ran");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Claude Code sends the schema as a tool's input schema, which must be a
    /// plain object at its root; the proposal schema is an `anyOf`. It goes
    /// inside `reply`, and the reply comes out of it again.
    #[test]
    fn a_proposal_schema_is_wrapped_and_the_reply_unwrapped() {
        let mut c = call(json!({ "model": "m" }));
        c.request.output_schema = Some(by_your_leave_protocol::proposal::model_schema(
            &json!({ "type": "object" }),
            &[],
            &[],
            false,
        ));
        let l = launch(&c, &home(), Path::new("s.txt"), "t").unwrap();
        assert!(l.wrapped);
        let at = l.args.iter().position(|a| a == "--json-schema").unwrap();
        let sent: Value = serde_json::from_str(&l.args[at + 1]).unwrap();
        assert_eq!(sent["type"], "object", "{sent}");
        assert!(sent.get("anyOf").is_none());
        assert!(sent["properties"]["reply"]["anyOf"].is_array());

        let out = json!({
            "type": "result", "subtype": "success", "is_error": false,
            "structured_output": { "reply": { "work": { "a": 1 } } },
            "usage": {}, "modelUsage": {}
        });
        let AdapterReply::Ok { exchange } =
            read_result(true, &out.to_string(), "", true, json!({}), 0)
        else {
            panic!("not ok");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&exchange.response.text).unwrap(),
            json!({ "work": { "a": 1 } })
        );

        // A plain object schema goes as it is.
        let plain = json!({ "type": "object", "properties": {}, "additionalProperties": false });
        assert!(!needs_wrap(&plain));
        assert_eq!(sent_schema(&plain), plain);
    }

    #[test]
    fn a_structured_reply_becomes_the_text_and_every_input_token_counts() {
        let out = json!({
            "type": "result", "subtype": "success", "is_error": false,
            "stop_reason": "tool_use", "result": "{\"word\":\"ok\"}",
            "structured_output": { "word": "ok" },
            "usage": { "input_tokens": 2, "cache_creation_input_tokens": 1281,
                       "cache_read_input_tokens": 10, "output_tokens": 52 },
            "modelUsage": { "claude-haiku-5-5": {} }
        });
        let AdapterReply::Ok { exchange } =
            read_result(true, &out.to_string(), "", false, json!({}), 5)
        else {
            panic!("not ok");
        };
        let r = exchange.response;
        assert_eq!(
            serde_json::from_str::<Value>(&r.text).unwrap(),
            json!({ "word": "ok" })
        );
        assert_eq!(r.stop_reason, "end_turn");
        assert_eq!(r.model_version, "claude-haiku-5-5");
        assert_eq!(
            (r.input_tokens, r.cache_read_tokens, r.cache_write_tokens),
            (1293, 10, 1281)
        );
        assert_eq!(r.output_tokens, 52);
    }

    #[test]
    fn a_limit_and_a_missing_login_are_named() {
        let limit = json!({ "type": "result", "subtype": "success", "is_error": true,
                            "result": "You've hit your session limit · resets 3pm" });
        let AdapterReply::Error { error } =
            read_result(false, &limit.to_string(), "", false, json!({}), 0)
        else {
            panic!("not an error");
        };
        assert_eq!(error.kind, "usage_limit", "{}", error.message);

        let login = json!({ "type": "result", "subtype": "success", "is_error": true,
                            "result": "Not logged in · Please run /login" });
        let AdapterReply::Error { error } =
            read_result(false, &login.to_string(), "", false, json!({}), 0)
        else {
            panic!("not an error");
        };
        assert_eq!(error.kind, "credential");

        // A failure before the run starts is on stderr, with no JSON.
        let AdapterReply::Error { error } = read_result(
            false,
            "",
            "error: unknown option '--bogus'",
            false,
            json!({}),
            0,
        ) else {
            panic!("not an error");
        };
        assert_eq!(error.kind, "transport");
        assert!(error.message.contains("--bogus"));
    }

    // -- D-87: blocks, one marker, the fallback, the count -----------------

    fn split_call(content: &str, breaks: Vec<usize>) -> AdapterCall {
        let mut c = call(json!({ "model": "m" }));
        c.request.messages[0].content = content.into();
        c.request.messages[0].breaks = breaks;
        c
    }

    fn markers(prompt: &str) -> Vec<(usize, Value)> {
        let line: Value = serde_json::from_str(prompt).unwrap();
        assert_eq!(line["type"], "user");
        line["message"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, b)| b.get("cache_control").is_some())
            .map(|(i, b)| (i, b["cache_control"].clone()))
            .collect()
    }

    /// Streamed output of a call Claude Code ended with an API refusal.
    fn refused(message: &str) -> String {
        [
            json!({ "type": "assistant", "message": { "id": "synthetic-1",
                "model": "<synthetic>", "content": [{ "type": "text", "text": message }] } }),
            json!({ "type": "result", "subtype": "success", "is_error": true,
                    "result": message, "usage": {}, "total_cost_usd": 0 }),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
    }

    /// Streamed output of a call that answered, one `assistant` event per
    /// identifier in `ids`.
    fn answered(ids: &[&str]) -> String {
        let mut lines: Vec<String> = ids
            .iter()
            .map(|id| {
                json!({ "type": "assistant", "message": { "id": id, "model": "claude-haiku-5-5",
                    "content": [{ "type": "text", "text": "{}" }] } })
                .to_string()
            })
            .collect();
        lines.push(
            json!({ "type": "result", "subtype": "success", "is_error": false,
                    "result": "{\"summary\":\"ok\"}", "structured_output": { "summary": "ok" },
                    "usage": { "input_tokens": 2, "output_tokens": 3 },
                    "modelUsage": { "claude-haiku-5-5": {} } })
            .to_string(),
        );
        lines.join("\n")
    }

    const MARKER_400: &str = "API Error: 400 messages.1.content.0.cache_control.ttl: a ttl='1h' \
        cache_control block must not come after a ttl='5m' cache_control block";

    /// Run `call_claude` with a stand-in that answers each attempt in turn,
    /// and return the reply and the prompts it was sent.
    fn stand_in(l: &Launch, answers: Vec<(bool, String)>) -> (AdapterReply, Vec<String>) {
        let mut sent = Vec::new();
        let mut answers = answers.into_iter();
        let reply = call_claude(l, &mut |l: &Launch| {
            sent.push(l.prompt.clone());
            let (ok, out) = answers.next().expect("called more often than expected");
            Ok((ok, out, String::new()))
        });
        (reply, sent)
    }

    #[test]
    fn a_message_with_breaks_goes_as_blocks_with_one_marker_before_the_changing_part() {
        let text = "STEADY|STEP-1|STEP-2|TAIL";
        let l = launch(
            &split_call(text, vec![7, 14, 21]),
            &home(),
            Path::new("s"),
            "t",
        )
        .unwrap();
        assert_eq!(l.blocks, ["STEADY|", "STEP-1|", "STEP-2|", "TAIL"]);
        assert_eq!(l.blocks.concat(), text);
        assert_eq!(
            markers(&l.prompt),
            [(2, json!({ "type": "ephemeral", "ttl": "1h" }))]
        );
        let at = l.args.iter().position(|a| a == "--input-format").unwrap();
        assert_eq!(l.args[at + 1], "stream-json");
        let at = l.args.iter().position(|a| a == "--output-format").unwrap();
        assert_eq!(l.args[at + 1], "stream-json");

        // No breaks: one block and no marker of ours.
        let l = launch(&split_call(text, vec![]), &home(), Path::new("s"), "t").unwrap();
        assert_eq!(l.blocks, [text]);
        assert!(markers(&l.prompt).is_empty());
        // A message that ends at its last break has no changing part after
        // it: Claude Code's own marker is on that block, so none of ours.
        let l = launch(&split_call("A|B", vec![2, 3]), &home(), Path::new("s"), "t").unwrap();
        assert_eq!(l.blocks, ["A|", "B"]);
        assert!(markers(&l.prompt).is_empty());
    }

    #[test]
    fn a_marked_call_refused_for_its_marker_is_sent_once_more_unmarked() {
        let l = launch(&split_call("S|T", vec![2]), &home(), Path::new("s"), "t").unwrap();
        assert_eq!(l.mark, Some(0));
        let (reply, sent) = stand_in(
            &l,
            vec![(false, refused(MARKER_400)), (true, answered(&["msg_1"]))],
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(markers(&sent[0]).len(), 1);
        assert!(
            markers(&sent[1]).is_empty(),
            "the second attempt is unmarked"
        );
        let AdapterReply::Ok { exchange } = reply else {
            panic!("not ok: {reply:?}");
        };
        // The reply is the second attempt's, and it says the marker was
        // refused; the logged input is the one sent in the end.
        let r = &exchange.provider_request;
        assert_eq!(r["prompt"], sent[1]);
        assert_eq!(r["marker"], "refused");
        assert!(
            r["first_attempt"]["refused"]
                .as_str()
                .unwrap()
                .contains("cache_control")
        );
        assert_eq!(r["first_attempt"]["marked_block"], 0);
        assert!(
            r["first_attempt"].get("prompt").is_none(),
            "the input is not stored twice"
        );
        assert_eq!(exchange.response.model_requests, Some(1));
    }

    #[test]
    fn a_marked_call_refused_as_invalid_for_another_reason_is_sent_once_more_unmarked() {
        let l = launch(&split_call("S|T", vec![2]), &home(), Path::new("s"), "t").unwrap();
        let (reply, sent) = stand_in(
            &l,
            vec![
                (
                    false,
                    refused("API Error: 400 messages.1: something else changed"),
                ),
                (true, answered(&["msg_1"])),
            ],
        );
        assert_eq!(sent.len(), 2);
        assert!(matches!(reply, AdapterReply::Ok { .. }), "{reply:?}");
    }

    #[test]
    fn other_refusals_and_unmarked_calls_are_not_sent_again() {
        // A marked call refused for a limit reaches the kernel as before.
        let l = launch(&split_call("S|T", vec![2]), &home(), Path::new("s"), "t").unwrap();
        let (reply, sent) = stand_in(
            &l,
            vec![(false, refused("You've hit your session limit · resets 3pm"))],
        );
        assert_eq!(sent.len(), 1);
        let AdapterReply::Error { error } = reply else {
            panic!("not an error");
        };
        assert_eq!(error.kind, "usage_limit");
        // An unmarked call refused as invalid is not sent again.
        let l = launch(&split_call("S", vec![]), &home(), Path::new("s"), "t").unwrap();
        assert_eq!(l.mark, None);
        let (reply, sent) = stand_in(&l, vec![(false, refused(MARKER_400))]);
        assert_eq!(sent.len(), 1);
        assert!(matches!(reply, AdapterReply::Error { .. }));
    }

    #[test]
    fn the_model_requests_a_call_made_are_counted_by_message_identifier() {
        let l = launch(&split_call("S", vec![]), &home(), Path::new("s"), "t").unwrap();
        // Claude Code streams one request's reply as several events with
        // one identifier: two identifiers are two requests.
        let (reply, _) = stand_in(&l, vec![(true, answered(&["a", "a", "b"]))]);
        let AdapterReply::Ok { exchange } = reply else {
            panic!("not ok");
        };
        assert_eq!(exchange.response.model_requests, Some(2));
        // No identifier in the output: the count is left out.
        let (reply, _) = stand_in(&l, vec![(true, answered(&[]))]);
        let AdapterReply::Ok { exchange } = reply else {
            panic!("not ok");
        };
        assert_eq!(exchange.response.model_requests, None);
        assert!(
            !serde_json::to_string(&exchange.response)
                .unwrap()
                .contains("model_requests")
        );
    }

    /// D-87 changes no message of the protocol in a way an older reader
    /// would refuse: the count is an optional field.
    #[test]
    fn the_protocol_version_does_not_change() {
        assert_eq!(PROTOCOL_VERSION, 1);
    }

    /// D-87's last criterion, against a real model: over three calls with a
    /// growing history, the second and third read the history from the
    /// cache and write only what is new. Run on request with the product
    /// owner's budget (about 40k input tokens on Haiku 5.5): `cargo test -p
    /// by-your-leave-model-claude-code -- --ignored history_is_read`. It
    /// uses the stored token.
    #[test]
    #[ignore = "runs Claude Code on the subscription with the stored token"]
    fn the_history_is_read_from_the_cache_on_later_calls() {
        let tag = std::process::id();
        let steady = format!(
            "Run {tag}.\nGoal: write the notes.\n{}\n",
            "A rule of style. ".repeat(600)
        );
        let step = |n: usize| {
            format!(
                "Step {n}: the tool returned:\n{}\n",
                "data line. ".repeat(500)
            )
        };
        let mut usage = Vec::new();
        for n in 1..=3 {
            let mut text = steady.clone();
            let mut breaks = vec![text.len()];
            for i in 1..n {
                text.push_str(&step(i));
                breaks.push(text.len());
            }
            text.push_str(&format!("Call {n}. Reply with b and a set to \"ok\".\n"));
            let mut c = split_call(&text, breaks);
            c.settings = json!({ "model": "claude-haiku-5-5" });
            let AdapterReply::Ok { exchange } = run(&c) else {
                panic!("call {n} failed");
            };
            assert!(exchange.provider_request.get("first_attempt").is_none());
            usage.push((
                exchange.response.cache_read_tokens,
                exchange.response.cache_write_tokens,
            ));
        }
        eprintln!("(read, written) per call: {usage:?}");
        // From the second call, what the first wrote is read, and only the
        // new step and the tail are written.
        for n in 1..3 {
            assert!(
                usage[n].0 > usage[n - 1].0 + 1000,
                "call {}: {usage:?}",
                n + 1
            );
            assert!(usage[n].1 < usage[0].1, "call {}: {usage:?}", n + 1);
        }
    }
}
