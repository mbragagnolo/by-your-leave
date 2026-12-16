//! Dashboard release step 3, part 1 (#79, of #78): chat replay runs in the
//! kernel and on the command line (FR-BOT-4). `byleave replay --chat`
//! replays every chatbot turn in a date window against one or more candidate
//! bindings, one replay at a time, says what it will do before it starts,
//! and keeps a run record that `byleave replays --runs` and `--run ID` read.
//!
//! Functional tests, written from the brief in #79 before the build. Each
//! records a conversation with the chatbot through the owner's channel
//! (`handle_human`), as `byleave run` does, then starts `byleave run` on the
//! same data and drives `byleave replay --chat` and `byleave replays` the way
//! the owner does. What each test expects comes from the brief: the log is
//! read after the fact (`LogReader`), the replays through the existing
//! `replays` request. They run the real binaries, with scripted models. A
//! kernel opens on Windows only (D-26).
//!
//! The scripted chat turns are all made on the day the test runs: the kernel
//! stamps each event with the time it is appended, and the log may not be
//! rewritten (invariant 1), so a test cannot make turns on different days.
//! The window is a week ending today.
//!
//! Run alone: `cargo test -p by-your-leave --test chat_replay_runs`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, LogReader};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The programs, built once.
// ---------------------------------------------------------------------------

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-scripted",
        ] {
            cmd.args(["-p", p]);
        }
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn options() -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: None,
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

/// The chatbot's reply, with the requests it makes.
fn reply(text: &str, requests: Value) -> String {
    work(json!({ "reply": text, "requests": requests }))
}

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": {} } }).to_string()
}

/// A rule matching `needle` that answers `text`.
fn on(needle: &str, text: String) -> Value {
    json!({ "when_contains": needle, "text": text })
}

// ---------------------------------------------------------------------------
// The installation: two packs, `notes` and `health` (sensitive), whose
// writers are on the local `llama`; the chatbot on the local `chat`; and two
// candidates, `qwen` behind an adapter that declares only `localhost`
// (local) and `claude` behind one that declares a provider (hosted).
// ---------------------------------------------------------------------------

const NOTES: &str = "NOTES-WRITER";
const HEALTH: &str = "HEALTH-WRITER";
const CHAT: &str = "CHATBOT-TALKS";

/// What each candidate replies, so its replies can be told apart.
const QWEN_SAYS: &str = "QWEN-SAYS-7d1e";
const CLAUDE_SAYS: &str = "CLAUDE-SAYS-2b9c";

/// What the owner wrote as the sensitive goal's description.
const DESCRIPTION: &str = "Look over my latest blood test";

/// The owner's `i`th message: its marker is `MSG-i:`.
fn message(i: usize) -> String {
    format!("MSG-{i}: tell me something")
}

/// What the chatbot replied to the owner's `i`th message.
fn recorded(i: usize) -> String {
    format!("RECORDED-REPLY-{i}")
}

/// The chatbot's rules for `n` messages: the conversation holds every earlier
/// turn, so the newest message's rule comes first.
fn chat_rules(n: usize) -> Value {
    Value::Array(
        (1..=n)
            .rev()
            .map(|i| on(&format!("MSG-{i}:"), reply(&recorded(i), json!([]))))
            .collect(),
    )
}

fn says(text: &str) -> Value {
    json!([{ "text": reply(text, json!([])) }])
}

struct Install {
    chat: Value,
    qwen: Value,
    claude: Value,
    llama: Value,
    /// Merged into the chatbot's section.
    chatbot: Value,
    /// Merged into the configuration's top level.
    extra: Value,
}

impl Install {
    fn new(chat: Value) -> Self {
        Self {
            chat,
            qwen: says(QWEN_SAYS),
            claude: says(CLAUDE_SAYS),
            llama: json!([
                on(HEALTH, work(json!({ "summary": "SECRET-SUMMARY-5f0a" }))),
                on(NOTES, act("t.publish"))
            ]),
            chatbot: json!({}),
            extra: json!({}),
        }
    }

    fn qwen(mut self, rules: Value) -> Self {
        self.qwen = rules;
        self
    }

    fn chatbot(mut self, section: Value) -> Self {
        self.chatbot = section;
        self
    }

    fn extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    /// Write the packs, the tools and `<root>/byleave.json`.
    fn write(&self, root: &Path) -> PathBuf {
        for (pack, marker, tools) in [
            ("notes", NOTES, json!(["t.none", "t.publish"])),
            ("health", HEALTH, json!([])),
        ] {
            write_file(
                &root.join("packs").join(pack).join("pack.json"),
                &json!({
                    "format": 1, "name": pack, "version": "1.0.0",
                    "description": format!("The {pack} test pack."),
                    "roles": [{
                        "name": "writer", "subscribes": ["goal.submitted"], "model": "llama",
                        "instructions": marker,
                        "output_schema": { "type": "object", "required": ["summary"] },
                        "tools": tools
                    }]
                })
                .to_string(),
            );
        }
        let tool = |name: &str, class: u8| {
            json!({
                "name": name, "description": "a test tool",
                "input_schema": { "type": "object" }, "class": class,
                "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            })
        };
        write_file(
            &root.join("tools").join("scripted").join("tool.json"),
            &json!({
                "format": 1, "adapter": "scripted", "version": "1",
                "command": bin("byleave-tool-scripted"),
                "tools": [tool("t.none", 0), tool("t.publish", 2)]
            })
            .to_string(),
        );
        let binding = |adapter: &str, model: &str, rules: &Value| {
            json!({
                "adapter": adapter,
                "settings": { "model": model, "rules": rules },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
                "context_tokens": 32000
            })
        };
        let mut bot = json!({ "model": "chat", "instructions": CHAT });
        for (k, v) in self.chatbot.as_object().unwrap() {
            bot[k] = v.clone();
        }
        let mut cfg = json!({
            "packs": ["notes", "health"],
            "pack_dirs": ["packs"],
            "tool_dirs": ["tools"],
            "sensitive_packs": ["health"],
            "adapters": {
                "ollama": { "command": bin("byleave-model-scripted"),
                            "network": ["localhost:11434"] },
                "cloudy": { "command": bin("byleave-model-scripted"),
                            "network": ["api.anthropic.com:443"] }
            },
            "models": {
                "llama": binding("ollama", "scripted-llama", &self.llama),
                "chat": binding("ollama", "scripted-chat", &self.chat),
                "qwen": binding("ollama", "scripted-qwen", &self.qwen),
                "claude": binding("cloudy", "scripted-claude", &self.claude)
            },
            "chatbot": bot
        });
        for (k, v) in self.extra.as_object().unwrap() {
            cfg[k] = v.clone();
        }
        let path = root.join("byleave.json");
        write_file(&path, &cfg.to_string());
        path
    }
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn say(k: &mut Kernel, text: &str) {
    ok(k.handle_human(HumanRequest::Say { text: text.into() }));
    k.run_until_idle().unwrap();
}

fn of_type<'a>(events: &'a [Event], event_type: &str) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type)
        .collect()
}

