//! Functional test for issue #70 against the real kernel: the dashboard's
//! read of a goal's result, `GET /api/result?goal=<id>`, passes the
//! kernel's `GoalResult` read (D-109). The server's checks on it are tested
//! against a stand-in kernel in `by-your-leave-dashboard`'s
//! `d109_results_and_deadlines.rs`, with the pages. Written from the brief
//! alone, before the build. Windows only until the Linux sandbox exists
//! (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test d109_dashboard_result`
#![cfg(windows)]

use by_your_leave::human;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MARKUP: &str = "<b>bold</b> <script>alert(1)</script> <img src=x onerror=alert(2)>";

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

/// One pack, `notes`, whose writer hands in a note with markup in it.
fn setup(root: &Path) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": "NOTES-WRITER",
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let note = json!({ "work": { "summary": "a note", "text": MARKUP } });
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m",
                          "rules": [{ "when_contains": "NOTES-WRITER", "text": note.to_string() }] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } }
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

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
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    Killed(kernel)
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
    let mut link = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut link)
        .unwrap();
    let server = Killed(server);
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

/// What the user sees: "`GET /api/result?goal=<id>` on the desktop
/// dashboard. It passes the kernel's existing `HumanRequest::GoalResult`
/// read ... An unknown goal → 404. A malformed id → 400."
#[test]
fn the_dashboard_reads_a_goal_s_result_from_the_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let _kernel = start_kernel(&data, &cfg);
    let goal = ask(
        &data,
        HumanRequest::SubmitGoal {
            description: "Write a note".into(),
            project: None,
            simulate: false,
            pack: Some("notes".into()),
        },
    )["goal"]
        .as_str()
        .unwrap()
        .to_owned();
    // The goal hands in its note.
    let started = Instant::now();
    while ask(&data, HumanRequest::GoalResult { goal: goal.clone() })["output"].is_null() {
        assert!(started.elapsed() < Duration::from_secs(60), "no result");
        std::thread::sleep(Duration::from_millis(200));
    }
    let (_server, addr, token) = dashboard(&data);

    let (status, body) = get(addr, &format!("/api/result?goal={goal}"), &token);
    assert_eq!(status, 200, "{body}");
    let read: Value = serde_json::from_str(&body).unwrap();
    // The kernel's read, as the kernel gives it: the note, markup and all.
    assert_eq!(read["output"]["text"], MARKUP, "{read}");
    assert_eq!(read, ask(&data, HumanRequest::GoalResult { goal }));

    let (status, body) = get(
        addr,
        "/api/result?goal=01a26fc7-0000-7000-8000-000000000000",
        &token,
    );
    assert_eq!(status, 404, "an unknown goal: {body}");
    for malformed in [
        "/api/result?goal=not-a-goal-id",
        "/api/result?goal=",
        "/api/result",
    ] {
        let (status, body) = get(addr, malformed, &token);
        assert_eq!(status, 400, "{malformed}: {body}");
    }
}
