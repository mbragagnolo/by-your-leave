//! Stage C part 2 exit criteria (`docs/ROADMAP.md`) against the real kernel
//! and the real `byleave`: a goal entered, filed and cancelled from a page,
//! the kill switch engaged there, and decisions handed over to `byleave` in
//! a window of its own (D-94). With no device enrolled, `byleave` sends a
//! decision as it does on the command line; the Windows Hello prompt is the
//! manual check's (`docs/milestones/CHAT_C.md`). The server's refusals are
//! tested against stand-ins in `by-your-leave-dashboard`'s tests. Windows
//! only (D-26).
#![cfg(windows)]

use by_your_leave::human;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
            "by-your-leave-tool-scripted",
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

/// One pack, `notes`, whose writer asks to publish: a class 2 action, which
/// waits for the owner at the default threshold.
fn setup(root: &Path) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": "NOTES-WRITER",
                "output_schema": { "type": "object", "required": ["summary"] },
                "tools": ["t.publish"]
            }]
        })
        .to_string(),
    );
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [{
                "name": "t.publish", "description": "a test tool",
                "input_schema": { "type": "object" }, "class": 2,
                "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    );
    let action = json!({ "action": { "tool": "t.publish", "arguments": { "text": "<img src=x onerror=alert(1)>" } } });
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m",
                          "rules": [{ "when_contains": "NOTES-WRITER", "text": action.to_string() }] },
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

fn get(addr: SocketAddr, path: &str, token: Option<&str>) -> (u16, String, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{auth}\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_owned(), body.to_owned())
}

fn read(addr: SocketAddr, path: &str, token: &str) -> Value {
    let (status, _, body) = get(addr, path, Some(token));
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap()
}

fn post(addr: SocketAddr, path: &str, token: &str, body: &Value) -> (u16, Value) {
    let body = body.to_string();
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        c,
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Authorization: Bearer {token}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    match human::request(data, request).unwrap() {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    }
}

/// The `byleave` processes the server started for `data`, by their command
/// lines, which the operating system keeps as the arguments were passed.
fn handed_over(data: &Path) -> Vec<(u32, String)> {
    let script = "Get-CimInstance Win32_Process -Filter \"Name='byleave.exe'\" | \
                  ForEach-Object { \"$($_.ProcessId)`t$($_.CommandLine)\" }";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .unwrap();
    let data = data.to_string_lossy().to_string();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, line) = l.split_once('\t')?;
            if !(line.contains("--window") && line.contains(&data)) {
                return None;
            }
            Some((pid.trim().parse().ok()?, line.to_owned()))
        })
        .collect()
}