fn in_chat<'a>(events: &'a [Event], event_type: &str) -> Vec<&'a Event> {
    of_type(events, event_type)
        .into_iter()
        .filter(|e| e.scope.as_str() == "chatbot")
        .collect()
}

// ---------------------------------------------------------------------------
// The turns, as the brief defines them, read from the log.
// ---------------------------------------------------------------------------

/// A chatbot turn: an invocation's first attempt (`role.invoked`, role
/// `chatbot`, `attempt: 1`), with what the brief says about it.
#[derive(Debug, Clone)]
struct Turn {
    invocation: String,
    /// When its `role.started` was logged.
    started_ms: i64,
    /// The model calls it made when it ran.
    calls: usize,
    /// Its input names a sensitive goal's id.
    sensitive: bool,
}

fn turns_of(k: &Kernel) -> Vec<Turn> {
    let ev = k.log().read_all().unwrap();
    let sensitive_goals: Vec<String> = of_type(&ev, "goal.submitted")
        .iter()
        .filter(|e| e.scope.as_str() == "health")
        .map(|e| e.goal.unwrap().goal_id.to_string())
        .collect();
    let mut turns: Vec<Turn> = in_chat(&ev, "role.invoked")
        .into_iter()
        .filter(|e| e.payload["role"] == "chatbot" && e.payload["attempt"] == 1)
        .map(|inv| {
            let started = ev
                .iter()
                .find(|e| e.event_type == "role.started" && e.caused_by == Some(inv.id))
                .expect("the turn started");
            let input = k
                .log()
                .get_json(started.payload["input"].as_str().unwrap())
                .unwrap()
                .map(|v| v.to_string())
                .unwrap_or_default();
            Turn {
                invocation: inv.id.to_string(),
                started_ms: started.time_ms,
                calls: of_type(&ev, "model.called")
                    .iter()
                    .filter(|c| c.caused_by == Some(inv.id))
                    .count(),
                sensitive: sensitive_goals.iter().any(|g| input.contains(g.as_str())),
            }
        })
        .collect();
    turns.sort_by_key(|t| t.started_ms);
    turns
}

/// Write the installation, open a kernel on `<root>/data`, let `f` make the
/// conversation, and close the kernel. The configuration, the turns, and
/// what `f` returned.
fn record<T>(
    root: &Path,
    install: &Install,
    f: impl FnOnce(&mut Kernel) -> T,
) -> (PathBuf, Vec<Turn>, T) {
    let cfg = install.write(root);
    let config = Config::load(&cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    let mut k = Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
    let out = f(&mut k);
    let turns = turns_of(&k);
    drop(k);
    (cfg, turns, out)
}

/// `n` owner messages, each answered by the chatbot.
fn conversation(root: &Path, n: usize) -> (PathBuf, Vec<Turn>) {
    let (cfg, turns, ()) = record(root, &Install::new(chat_rules(n)), |k| {
        for i in 1..=n {
            say(k, &message(i));
        }
    });
    assert_eq!(turns.len(), n, "each message is one turn");
    (cfg, turns)
}

// ---------------------------------------------------------------------------
// Dates, by hand, as the brief asks of the build too: `YYYY-MM-DD` in UTC.
// ---------------------------------------------------------------------------

const DAY_MS: i64 = 86_400_000;

/// The UTC date of `ms` since the Unix epoch (H. Hinnant's
/// `civil_from_days`).
fn date_of(ms: i64) -> String {
    let z = ms.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day the turns were made, and the day six days before it: a week.
fn week_of(turns: &[Turn]) -> (String, String) {
    let t = turns[0].started_ms;
    (date_of(t - 6 * DAY_MS), date_of(t))
}

// ---------------------------------------------------------------------------
// The running kernel and the command line.
// ---------------------------------------------------------------------------

/// A process the test started, stopped when the test ends, passed or failed:
/// one left running would outlive the test run.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `byleave run` on `<root>/data`, serving its channel.
struct Running {
    _kernel: Stopped,
    data: PathBuf,
}

fn byleave_run(root: &Path, cfg: &Path) -> Running {
    let data = root.join("data");
    let mut kernel = Stopped(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(&data)
            .arg("--config")
            .arg(cfg)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(&data).is_err() {
        if let Ok(Some(status)) = kernel.0.try_wait() {
            let mut err = String::new();
            kernel
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut err)
                .ok();
            panic!("the kernel stopped ({status}): {err}");
        }
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    Running {
        _kernel: kernel,
        data,
    }
}

/// A finished command: its exit, and what it printed.
struct Ran {
    success: bool,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn from(out: Output) -> Self {
        Self {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn show(&self) -> String {
        format!(
            "exit success: {}\n--- stdout\n{}\n--- stderr\n{}",
            self.success, self.stdout, self.stderr
        )
    }
}

/// `byleave <args> --data DATA`, waited for at most `limit`.
fn byleave(data: &Path, args: &[&str]) -> Ran {
    let mut child = Stopped(
        Command::new(bin("byleave"))
            .args(args)
            .arg("--data")
            .arg(data)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut out = child.0.stdout.take().unwrap();
    let mut err = child.0.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        out.read_to_end(&mut b).ok();
        b
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        err.read_to_end(&mut b).ok();
        b
    });
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(s) = child.0.try_wait().unwrap() {
            break s;
        }
        assert!(
            Instant::now() < deadline,
            "`byleave {}` did not finish within 300 s",
            args.join(" ")
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    Ran::from(Output {
        status,
        stdout: out_t.join().unwrap(),
        stderr: err_t.join().unwrap(),
    })
}

/// `byleave replay --chat` with `args`.
fn chat_replay(data: &Path, args: &[&str]) -> Ran {
    let mut all = vec!["replay", "--chat"];
    all.extend_from_slice(args);
    byleave(data, &all)
}

/// A command left running, its output read line by line as it prints.
struct Watched {
    child: Stopped,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

fn watch_chat_replay(data: &Path, args: &[&str]) -> Watched {
    let mut child = Stopped(
        Command::new(bin("byleave"))
            .args(["replay", "--chat"])
            .args(args)
            .arg("--data")
            .arg(data)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    Watched {
        child,
        lines: rx,
        seen: Vec::new(),
    }
}

impl Watched {
    /// Wait for a line holding `needle`.
    fn until_line(&mut self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    let found = line.contains(needle);
                    self.seen.push(line);
                    if found {
                        return;
                    }
                }
                Err(_) => panic!(
                    "no line with {needle:?} was printed; so far:\n{}",
                    self.seen.join("\n")
                ),
            }
        }
    }

    /// Wait for the command to end; everything it printed.
    fn finish(mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            if self.child.0.try_wait().unwrap().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "the command did not end");
            std::thread::sleep(Duration::from_millis(100));
        }
        while let Ok(line) = self.lines.recv_timeout(Duration::from_secs(5)) {
            self.seen.push(line);
        }
        self.seen.join("\n")
    }
}

/// Every event in the log, read beside the running kernel.
fn log_events(data: &Path) -> Vec<Event> {
    LogReader::open(data.join("log.db"))
        .unwrap()
        .read_after(0, usize::MAX)
        .unwrap()
}

fn finished(data: &Path) -> Vec<Event> {
    of_type(&log_events(data), "replay.finished")
        .into_iter()
        .cloned()
        .collect()
}

/// The replays kept, through the existing `replays` request.
fn replays(data: &Path) -> Vec<Value> {
    let r = ok(human::request(data, HumanRequest::Replays { invocation: None }).unwrap());
    r.as_array().unwrap().clone()
}

/// The replays kept of `invocation` on `model`.
fn replays_of<'a>(all: &'a [Value], invocation: &str, model: &str) -> Vec<&'a Value> {
    all.iter()
        .filter(|r| r["invocation"] == invocation && r["model"] == model)
        .collect()
}

