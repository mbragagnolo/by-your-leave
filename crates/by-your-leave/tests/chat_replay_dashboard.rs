//! Functional test for issue #80, part 2 of #78 (FR-BOT-4), against the real
//! kernel: the dashboard's reads of chat replay runs, `GET
//! /api/replay-runs` and `GET /api/replay-run?run=ID`, pass the kernel's
//! `ReplayRuns` read. The server's checks and the pages are tested against a
//! stand-in kernel in `by-your-leave-dashboard`'s `chat_replay_view.rs`.
//! Written from the brief alone, before the build.
//!
//! A conversation with the chatbot is recorded through the owner's channel,
//! then `byleave run` serves it, `byleave replay --chat` makes two runs, and
//! `byleave-dashboard` is asked for them as the page asks. A kernel opens on
//! Windows only (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test chat_replay_dashboard`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
        cmd.args(["build", "-q"]);
        for p in [
            "byleave",
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-dashboard",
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

/// The chatbot's reply, proposing nothing.
fn reply(text: &str) -> String {
    json!({ "work": { "reply": text, "requests": [] } }).to_string()
}

const CHAT: &str = "CHATBOT-TALKS";
const QWEN_SAYS: &str = "QWEN-SAYS-7d1e";
const CLAUDE_SAYS: &str = "CLAUDE-SAYS-2b9c";

/// One pack, `notes`; the chatbot on the local `chat`; two candidates, `qwen`
/// behind an adapter that declares only `localhost` (local) and `claude`
/// behind one that declares a provider (hosted).
fn setup(root: &Path) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "chat",
                "instructions": "NOTES-WRITER",
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let binding = |adapter: &str, model: &str, rules: Value| {
        json!({
            "adapter": adapter,
            "settings": { "model": model, "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
            "context_tokens": 32000
        })
    };
    // The newest message's rule first: the conversation holds every turn.
    let chat_rules = json!([
        { "when_contains": "MSG-2:", "text": reply("RECORDED-REPLY-2") },
        { "when_contains": "MSG-1:", "text": reply("RECORDED-REPLY-1") }
    ]);
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": {
            "ollama": { "command": bin("byleave-model-scripted"), "network": ["localhost:11434"] },
            "cloudy": { "command": bin("byleave-model-scripted"), "network": ["api.anthropic.com:443"] }
        },
        "models": {
            "chat": binding("ollama", "scripted-chat", chat_rules),
            "qwen": binding("ollama", "scripted-qwen", json!([{ "text": reply(QWEN_SAYS) }])),
            "claude": binding("cloudy", "scripted-claude", json!([{ "text": reply(CLAUDE_SAYS) }]))
        },
        "chatbot": { "model": "chat", "instructions": CHAT }
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

/// Two owner messages, each answered by the chatbot, recorded through the
/// owner's channel as `byleave run` does.
fn record(root: &Path, cfg: &Path) {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    let mut k = Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
    for i in 1..=2 {
        ok(k.handle_human(HumanRequest::Say {
            text: format!("MSG-{i}: tell me something"),
        }));
        k.run_until_idle().unwrap();
    }
}

/// A process the test started, stopped when the test ends, passed or failed.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn byleave_run(data: &Path, cfg: &Path) -> Stopped {
    let kernel = Stopped(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(data)
            .arg("--config")
            .arg(cfg)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

/// `byleave replay --chat <args> --data DATA`, waited for.
fn chat_replay(data: &Path, args: &[&str]) {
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
    let mut out = child.0.stdout.take().unwrap();
    let mut err = child.0.stderr.take().unwrap();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        out.read_to_string(&mut s).ok();
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        err.read_to_string(&mut s).ok();
        s
    });
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(s) = child.0.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "the run did not finish");
        std::thread::sleep(Duration::from_millis(100));
    };
    let (out, err) = (out_t.join().unwrap(), err_t.join().unwrap());
    assert!(
        status.success(),
        "`byleave replay --chat {}` failed:\n{out}\n{err}",
        args.join(" ")
    );
}

/// The UTC date of `ms` since the Unix epoch (H. Hinnant's
/// `civil_from_days`).
fn date_of(ms: i64) -> String {
    const DAY_MS: i64 = 86_400_000;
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

/// `byleave-dashboard` on `data`, and a session on it.
fn dashboard(data: &Path) -> (Stopped, SocketAddr, String) {
    let mut server = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = server.stdout.take().unwrap();
    let server = Stopped(server);
    let mut link = String::new();
    BufReader::new(stdout).read_line(&mut link).unwrap();
    let (host, path) = link
        .trim()
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("no link: {link:?}"))
        .split_once('/')
        .unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let (_, head) = send(addr, "GET", &format!("/{path}"), None);
    let token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap_or_else(|| panic!("no session: {head}"))
        .to_owned();
    (server, addr, token)
}

