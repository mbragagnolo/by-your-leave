//! Stage C part 3 exit criteria (`docs/ROADMAP.md`) against the real kernel
//! and two dashboard servers: what the owner says on one page reaches the
//! chatbot as the human's, and a second browser session shows the same
//! conversation, read from the log (FR-OWN-1, D-90). The chatbot's side is
//! in `chat_c3_chatbot.rs`; the pages' rules are checked in
//! `by-your-leave-dashboard`'s tests. Windows only (D-26).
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

/// One pack, which does nothing here, and the chatbot on a scripted model
/// that answers every turn, behind an adapter that declares only this
/// machine's address.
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
    let reply = json!({ "work": { "reply": "Hello from the chatbot." } });
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": {
            "command": bin("byleave-model-scripted"), "network": ["localhost:11434"] } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [{ "text": reply.to_string() }] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
            "context_tokens": 32000
        } },
        "chatbot": { "model": "m", "instructions": "CHATBOT" }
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

/// A dashboard server for `data`, and a session on it: one browser's.
fn session(data: &Path) -> (Killed, SocketAddr, String) {
    let mut dashboard = Command::new(bin("byleave"))
        .args(["dashboard", "--no-browser", "--data"])
        .arg(data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut link = String::new();
    BufReader::new(dashboard.stdout.take().unwrap())
        .read_line(&mut link)
        .unwrap();
    let server = Killed(dashboard);
    let rest = link.trim().strip_prefix("http://").unwrap().to_owned();
    let (host, path) = rest.split_once('/').unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let (_, head, _) = get(addr, &format!("/{path}"), None);
    let token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap()
        .to_owned();
    (server, addr, token)
}

/// The conversation as a page reads it: every `chat.*` event of the log.
fn conversation(addr: SocketAddr, token: &str) -> Vec<Value> {
    read(addr, "/api/search?type=chat.*&limit=1000", token)["events"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn a_second_session_shows_the_same_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let _kernel = start_kernel(&data, &cfg);
    let (_desk_server, desk, desk_token) = session(&data);
    let (_other_server, other, other_token) = session(&data);

    // Said on one page: the human's.
    let (status, r) = post(
        desk,
        "/api/say",
        &desk_token,
        &json!({ "text": "Hello, chatbot" }),
    );
    assert_eq!(status, 200, "{r}");
    let deadline = Instant::now() + Duration::from_secs(60);
    let seen = loop {
        let c = conversation(other, &other_token);
        if c.iter().any(|e| e["event_type"] == "chat.replied") {
            break c;
        }
        assert!(Instant::now() < deadline, "no reply: {c:?}");
        std::thread::sleep(Duration::from_millis(250));
    };
    // The other session shows the same turns, in the same order.
    assert_eq!(seen, conversation(desk, &desk_token));
    let types: Vec<&str> = seen
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(types, ["chat.said", "chat.replied"]);
    assert_eq!(seen[0]["actor"]["kind"], "human", "{}", seen[0]);
    assert_eq!(seen[0]["payload"]["text"], "Hello, chatbot");
    assert_eq!(seen[1]["actor"]["kind"], "role", "{}", seen[1]);
    assert_eq!(seen[1]["payload"]["text"], "Hello from the chatbot.");

    // Both are told which model the chatbot uses, and that no provider can
    // read the conversation (FR-ENC-5).
    for (addr, token) in [(desk, &desk_token), (other, &other_token)] {
        let c = &read(addr, "/api/status", token)["chatbot"];
        assert_eq!(c["model"], "scripted-m");
        assert_eq!(c["leaves_machine"], false);
    }
    // The kernel's own log says the same.
    let log = match human::request(
        &data,
        HumanRequest::SearchLog {
            event_type: Some("chat.*".into()),
            goal: None,
            text: None,
            after_seq: None,
            before_seq: None,
            limit: None,
        },
    )
    .unwrap()
    {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    };
    assert_eq!(log["events"].as_array().unwrap().len(), 2);
}