/// The runs in the replay store's `runs` table (#79's build notes), read
/// beside the kernel.
fn stored_runs(data: &Path) -> Vec<Value> {
    let path = data.join("replays.db");
    if !path.exists() {
        return vec![];
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let Ok(mut stmt) = conn.prepare("SELECT record FROM runs") else {
        return vec![];
    };
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|t| serde_json::from_str(&t.unwrap()).unwrap())
        .collect()
}

// ---------------------------------------------------------------------------
// Reading what the command printed.
// ---------------------------------------------------------------------------

/// The first line of `out` holding `needle`.
fn line_with<'a>(out: &'a str, needle: &str) -> &'a str {
    out.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line holds {needle:?} in:\n{out}"))
}

/// Whether `text` says `n` followed by `noun`, `n` not part of a larger
/// number ("1 turn" and "1 turns" both say one turn).
fn says_count(text: &str, n: usize, noun: &str) -> bool {
    let needle = format!("{n} {noun}");
    text.match_indices(&needle).any(|(i, _)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit())
    })
}

/// The number written just before `label` in `line`.
fn number_before(line: &str, label: &str) -> u64 {
    let at = line
        .find(label)
        .unwrap_or_else(|| panic!("no {label:?} in {line:?}"));
    let before = line[..at].trim_end();
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("no number before {label:?} in {line:?}"))
}

/// A candidate's totals as the command printed them when the run ended:
/// replies, failed or refused, left out, tokens.
#[derive(Debug, PartialEq)]
struct Totals {
    replies: u64,
    failed_or_refused: u64,
    left_out: u64,
    tokens: u64,
}

fn totals(out: &str, candidate: &str) -> Totals {
    let head = format!("`{candidate}`:");
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with(&head) && l.contains(" repl"))
        .unwrap_or_else(|| panic!("no totals for `{candidate}` in:\n{out}"));
    Totals {
        // "1 reply" and "2 replies" both count replies.
        replies: number_before(line, " repl"),
        failed_or_refused: number_before(line, " failed or refused"),
        left_out: number_before(line, " left out"),
        tokens: number_before(line, " tokens"),
    }
}

/// The run's id, from "Run ID finished in ...".
fn run_id(out: &str) -> String {
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("Run ") && l.contains(" finished in "))
        .unwrap_or_else(|| panic!("the run's id was not printed:\n{out}"));
    line.split_whitespace().nth(1).unwrap().to_owned()
}

/// The tokens the replays of `model` spent: input plus output, over their
/// calls.
fn tokens_of(all: &[Value], model: &str) -> u64 {
    all.iter()
        .filter(|r| r["model"] == model)
        .flat_map(|r| r["calls"].as_array().cloned().unwrap_or_default())
        .map(|c| c["input_tokens"].as_u64().unwrap_or(0) + c["output_tokens"].as_u64().unwrap_or(0))
        .sum()
}

// ===========================================================================
// Done when: a week of scripted chat turns replayed with `--model A --model
// B`.
// ===========================================================================

/// Done when: "A week of scripted chat turns ... replayed with `--model A
/// --model B`: each turn has a replay on A and a replay on B."
#[test]
fn a_week_of_turns_replayed_on_two_candidates_has_a_replay_of_each_turn_on_each() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());

    let all = replays(&k.data);
    for t in &turns {
        for model in ["qwen", "claude"] {
            let r = replays_of(&all, &t.invocation, model);
            assert_eq!(r.len(), 1, "turn {} on `{model}`: {all:#?}", t.invocation);
        }
    }
    assert_eq!(
        all.len(),
        2 * turns.len(),
        "a replay of nothing else: {all:#?}"
    );
    // Each is the candidate's own reply.
    for r in &all {
        let expected = if r["model"] == "qwen" {
            QWEN_SAYS
        } else {
            CLAUDE_SAYS
        };
        assert_eq!(r["proposal"]["work"]["reply"], expected, "{r}");
    }
}

/// Done when: "the run's totals add up: replies + failed or refused + left
/// out = turns, for each candidate."
#[test]
fn the_runs_totals_add_up_for_each_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());

    for model in ["qwen", "claude"] {
        let t = totals(&ran.stdout, model);
        assert_eq!(
            t.replies + t.failed_or_refused + t.left_out,
            turns.len() as u64,
            "`{model}`: {t:?}\n{}",
            ran.stdout
        );
        assert_eq!(t.replies, 3, "`{model}`: every turn has a reply: {t:?}");
    }
}

/// Done when: "the log gains exactly one `replay.finished` per replay and no
/// other event. Compare the log's events before and after the run."
/// Non-goal: "do not change `replay.finished`: it stays version 1, with its
/// payload unchanged."
#[test]
fn the_log_gains_one_replay_finished_per_replay_and_no_other_event() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let before = log_events(&k.data);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());
    let after = log_events(&k.data);

    // Nothing before the run changed, and only `replay.finished` was added.
    assert_eq!(
        after[..before.len()]
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        before.iter().map(|e| e.id).collect::<Vec<_>>()
    );
    let added = &after[before.len()..];
    let types: Vec<&str> = added.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(types, vec!["replay.finished"; 6], "{types:?}");

    // One per replay: each (turn, candidate) once.
    let pairs: BTreeSet<(String, String)> = added
        .iter()
        .map(|e| {
            (
                e.payload["invocation"].as_str().unwrap().to_owned(),
                e.payload["model"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected: BTreeSet<(String, String)> = turns
        .iter()
        .flat_map(|t| ["qwen", "claude"].map(|m| (t.invocation.clone(), m.to_owned())))
        .collect();
    assert_eq!(pairs, expected);

    // Version 1, from the human, with the payload a single replay gives.
    let kept: BTreeSet<String> = replays(&k.data)
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    for e in added {
        assert_eq!(e.schema_version, 1, "{e:?}");
        assert_eq!(e.actor, by_your_leave::log::Actor::Human, "{e:?}");
        let keys: BTreeSet<&str> = e
            .payload
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "invocation",
                "replay",
                "model",
                "calls",
                "cost_micros",
                "outcome"
            ]),
            "{}",
            e.payload
        );
        assert!(kept.contains(e.payload["replay"].as_str().unwrap()));
    }
}