/// One request; its status and, for a session's request, its body, or else
/// its head.
fn send(addr: SocketAddr, method: &str, path: &str, token: Option<&str>) -> (u16, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(t) = token {
        text.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    if method != "GET" {
        text.push_str("Content-Length: 0\r\n");
    }
    text.push_str("\r\n");
    c.write_all(text.as_bytes()).unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, if token.is_some() { body } else { head }.to_owned())
}

fn read(addr: SocketAddr, path: &str, token: &str) -> Value {
    let (status, body) = send(addr, "GET", path, Some(token));
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap_or_else(|e| panic!("{path}: not JSON ({e}): {body}"))
}

/// Done when: "`GET /api/replay-runs` returns the runs, newest first, each
/// with: its id, start time, window, candidates, status; its totals per
/// candidate ...". "`GET /api/replay-run?run=ID` returns one run with its
/// turns; an unknown id → 404; no `run=` → 400." "A `POST` to either path →
/// 405." Behavior: "Both routes read through the kernel
/// (`HumanRequest::ReplayRuns`)". Against runs the real kernel made.
#[test]
fn the_dashboard_reads_chat_replay_runs_from_the_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    record(dir.path(), &cfg);
    let data = dir.path().join("data");
    let _kernel = byleave_run(&data, &cfg);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let since = date_of(now - 6 * 86_400_000);
    chat_replay(&data, &["--since", &since, "--model", "qwen"]);
    chat_replay(
        &data,
        &["--since", &since, "--model", "qwen", "--model", "claude"],
    );
    let (_server, addr, token) = dashboard(&data);

    // The runs, as the kernel reads them: the newer, on two candidates,
    // first.
    let runs = read(addr, "/api/replay-runs", &token);
    assert_eq!(
        runs,
        ok(human::request(&data, HumanRequest::ReplayRuns { run: None }).unwrap())
    );
    let list = runs.as_array().unwrap_or_else(|| panic!("{runs}"));
    assert_eq!(list.len(), 2, "{runs}");
    assert_eq!(list[0]["models"], json!(["qwen", "claude"]), "{runs}");
    assert_eq!(list[1]["models"], json!(["qwen"]), "{runs}");
    for run in list {
        for field in ["id", "time_ms", "since_ms", "until_ms", "status", "totals"] {
            assert!(!run[field].is_null(), "a run has no {field}: {run}");
        }
        assert_eq!(run["status"], "finished", "{run}");
        for m in run["models"].as_array().unwrap() {
            let t = &run["totals"][m.as_str().unwrap()];
            for field in [
                "replies",
                "failed_or_refused",
                "left_out",
                "tokens",
                "time_ms",
            ] {
                assert!(t[field].is_u64(), "{m}'s totals have no {field}: {run}");
            }
            assert_eq!(t["replies"], 2, "both turns replied on {m}: {run}");
        }
    }

    // One run, with its turns.
    let id = list[0]["id"].as_str().unwrap();
    let path = format!("/api/replay-run?run={id}");
    let run = read(addr, &path, &token);
    assert_eq!(
        run,
        ok(human::request(
            &data,
            HumanRequest::ReplayRuns {
                run: Some(id.to_owned())
            }
        )
        .unwrap())
    );
    let turns = run["turns"].as_array().unwrap_or_else(|| panic!("{run}"));
    assert_eq!(turns.len(), 2, "{run}");
    for turn in turns {
        assert_eq!(turn["candidates"]["qwen"]["reply"], QWEN_SAYS, "{turn}");
        assert_eq!(turn["candidates"]["claude"]["reply"], CLAUDE_SAYS, "{turn}");
    }

    let (status, body) = send(
        addr,
        "GET",
        "/api/replay-run?run=019b1c00-0000-7000-8000-0000000000ff",
        Some(&token),
    );
    assert_eq!(status, 404, "an unknown run: {body}");
    let (status, body) = send(addr, "GET", "/api/replay-run", Some(&token));
    assert_eq!(status, 400, "no run: {body}");
    for path in ["/api/replay-runs", path.as_str()] {
        let (status, body) = send(addr, "POST", path, Some(&token));
        assert_eq!(status, 405, "POST {path}: {body}");
    }
    // Nothing the dashboard was asked started a run.
    let after = ok(human::request(&data, HumanRequest::ReplayRuns { run: None }).unwrap());
    assert_eq!(after.as_array().map(Vec::len), Some(2), "{after}");
}