/// Wait for the one `byleave` window started for `data`, give back its
/// command line and close it, as the owner would.
fn the_window(data: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let found = handed_over(data);
        if let [(pid, line)] = found.as_slice() {
            close(*pid);
            return line.clone();
        }
        assert!(found.len() < 2, "two windows: {found:?}");
        assert!(Instant::now() < deadline, "no `byleave` window was started");
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn close(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Closes every `byleave` window left for `data`, should the test fail.
struct Windows(PathBuf);

impl Drop for Windows {
    fn drop(&mut self) {
        for (pid, _) in handed_over(&self.0) {
            close(pid);
        }
    }
}

/// Wait until `check` holds of the status.
fn until(data: &Path, what: &str, check: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let s = ask(data, HumanRequest::Status);
        if check(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "waiting for {what}: {s}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn goals_and_decisions_from_the_dashboard_reach_the_kernel_as_the_owner_s() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let _kernel = start_kernel(&data, &cfg);
    let _windows = Windows(data.clone());

    let mut dashboard = Command::new(bin("byleave"))
        .args(["dashboard", "--no-browser", "--data"])
        .arg(&data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut link = String::new();
    BufReader::new(dashboard.stdout.take().unwrap())
        .read_line(&mut link)
        .unwrap();
    let _dashboard = Killed(dashboard);
    let rest = link.trim().strip_prefix("http://").unwrap().to_owned();
    let (host, path) = rest.split_once('/').unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let (_, head, _) = get(addr, &format!("/{path}"), None);
    let token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap()
        .to_owned();

    // A goal entered on a page is the human's (FR-OWN-5).
    let (status, r) = post(
        addr,
        "/api/goals",
        &token,
        &json!({ "description": "Publish a note", "pack": "notes" }),
    );
    assert_eq!(status, 200, "{r}");
    let goal = r["goal"].as_str().unwrap().to_owned();
    let events = ask(&data, HumanRequest::GoalEvents { goal: goal.clone() });
    let submitted = events
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event_type"] == "goal.submitted")
        .unwrap();
    assert_eq!(submitted["actor"]["kind"], "human", "{submitted}");

    // Filed under an open root, it is shown under that root.
    let root = ask(
        &data,
        HumanRequest::OpenRoot {
            description: "A long piece of work".into(),
            budgets: None,
        },
    )["goal"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, r) = post(
        addr,
        "/api/goals",
        &token,
        &json!({ "description": "Its first part", "pack": "notes", "under": root }),
    );
    assert_eq!(status, 200, "{r}");
    let filed = r["goal"].as_str().unwrap().to_owned();
    let s = read(addr, "/api/status", &token);
    let open = s["open_roots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == root.as_str())
        .unwrap();
    assert!(
        open["goals"].as_array().unwrap().contains(&json!(filed)),
        "{open}"
    );

    // The filed goal is cancelled from a page.
    let (status, r) = post(
        addr,
        "/api/cancel",
        &token,
        &json!({ "goal": filed, "reason": "not this one" }),
    );
    assert_eq!(status, 200, "{r}");
    assert!(r["cancelled"].as_array().unwrap().contains(&json!(filed)));

    // The owner approves the first goal's action from its card. The server
    // starts `byleave` with the server's own data folder and the choice as
    // arguments; with no device enrolled, `byleave` sends the answer.
    let s = until(&data, "the action's escalation", |s| {
        s["escalations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["goal"] == goal.as_str())
    });
    let escalation = s["escalations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["goal"] == goal.as_str())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, r) = post(
        addr,
        "/api/handover",
        &token,
        &json!({ "escalation": escalation, "answer": "approve" }),
    );
    assert_eq!(status, 202, "{r}");
    until(&data, "the approval", |s| {
        !s["escalations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == escalation.as_str())
    });
    let line = the_window(&data);
    for part in ["answer", "--data", &escalation, "approve", "--window"] {
        assert!(line.contains(part), "{part} not in {line}");
    }
    assert!(line.contains(&*data.to_string_lossy()), "{line}");
    let approved = ask(
        &data,
        HumanRequest::SearchLog {
            event_type: Some("action.approved".into()),
            goal: Some(goal.clone()),
            text: None,
            after_seq: None,
            before_seq: None,
            limit: None,
        },
    );
    // The kernel logs the approval, as the human's (`by`), caused by the
    // answer `byleave` sent.
    let approved = &approved["events"][0];
    assert_eq!(approved["payload"]["by"], "human", "{approved}");
    let trace = ask(
        &data,
        HumanRequest::Trace {
            event: approved["id"].as_str().unwrap().to_owned(),
        },
    );
    assert!(
        trace["causes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["actor"]["kind"] == "human" && c["event_type"] != "goal.submitted"),
        "{trace}"
    );

    // The kill switch is engaged from a page, and its release handed over.
    let (status, r) = post(addr, "/api/kill", &token, &json!({ "reason": "stop all" }));
    assert_eq!(status, 200, "{r}");
    assert_eq!(read(addr, "/api/status", &token)["kill_switch"], "stop all");
    let (status, r) = post(addr, "/api/handover", &token, &json!({ "release": true }));
    assert_eq!(status, 202, "{r}");
    until(&data, "the release", |s| s["kill_switch"].is_null());
    let line = the_window(&data);
    for part in [
        "release",
        "--reason",
        "released from the dashboard",
        "--window",
    ] {
        assert!(line.contains(part), "{part} not in {line}");
    }
}