// ===========================================================================
// Done when: a replayed reply's requests are not carried out.
// ===========================================================================

/// Done when: "A replayed reply that asks the kernel to submit a goal
/// (`requests: [{op: "submit_goal", …}]`) or to answer a question → no goal
/// is submitted and nothing is answered: `goal.submitted` and
/// `human.answered` counts are unchanged; no `chat.handled` is added."
///
/// `human.answered` is read as `escalation.answered`, the event an answer
/// logs [default]. The recorded turn's own request was carried out when it
/// ran: the same request, replayed, is not.
#[test]
fn a_replayed_reply_that_asks_for_a_goal_or_an_answer_has_nothing_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let submit = json!({ "op": "submit_goal", "description": "Publish a note", "pack": "notes" });
    let install = Install::new(json!([
        on("MSG-2:", reply("Noted.", json!([]))),
        on("MSG-1:", reply("On it.", json!([submit])))
    ]));
    let (cfg, turns, escalation) = record(dir.path(), &install, |k| {
        say(k, &message(1));
        say(k, &message(2));
        // The chatbot's goal waits for the owner: its action escalated.
        let esc = ok(k.handle_human(HumanRequest::Escalations));
        esc.as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "action")
            .expect("an action waits for the owner")["id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    // Each candidate's reply asks for a goal and an answer.
    let asks = json!([
        { "op": "submit_goal", "description": "A goal from a replay", "pack": "notes" },
        { "op": "answer", "escalation": escalation, "answer": "approve" }
    ]);
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    text["models"]["qwen"]["settings"]["rules"] =
        json!([{ "text": reply("I'll do all of it.", asks) }]);
    std::fs::write(&cfg, text.to_string()).unwrap();

    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let before = log_events(&k.data);
    let count = |ev: &[Event], t: &str| of_type(ev, t).len();
    assert_eq!(
        count(&before, "goal.submitted"),
        1,
        "the recorded turn's goal"
    );
    assert_eq!(in_chat(&before, "chat.handled").len(), 1);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());
    let after = log_events(&k.data);

    let all = replays(&k.data);
    assert_eq!(all.len(), turns.len(), "{all:#?}");
    assert!(
        all.iter()
            .all(|r| r["proposal"]["work"]["requests"].as_array().unwrap().len() == 2),
        "each replay proposed the requests: {all:#?}"
    );
    assert_eq!(
        count(&after, "goal.submitted"),
        count(&before, "goal.submitted")
    );
    assert_eq!(
        count(&after, "escalation.answered"),
        count(&before, "escalation.answered")
    );
    assert_eq!(
        in_chat(&after, "chat.handled").len(),
        in_chat(&before, "chat.handled").len()
    );
    // The action still waits.
    let esc = ok(human::request(&k.data, HumanRequest::Escalations).unwrap());
    assert!(
        esc.as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == escalation),
        "{esc}"
    );
}

// ===========================================================================
// Done when: a sensitive turn.
// ===========================================================================

/// The chatbot submits a goal to `health` on the owner's word and is told
/// when it ends; then the owner says one thing more. The turns whose input
/// names that goal's id are sensitive (`Kernel::sensitive_input`); the first
/// two are not.
fn sensitive_conversation(root: &Path) -> (PathBuf, Vec<Turn>, String) {
    let submit = json!({ "op": "submit_goal", "description": DESCRIPTION, "pack": "health" });
    let install = Install::new(json!([
        on("MSG-4:", reply("You're welcome.", json!([]))),
        on(DESCRIPTION, reply("Your goal ended.", json!([]))),
        on("SUBMIT-HEALTH", reply("On it.", json!([submit]))),
        on("MSG-1:", reply(&recorded(1), json!([])))
    ]));
    let (cfg, turns, goal) = record(root, &install, |k| {
        say(k, &message(1));
        say(k, "SUBMIT-HEALTH please");
        say(k, &message(4));
        let ev = k.log().read_all().unwrap();
        of_type(&ev, "goal.submitted")
            .iter()
            .find(|e| e.scope.as_str() == "health")
            .expect("the chatbot's goal to `health`")
            .goal
            .unwrap()
            .goal_id
            .to_string()
    });
    assert_eq!(turns.len(), 4, "{turns:#?}");
    assert!(!turns[0].sensitive && !turns[1].sensitive, "{turns:#?}");
    assert!(turns[2].sensitive, "the goal's end names it: {turns:#?}");
    (cfg, turns, goal)
}

/// Done when: "A turn whose input names a sensitive goal's id ...: for a
/// hosted candidate, it is not sent, and is counted as left out (`left_out:
/// "sensitive"`)."
#[test]
fn a_sensitive_turn_is_not_sent_to_a_hosted_candidate_and_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns, _) = sensitive_conversation(dir.path());
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "claude"]);
    assert!(ran.success, "{}", ran.show());

    let all = replays(&k.data);
    let sensitive = turns.iter().filter(|t| t.sensitive).count() as u64;
    for t in &turns {
        let r = replays_of(&all, &t.invocation, "claude");
        assert_eq!(r.len(), usize::from(!t.sensitive), "{t:?}: {all:#?}");
    }
    let got = totals(&ran.stdout, "claude");
    assert_eq!(got.left_out, sensitive, "{}", ran.stdout);
    assert_eq!(
        got.replies,
        turns.len() as u64 - sensitive,
        "{}",
        ran.stdout
    );
    // The run's record says why.
    let runs = stored_runs(&k.data);
    assert_eq!(runs.len(), 1, "{runs:#?}");
    let record = runs[0].to_string();
    assert!(record.contains(r#""left_out":"sensitive""#), "{record}");
}

/// Done when: "... for a local candidate, it is replayed."
#[test]
fn a_sensitive_turn_is_replayed_for_a_local_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns, _) = sensitive_conversation(dir.path());
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());

    let all = replays(&k.data);
    for t in &turns {
        assert_eq!(replays_of(&all, &t.invocation, "qwen").len(), 1, "{t:?}");
    }
    let got = totals(&ran.stdout, "qwen");
    assert_eq!(got.left_out, 0, "{}", ran.stdout);
    assert_eq!(got.replies, turns.len() as u64, "{}", ran.stdout);
}

