//! Regression test for issue #82: the dashboard offers to cancel a goal the
//! kernel already holds finished.
//!
//! A goal whose work no checker checks is done once that work is produced.
//! Its status stays `produced`, and the kernel refuses to cancel it: "that
//! goal is already finished". Yet the goal's view on the dashboard still
//! shows **Cancel this goal…**: the page decides from the status alone, and
//! the goal-tree read it draws from (`GET /api/tree`) gives it nothing to
//! tell this goal from one whose work is still waiting for its checker,
//! which is also `produced` and may still be cancelled. Seen on a goal under
//! an open root, in the verification of #70 and #72.
//!
//! Expected: the read the page draws a goal's view from says whether the
//! goal is finished, as the kernel judges it, so that the page offers the
//! cancel only for a goal that isn't: a produced goal with no checker reads
//! as finished, a produced goal awaiting its check does not, and a
//! completed goal reads as finished as it does today.
//!
//! The page's own drawing is checked by the verification of the fix, not
//! here (no browser runs in these tests). What is checked is what the
//! dashboard server hands the page: a goal reads as finished when its node
//! says `finished: true` (beside `goal`, or in it) or its status is one the
//! page already treats as finished (`completed`, `failed`, `cancelled`).
//!
//! It runs the real binaries, with scripted models, like the D-109 tests.
//! Windows only until the Linux sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test issue82_cancel_finished_goal`
#![cfg(windows)]

use by_your_leave::human;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Markers in the roles' instructions, which the scripted models answer by.
const NOTES_WRITER: &str = "NOTES-WRITER";
const REVIEWED_WRITER: &str = "REVIEWED-WRITER";
const APPROVED_WRITER: &str = "APPROVED-WRITER";
/// A checker whose model takes ten minutes: its check stays pending.
const SLOW_CHECKER: &str = "SLOW-CHECKER";
/// A checker that passes the work at once.
const QUICK_CHECKER: &str = "QUICK-CHECKER";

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

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn pack(root: &Path, name: &str, roles: Value) {
    write_file(
        &root.join("packs").join(name).join("pack.json"),
        &json!({
            "format": 1, "name": name, "version": "1.0.0",
            "description": format!("The {name} pack."),
            "roles": roles
        })
        .to_string(),
    );
}

fn writer(marker: &str) -> Value {
    json!({
        "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
        "instructions": marker,
        "output_schema": { "type": "object", "required": ["summary"] }
    })
}

fn checker(marker: &str) -> Value {
    json!({ "name": "checker", "checks": "writer", "model": "c", "instructions": marker })
}