// ===========================================================================
// Done when: `--limit`.
// ===========================================================================

/// Done when: "`--limit 2` over 5 turns → the 2 earliest are replayed, and
/// the output says 3 turns were left by the limit."
#[test]
fn limit_2_over_5_turns_replays_the_2_earliest_and_says_3_were_left() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 5);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--limit", "2"],
    );
    assert!(ran.success, "{}", ran.show());

    let replayed: BTreeSet<String> = replays(&k.data)
        .iter()
        .map(|r| r["invocation"].as_str().unwrap().to_owned())
        .collect();
    let earliest: BTreeSet<String> = turns[..2].iter().map(|t| t.invocation.clone()).collect();
    assert_eq!(replayed, earliest);
    let line = line_with(&ran.stdout, "Left by --limit");
    assert!(says_count(line, 3, "turn"), "{line}");
}

/// Done when: "The default limit is 50": 52 turns and no `--limit` → the
/// plan replays 50 and leaves 2 by the limit.
#[test]
fn the_default_limit_is_50() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 52);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let mut cmd = watch_chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    cmd.until_line("Left by --limit");
    let plan = cmd.seen.join("\n");
    drop(cmd);
    assert!(
        says_count(line_with(&plan, "Replaying"), 50, "chat turn"),
        "{plan}"
    );
    assert!(
        says_count(line_with(&plan, "Left by --limit"), 2, "turn"),
        "{plan}"
    );
}

// ===========================================================================
// Done when: the plan, printed before the first replay.
// ===========================================================================

/// Done when: "Before the first replay, the command prints: the number of
/// turns; the candidates; about how many model calls it will make (the sum,
/// over the turns it will send to each candidate, of the model calls each
/// turn made when it ran); how many turns are left out, per hosted
/// candidate; how many are left by the limit."
#[test]
fn the_plan_is_printed_before_the_first_replay() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns, _) = sensitive_conversation(dir.path());
    // Slow candidates, so the first replay is still running when the plan
    // has been read.
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    for m in ["qwen", "claude"] {
        text["models"][m]["settings"]["rules"] =
            json!([{ "text": reply("slowly", json!([])), "sleep_ms": 3000 }]);
    }
    std::fs::write(&cfg, text.to_string()).unwrap();
    let (since, today) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let before = finished(&k.data).len();
    let mut cmd = watch_chat_replay(
        &k.data,
        &[
            "--since", &since, "--model", "qwen", "--model", "claude", "--limit", "3",
        ],
    );
    cmd.until_line("Left by --limit");
    assert_eq!(
        finished(&k.data).len(),
        before,
        "a replay finished before the plan was printed"
    );
    let plan = cmd.seen.join("\n");

    // The 3 earliest turns; to `qwen` all 3, to the hosted `claude` those
    // not sensitive.
    let planned = &turns[..3];
    let sensitive = planned.iter().filter(|t| t.sensitive).count();
    let calls: usize = planned.iter().map(|t| t.calls).sum::<usize>()
        + planned
            .iter()
            .filter(|t| !t.sensitive)
            .map(|t| t.calls)
            .sum::<usize>();
    let head = line_with(&plan, "Replaying");
    assert!(says_count(head, 3, "chat turn"), "{plan}");
    assert!(
        head.contains("`qwen`") && head.contains("`claude`"),
        "{plan}"
    );
    assert!(head.contains(&format!("{since} to {today}")), "{plan}");
    assert!(
        says_count(head, calls, "model call"),
        "about {calls}: {plan}"
    );
    let left = line_with(&plan, "Left out for `claude`");
    assert!(says_count(left, sensitive, "turn"), "{plan}");
    assert!(
        !plan.contains("Left out for `qwen`"),
        "`qwen` is local: {plan}"
    );
    let limit = line_with(&plan, "Left by --limit");
    assert!(says_count(limit, 1, "turn"), "{plan}");
}

// ===========================================================================
// Done when: what the run prints when it ends.
// ===========================================================================

/// Done when: "When the run ends, the command prints per candidate: replies,
/// failed or refused turns, left out, tokens (input + output) and time. It
/// also prints the run's id."
#[test]
fn when_the_run_ends_it_prints_each_candidates_totals_and_the_runs_id() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns, _) = sensitive_conversation(dir.path());
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());

    let all = replays(&k.data);
    let sensitive = turns.iter().filter(|t| t.sensitive).count() as u64;
    let n = turns.len() as u64;
    assert_eq!(
        totals(&ran.stdout, "qwen"),
        Totals {
            replies: n,
            failed_or_refused: 0,
            left_out: 0,
            tokens: tokens_of(&all, "qwen"),
        },
        "{}",
        ran.stdout
    );
    assert_eq!(
        totals(&ran.stdout, "claude"),
        Totals {
            replies: n - sensitive,
            failed_or_refused: 0,
            left_out: sensitive,
            tokens: tokens_of(&all, "claude"),
        },
        "{}",
        ran.stdout
    );
    assert!(tokens_of(&all, "qwen") > 0, "{all:#?}");
    // Each candidate's line ends with its time.
    for m in ["qwen", "claude"] {
        let line = ran
            .stdout
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("`{m}`:")))
            .unwrap();
        assert!(line.trim_end().ends_with(" s"), "no time: {line}");
    }
    // The run's id is the stored run's.
    let id = run_id(&ran.stdout);
    let runs = stored_runs(&k.data);
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(runs[0]["id"], id.as_str(), "{}", ran.stdout);
}

// ===========================================================================
// Done when: `byleave replays --runs` and `--run ID`.
// ===========================================================================

/// Done when: "`byleave replays --data DIR --runs` lists the runs: id,
/// window, candidates, status and totals."
#[test]
fn replays_runs_lists_each_run_with_its_window_candidates_status_and_totals() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, today) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let first = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(first.success, "{}", first.show());
    let second = chat_replay(
        &k.data,
        &[
            "--since", &today, "--until", &today, "--model", "claude", "--limit", "2",
        ],
    );
    assert!(second.success, "{}", second.show());

    let listed = byleave(&k.data, &["replays", "--runs"]);
    assert!(listed.success, "{}", listed.show());
    let out = &listed.stdout;
    for (ran, candidate, window, replies) in
        [(&first, "qwen", &since, 3), (&second, "claude", &today, 2)]
    {
        let id = run_id(&ran.stdout);
        let at = out
            .find(&id)
            .unwrap_or_else(|| panic!("run {id} is not listed:\n{out}"));
        // The run's entry: from its id to the next run's, or the end.
        let rest = &out[at..];
        let end = [&first, &second]
            .iter()
            .map(|r| run_id(&r.stdout))
            .filter(|other| *other != id)
            .filter_map(|other| rest.find(&other))
            .min()
            .unwrap_or(rest.len());
        let entry = &rest[..end];
        assert!(entry.contains(window.as_str()), "window: {entry}");
        assert!(entry.contains(candidate), "candidate: {entry}");
        assert!(entry.contains("finished"), "status: {entry}");
        assert!(says_count(entry, replies, "replies"), "totals: {entry}");
    }
}

/// Done when: "`byleave replays --data DIR --run ID` prints one run, turn by
/// turn: the trigger, the recorded reply, and each candidate's reply or
/// reason."
#[test]
fn replays_run_prints_the_run_turn_by_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());
    let id = run_id(&ran.stdout);

    let shown = byleave(&k.data, &["replays", "--run", &id]);
    assert!(shown.success, "{}", shown.show());
    let out = &shown.stdout;
    // Turn by turn, oldest first: each trigger, then its recorded reply.
    let mut from = 0;
    for i in 1..=3 {
        let trigger = out[from..]
            .find(&format!("MSG-{i}:"))
            .unwrap_or_else(|| panic!("turn {i}'s trigger is missing or out of order:\n{out}"))
            + from;
        let reply = out[trigger..]
            .find(&recorded(i))
            .unwrap_or_else(|| panic!("turn {i}'s recorded reply is missing:\n{out}"))
            + trigger;
        from = reply;
    }
    // Each candidate's reply, once per turn.
    assert_eq!(out.matches(QWEN_SAYS).count(), 3, "{out}");
    assert_eq!(out.matches(CLAUDE_SAYS).count(), 3, "{out}");
}

// ===========================================================================
// Done when: refusals, each with a message and a non-zero exit, before any
// replay.
// ===========================================================================

/// The refused command made no replay and no run.
fn assert_nothing_ran(data: &Path) {
    assert!(finished(data).is_empty(), "a replay ran");
    assert!(stored_runs(data).is_empty(), "a run was made");
}

/// Done when: "Refusals ...: `--model` naming no binding (the message names
/// it)."
#[test]
fn a_model_naming_no_binding_is_refused_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &[
            "--since",
            &since,
            "--model",
            "qwen",
            "--model",
            "no-such-binding",
        ],
    );
    assert!(!ran.success, "{}", ran.show());
    assert!(ran.stderr.contains("no-such-binding"), "{}", ran.show());
    assert_nothing_ran(&k.data);
}

/// Done when: "Refusals ...: no `--model`."
#[test]
fn no_model_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since]);
    assert!(!ran.success, "{}", ran.show());
    assert!(ran.stderr.contains("--model"), "{}", ran.show());
    assert_nothing_ran(&k.data);
}

/// Done when: "Refusals ...: a malformed DATE."
#[test]
fn a_malformed_date_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    for args in [
        vec!["--since", "12/07/2026", "--model", "qwen"],
        vec!["--since", "2026-13-01", "--model", "qwen"],
        vec!["--since", "2026-12", "--model", "qwen"],
        vec!["--since", &since, "--until", "tomorrow", "--model", "qwen"],
    ] {
        let ran = chat_replay(&k.data, &args);
        assert!(!ran.success, "{args:?}: {}", ran.show());
        assert!(
            ran.stderr.contains("--since") || ran.stderr.contains("--until"),
            "{args:?}: the refusal names the date's flag: {}",
            ran.show()
        );
    }
    assert_nothing_ran(&k.data);
}

/// Done when: "Refusals ...: `--until` before `--since`."
#[test]
fn until_before_since_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, today) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &today, "--until", &since, "--model", "qwen"],
    );
    assert!(!ran.success, "{}", ran.show());
    assert!(ran.stderr.contains("--until"), "{}", ran.show());
    assert_nothing_ran(&k.data);
}

/// Done when: "Refusals ...: the kill switch engaged." Released, the same
/// command runs.
#[test]
fn the_kill_switch_engaged_refuses_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let kill = byleave(&k.data, &["kill", "--reason", "stop everything"]);
    assert!(kill.success, "{}", kill.show());
    let args = ["--since", since.as_str(), "--model", "qwen"];
    let ran = chat_replay(&k.data, &args);
    assert!(!ran.success, "{}", ran.show());
    assert!(!ran.stderr.trim().is_empty(), "no message: {}", ran.show());
    assert_nothing_ran(&k.data);

    let release = byleave(&k.data, &["release", "--reason", "go on"]);
    assert!(release.success, "{}", release.show());
    let ran = chat_replay(&k.data, &args);
    assert!(ran.success, "{}", ran.show());
    assert_eq!(finished(&k.data).len(), 1);
}

/// Done when: "No turns in the window → the command says 0 turns, makes no
/// run, and exits 0."
#[test]
fn no_turns_in_the_window_says_0_turns_makes_no_run_and_exits_0() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 2);
    // The day before the turns were made.
    let yesterday = date_of(turns[0].started_ms - DAY_MS);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &[
            "--since", &yesterday, "--until", &yesterday, "--model", "qwen",
        ],
    );
    assert!(ran.success, "{}", ran.show());
    assert!(
        says_count(&ran.stdout, 0, "chat turn") || says_count(&ran.stdout, 0, "turn"),
        "{}",
        ran.show()
    );
    assert_nothing_ran(&k.data);
}

// ===========================================================================
// Behavior.
// ===========================================================================

/// Behavior: "What a turn is: a chatbot invocation's first attempt
/// (`role.invoked`, role `chatbot`, `attempt: 1`) ...". "The recorded reply
/// is what the turn ended with: the `chat.replied` text, or the reason of
/// `chat.failed` [default]. A refused message (`chat.refused`) made no
/// invocation, so it is not a turn."
#[test]
fn a_turn_is_a_first_attempt_its_recorded_reply_is_how_it_ended_and_a_refused_message_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let install = Install::new(json!([
        on("PUBLISH-YOURSELF", act("t.publish")),
        on("MSG-1:", reply(&recorded(1), json!([])))
    ]))
    .chatbot(json!({ "turns_per_hour": 2 }));
    let (cfg, turns, ev) = record(dir.path(), &install, |k| {
        say(k, &message(1));
        say(k, "PUBLISH-YOURSELF now");
        say(k, "REFUSED-MESSAGE three");
        k.log().read_all().unwrap()
    });
    // What the conversation must hold for the test to say anything: a turn
    // retried, its failure, and a refused message.
    assert!(
        in_chat(&ev, "role.invoked")
            .iter()
            .any(|e| e.payload["attempt"].as_u64() > Some(1)),
        "no turn was retried"
    );
    let failed = in_chat(&ev, "chat.failed");
    assert_eq!(failed.len(), 1);
    let reason = failed[0].payload["reason"].as_str().unwrap();
    let refused = in_chat(&ev, "chat.refused");
    assert_eq!(refused.len(), 1, "the third message was not refused");
    assert_eq!(turns.len(), 2, "{turns:#?}");

    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());
    assert!(
        says_count(line_with(&ran.stdout, "Replaying"), 2, "chat turn"),
        "{}",
        ran.stdout
    );
    let replayed: BTreeSet<String> = replays(&k.data)
        .iter()
        .map(|r| r["invocation"].as_str().unwrap().to_owned())
        .collect();
    let expected: BTreeSet<String> = turns.iter().map(|t| t.invocation.clone()).collect();
    assert_eq!(replayed, expected);

    let shown = byleave(&k.data, &["replays", "--run", &run_id(&ran.stdout)]);
    assert!(shown.success, "{}", shown.show());
    assert!(shown.stdout.contains(&recorded(1)), "{}", shown.stdout);
    let head = reason.split(';').next().unwrap();
    assert!(
        shown.stdout.contains(head),
        "the failed turn's recorded reply is its reason {head:?}:\n{}",
        shown.stdout
    );
    assert!(
        !shown.stdout.contains("REFUSED-MESSAGE"),
        "{}",
        shown.stdout
    );
}