/// Three packs, each with a writer woken by its goals:
/// - `notes`: no checker, so its goal is done once its note is produced;
/// - `reviewed`: a checker that takes ten minutes, so its goal stays
///   produced with its check pending;
/// - `approved`: a checker that passes the work, so its goal completes.
fn setup(root: &Path) -> PathBuf {
    pack(root, "notes", json!([writer(NOTES_WRITER)]));
    pack(
        root,
        "reviewed",
        json!([writer(REVIEWED_WRITER), checker(SLOW_CHECKER)]),
    );
    pack(
        root,
        "approved",
        json!([writer(APPROVED_WRITER), checker(QUICK_CHECKER)]),
    );
    let note = work(json!({ "summary": "a note" }));
    let m = json!([
        { "when_contains": NOTES_WRITER, "text": note },
        { "when_contains": REVIEWED_WRITER, "text": note },
        { "when_contains": APPROVED_WRITER, "text": note }
    ]);
    let pass = work(json!({ "passed": true, "reasons": [] }));
    let c = json!([
        { "when_contains": SLOW_CHECKER, "sleep_ms": 600_000, "text": pass },
        { "when_contains": QUICK_CHECKER, "text": pass }
    ]);
    let binding = |model: &str, rules: Value| {
        json!({
            "adapter": "scripted",
            "settings": { "model": model, "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        })
    };
    let cfg = json!({
        "packs": ["notes", "reviewed", "approved"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": {
            "m": binding("scripted-m", m),
            "c": binding("scripted-c", c)
        }
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

/// A process this test started, stopped when the test ends however it
/// ends. The kernel's agents run in a job that closes with it.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_kernel(data: &Path, cfg: &Path) -> Killed {
    let kernel = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(data)
        .arg("--config")
        .arg(cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let kernel = Killed(kernel);
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    match human::request(data, request).unwrap() {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    }
}

fn get(addr: SocketAddr, path: &str, token: &str) -> (u16, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        body.to_owned(),
    )
}

/// `byleave-dashboard` on `data`, and a session on it.
fn dashboard(data: &Path) -> (Killed, SocketAddr, String) {
    let mut server = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = server.stdout.take().unwrap();
    let server = Killed(server);
    let mut link = String::new();
    BufReader::new(out).read_line(&mut link).unwrap();
    let (host, path) = link
        .trim()
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let mut c = TcpStream::connect(addr).unwrap();
    write!(
        c,
        "GET /{path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let token = raw
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap_or_else(|| panic!("no session: {raw}"))
        .to_owned();
    (server, addr, token)
}

fn status(data: &Path, goal: &str) -> String {
    ask(
        data,
        HumanRequest::GoalTree {
            goal: goal.to_owned(),
        },
    )["goal"]["status"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// Wait until each goal has the status given.
fn wait_for(data: &Path, goals: &[(&str, &str)]) {
    let started = Instant::now();
    loop {
        let now: Vec<String> = goals.iter().map(|(g, _)| status(data, g)).collect();
        if goals.iter().zip(&now).all(|((_, want), got)| got == want) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the goals did not reach {goals:?}: {now:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The goal-tree read the page draws a goal's view from, through the
/// dashboard as the page asks for it.
fn tree(addr: SocketAddr, token: &str, goal: &str) -> Value {
    let (code, body) = get(addr, &format!("/api/tree?goal={goal}"), token);
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// Whether the read tells the page the goal is finished: `finished: true`
/// on its node or in its goal, or a status the page treats as finished.
fn reads_finished(tree: &Value) -> bool {
    tree["finished"] == true
        || tree["goal"]["finished"] == true
        || ["completed", "failed", "cancelled"]
            .contains(&tree["goal"]["status"].as_str().unwrap_or(""))
}

/// #82: "The goal's view still shows **Cancel this goal…**" for a produced
/// goal with no checker, which the kernel refuses to cancel as "already
/// finished"; a produced goal awaiting its check still shows it, and the
/// other statuses behave as today.
#[test]
fn a_produced_goal_with_no_checker_reads_as_finished_on_the_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let _kernel = start_kernel(&data, &cfg);

    // As seen: goals filed under an open root.
    let root = ask(
        &data,
        HumanRequest::OpenRoot {
            description: "Ship the release".into(),
            budgets: None,
        },
    )["goal"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = |pack: &str, description: &str| {
        ask(
            &data,
            HumanRequest::FileGoal {
                under: root.clone(),
                description: description.into(),
                project: None,
                simulate: false,
                pack: Some(pack.into()),
            },
        )["goal"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let done = file("notes", "Write the release note");
    let checking = file("reviewed", "Write the reviewed note");
    let completed = file("approved", "Write the approved note");
    wait_for(
        &data,
        &[
            (&done, "produced"),
            (&checking, "produced"),
            (&completed, "completed"),
        ],
    );

    // The kernel holds the goal with no checker finished: its cancel is
    // refused.
    match human::request(
        &data,
        HumanRequest::CancelGoal {
            goal: done.clone(),
            reason: "no longer needed".into(),
        },
    )
    .unwrap()
    {
        HumanResponse::Error { message } => {
            assert!(message.contains("already finished"), "{message}")
        }
        other => panic!("the kernel took the cancel of a finished goal: {other:?}"),
    }

    let (_server, addr, token) = dashboard(&data);

    let read = tree(addr, &token, &done);
    assert!(
        reads_finished(&read),
        "#82: the dashboard's goal-tree read does not say that this produced goal with \
         no checker is finished, so the page offers \"Cancel this goal…\" for a goal the \
         kernel refuses to cancel as \"already finished\": {read}"
    );

    // A produced goal whose check is pending is still running: the page
    // must still offer its cancel.
    let read = tree(addr, &token, &checking);
    assert!(
        !reads_finished(&read),
        "a produced goal awaiting its check reads as finished: {read}"
    );
    // A completed goal reads as finished, as today.
    let read = tree(addr, &token, &completed);
    assert!(
        reads_finished(&read),
        "a completed goal reads as open: {read}"
    );

    // And the kernel agrees that the goal awaiting its check may be
    // cancelled.
    let cancelled = ask(
        &data,
        HumanRequest::CancelGoal {
            goal: checking.clone(),
            reason: "no longer needed".into(),
        },
    );
    assert!(
        cancelled["cancelled"]
            .as_array()
            .is_some_and(|c| c.iter().any(|g| g == checking.as_str())),
        "the goal awaiting its check was not cancelled: {cancelled}"
    );
}