/// Behavior: "The trigger is its cause: `chat.said` → `{from: "owner",
/// text}`; `chat.goal_finished` → `{from: "kernel", text}`, saying which goal
/// ended and its outcome [default]."
#[test]
fn a_goal_end_turns_trigger_is_the_kernels_naming_the_goal_and_its_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns, goal) = sensitive_conversation(dir.path());
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());

    let runs = stored_runs(&k.data);
    assert_eq!(runs.len(), 1, "{runs:#?}");
    let stored = runs[0]["turns"].as_array().expect("the run's turns");
    let trigger_of = |t: &Turn| {
        stored
            .iter()
            .find(|s| s["invocation"] == t.invocation.as_str())
            .unwrap_or_else(|| panic!("turn {} is not in the run: {stored:#?}", t.invocation))
            ["trigger"]
            .clone()
    };
    let owner = trigger_of(&turns[0]);
    assert_eq!(owner["from"], "owner", "{owner}");
    assert_eq!(owner["text"], message(1), "{owner}");
    let kernel = trigger_of(&turns[2]);
    assert_eq!(kernel["from"], "kernel", "{kernel}");
    let text = kernel["text"].as_str().unwrap();
    assert!(text.contains(&goal), "which goal: {text}");
    assert!(text.contains("completed"), "its outcome: {text}");

    // And as `byleave replays --run` prints it.
    let shown = byleave(&k.data, &["replays", "--run", &run_id(&ran.stdout)]);
    assert!(shown.success, "{}", shown.show());
    assert!(shown.stdout.contains(&goal), "{}", shown.stdout);
}

/// Behavior: "The window: `--since D` → from 00:00 UTC of D; `--until D` →
/// to the end of D, UTC." Turns made today are in `--since today --until
/// today`, and in no window that ends yesterday or starts tomorrow.
#[test]
fn the_window_runs_from_the_start_of_since_to_the_end_of_until() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 2);
    let t = turns[0].started_ms;
    let (today, yesterday, tomorrow) = (date_of(t), date_of(t - DAY_MS), date_of(t + DAY_MS));
    let k = byleave_run(dir.path(), &cfg);

    let ran = chat_replay(
        &k.data,
        &[
            "--since", &tomorrow, "--until", &tomorrow, "--model", "qwen",
        ],
    );
    assert!(ran.success, "{}", ran.show());
    assert!(says_count(&ran.stdout, 0, "chat turn"), "{}", ran.stdout);
    let ran = chat_replay(
        &k.data,
        &[
            "--since", &yesterday, "--until", &yesterday, "--model", "qwen",
        ],
    );
    assert!(ran.success, "{}", ran.show());
    assert!(says_count(&ran.stdout, 0, "chat turn"), "{}", ran.stdout);
    assert!(finished(&k.data).is_empty());

    let ran = chat_replay(
        &k.data,
        &["--since", &today, "--until", &today, "--model", "qwen"],
    );
    assert!(ran.success, "{}", ran.show());
    assert!(
        says_count(line_with(&ran.stdout, "Replaying"), 2, "chat turn"),
        "{}",
        ran.stdout
    );
    assert_eq!(finished(&k.data).len(), 2);
}

/// Behavior: "Order: turns oldest first. For each turn, each candidate in
/// the order given. One replay at a time."
#[test]
fn turns_are_replayed_oldest_first_each_candidate_in_the_order_given_one_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    // Given in an order that is not the names' own.
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());

    let done = finished(&k.data);
    let order: Vec<(String, String)> = done
        .iter()
        .map(|e| {
            (
                e.payload["invocation"].as_str().unwrap().to_owned(),
                e.payload["model"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = turns
        .iter()
        .flat_map(|t| ["qwen", "claude"].map(|m| (t.invocation.clone(), m.to_owned())))
        .collect();
    assert_eq!(order, expected);

    // Each replay started once the one before it had finished.
    let all = replays(&k.data);
    let started = |e: &Event| {
        all.iter().find(|r| r["id"] == e.payload["replay"]).unwrap()["time_ms"]
            .as_i64()
            .unwrap()
    };
    for pair in done.windows(2) {
        assert!(
            started(&pair[1]) >= pair[0].time_ms,
            "a replay started before the one before it finished: {pair:#?}"
        );
    }
}

/// Behavior: "A day's budget refuses the candidate's calls (D-47) → that
/// turn is `refused` for that candidate, and the run goes on."
#[test]
fn a_days_budget_that_refuses_a_candidate_refuses_the_turn_and_the_run_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let install = Install::new(chat_rules(3));
    let (cfg, turns, ()) = record(dir.path(), &install, |k| {
        for i in 1..=3 {
            say(k, &message(i));
        }
        // The installation's day: room for one more model call today.
        let ev = k.log().read_all().unwrap();
        let used = of_type(&ev, "model.called").len();
        ok(k.handle_human(HumanRequest::SetPolicy {
            key: "budget.day.model_calls".into(),
            value: json!(used + 1),
            pack: None,
            global: true,
        }));
    });
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());

    // The first turn's replay spent the day; the other two were refused, and
    // the run went on to them.
    let got = totals(&ran.stdout, "qwen");
    assert_eq!(got.replies, 1, "{}", ran.stdout);
    assert_eq!(got.failed_or_refused, 2, "{}", ran.stdout);
    let runs = stored_runs(&k.data);
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(runs[0]["status"], "finished", "{}", runs[0]);
    let record = runs[0].to_string();
    assert_eq!(record.matches(r#""refused""#).count(), 2, "{record}");
}

/// Behavior: "A replay that ends with no proposal (its `error`) → that turn
/// is failed for that candidate."
#[test]
fn a_replay_that_ends_with_no_proposal_is_a_failed_turn() {
    let dir = tempfile::tempdir().unwrap();
    let install = Install::new(chat_rules(2))
        .qwen(json!([{ "error": "QWEN-SIMULATED-FAILURE" }]))
        .extra(json!({ "max_attempts": 1 }));
    let (cfg, turns, ()) = record(dir.path(), &install, |k| {
        say(k, &message(1));
        say(k, &message(2));
    });
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(
        &k.data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    assert!(ran.success, "{}", ran.show());

    assert!(
        replays(&k.data)
            .iter()
            .filter(|r| r["model"] == "qwen")
            .all(|r| r["error"].is_string()),
        "the scripted failure gave no proposal"
    );
    let qwen = totals(&ran.stdout, "qwen");
    assert_eq!(
        (qwen.replies, qwen.failed_or_refused),
        (0, 2),
        "{}",
        ran.stdout
    );
    let claude = totals(&ran.stdout, "claude");
    assert_eq!(
        (claude.replies, claude.failed_or_refused),
        (2, 0),
        "{}",
        ran.stdout
    );
    // `--run` shows why.
    let shown = byleave(&k.data, &["replays", "--run", &run_id(&ran.stdout)]);
    assert!(shown.success, "{}", shown.show());
    assert!(
        shown.stdout.contains("QWEN-SIMULATED-FAILURE"),
        "{}",
        shown.stdout
    );
}

/// Behavior: "That includes an input expired under retention (D-60)."
#[test]
fn a_turn_whose_input_expired_under_retention_is_failed() {
    let dir = tempfile::tempdir().unwrap();
    let install = Install::new(chat_rules(2));
    let (cfg, turns, ()) = record(dir.path(), &install, |k| {
        say(k, &message(1));
        say(k, &message(2));
        ok(k.handle_human(HumanRequest::SetPolicy {
            key: "retention.days".into(),
            value: json!(0),
            pack: None,
            global: true,
        }));
        let ev = k.log().read_all().unwrap();
        for s in in_chat(&ev, "role.started") {
            assert!(
                k.log()
                    .get_json(s.payload["input"].as_str().unwrap())
                    .unwrap()
                    .is_none(),
                "the turn's input did not expire"
            );
        }
    });
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());

    let got = totals(&ran.stdout, "qwen");
    assert_eq!(
        (got.replies, got.failed_or_refused),
        (0, 2),
        "{}",
        ran.stdout
    );
    let shown = byleave(&k.data, &["replays", "--run", &run_id(&ran.stdout)]);
    assert!(shown.success, "{}", shown.show());
    assert!(shown.stdout.contains("expired"), "{}", shown.stdout);
}

/// Slow candidates: each call takes 3 s, so a run of 3 turns lasts long
/// enough to stop it partway.
fn slow(cfg: &Path) {
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(cfg).unwrap()).unwrap();
    text["models"]["qwen"]["settings"]["rules"] =
        json!([{ "text": reply(QWEN_SAYS, json!([])), "sleep_ms": 3000 }]);
    std::fs::write(cfg, text.to_string()).unwrap();
}

/// The runs as `byleave replays --runs` lists them.
fn listed_runs(data: &Path) -> String {
    let listed = byleave(data, &["replays", "--runs"]);
    assert!(listed.success, "{}", listed.show());
    listed.stdout
}

/// Behavior: "The kill switch: engaged during → the run stops, its status is
/// `stopped`, and the command says so with the totals so far."
#[test]
fn the_kill_switch_engaged_during_a_run_stops_it_and_the_command_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    slow(&cfg);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let mut cmd = watch_chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    cmd.until_line("Left by --limit");
    let kill = byleave(&k.data, &["kill", "--reason", "stop everything"]);
    assert!(kill.success, "{}", kill.show());
    let out = cmd.finish();

    assert!(
        finished(&k.data).len() < turns.len(),
        "the run did not stop: {out}"
    );
    assert!(
        out.contains("stopped"),
        "the command did not say so:\n{out}"
    );
    let got = totals(&out, "qwen");
    assert!(got.replies < turns.len() as u64, "{out}");
    assert!(listed_runs(&k.data).contains("stopped"));
    let runs = stored_runs(&k.data);
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(runs[0]["status"], "stopped", "{}", runs[0]);
}

/// Behavior: "The kernel stops mid-run → the run is not resumed. A run
/// record still `running` when the kernel starts is read as `stopped`
/// [default]."
#[test]
fn a_run_the_kernel_stopped_is_not_resumed_and_reads_as_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    slow(&cfg);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let data = k.data.clone();
    let mut cmd = watch_chat_replay(&data, &["--since", &since, "--model", "qwen"]);
    cmd.until_line("Left by --limit");
    // The kernel stops, mid-run.
    drop(k);
    let _ = cmd.finish();
    let done = finished(&data).len();
    assert!(
        done < turns.len(),
        "the run ended before the kernel stopped"
    );

    let k = byleave_run(dir.path(), &cfg);
    assert!(
        listed_runs(&k.data).contains("stopped"),
        "the run is not read as stopped"
    );
    // Long enough for two more of its replays, had it been resumed.
    std::thread::sleep(Duration::from_secs(8));
    assert_eq!(finished(&k.data).len(), done, "the run was resumed");
}

/// Behavior: "The command is stopped (Ctrl-C) → the run goes on in the
/// kernel [default]."
#[test]
fn a_run_goes_on_in_the_kernel_when_the_command_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 3);
    slow(&cfg);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let mut cmd = watch_chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    cmd.until_line("Left by --limit");
    // The command is stopped.
    drop(cmd);

    let deadline = Instant::now() + Duration::from_secs(120);
    while finished(&k.data).len() < turns.len() {
        assert!(
            Instant::now() < deadline,
            "the run did not go on: {} of {} replays",
            finished(&k.data).len(),
            turns.len()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let listed = listed_runs(&k.data);
        if listed.contains("finished") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the run did not finish:\n{listed}"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Behavior: "Retention (D-60): `ReplayStore::expire` removes runs older
/// than the period, as it does replays." A period of 0 days expires what is
/// older than now.
#[test]
fn retention_removes_runs_older_than_the_period() {
    let dir = tempfile::tempdir().unwrap();
    let (cfg, turns) = conversation(dir.path(), 1);
    let (since, _) = week_of(&turns);
    let k = byleave_run(dir.path(), &cfg);
    let ran = chat_replay(&k.data, &["--since", &since, "--model", "qwen"]);
    assert!(ran.success, "{}", ran.show());
    let id = run_id(&ran.stdout);
    assert!(listed_runs(&k.data).contains(&id));
    assert_eq!(stored_runs(&k.data).len(), 1);

    let set = byleave(
        &k.data,
        &["policy", "set", "retention.days", "0", "--global"],
    );
    assert!(set.success, "{}", set.show());
    assert!(stored_runs(&k.data).is_empty(), "the run was kept");
    assert!(!listed_runs(&k.data).contains(&id));
}
