//! Stage C part 4, part 2 (#64) against the real kernel: the network
//! dashboard, `byleave-dashboard --listen`, admits a phone the kernel has
//! paired, keeps its session across a restart of the server, and drops it
//! once the kernel logs its removal. `127.0.0.2` stands in for the mesh's
//! address `[default]`. The server's own criteria, its refusals among them,
//! are tested against a stand-in kernel in `by-your-leave-dashboard`'s
//! `part4_exit_criteria.rs`. Windows only until the Linux sandbox exists
//! (D-26).
#![cfg(windows)]

use by_your_leave::human;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const NAME: &str = "desk.mesh";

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

/// One pack, `notes`, on a scripted model; no device enrolled, so a
/// pairing is unsigned (D-65).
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
    let work = json!({ "work": { "summary": "done" } }).to_string();
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [{ "text": work }] },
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

/// The network dashboard on `127.0.0.2:port`, once it listens.
fn start_network(data: &Path, port: u16) -> Killed {
    let mut child = Killed(
        Command::new(bin("byleave-dashboard"))
            .args(["--data"])
            .arg(data)
            .args(["--listen", &format!("{MESH}:{port}"), "--host", NAME])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let addr = SocketAddr::from((MESH, port));
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err() {
        if let Some(status) = child.0.try_wait().unwrap() {
            let mut err = String::new();
            let _ = child.0.stderr.take().unwrap().read_to_string(&mut err);
            panic!("the network dashboard exited ({status}): {err}");
        }
        assert!(
            Instant::now() < deadline,
            "the network dashboard did not listen"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    child
}

fn free_port() -> u16 {
    TcpListener::bind((MESH, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A request as the phone's browser sends it: to the mesh's address, by
/// the dashboard's name.
fn send(port: u16, method: &str, path: &str, token: Option<&str>) -> (u16, String, String) {
    let addr = SocketAddr::from((MESH, port));
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let length = if method == "GET" {
        String::new()
    } else {
        "Content-Length: 2\r\n".to_owned()
    };
    let body = if method == "GET" { "" } else { "{}" };
    write!(
        c,
        "{method} {path} HTTP/1.1\r\nHost: {NAME}:{port}\r\nConnection: close\r\n{auth}{length}\r\n{body}"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_owned(), body.to_owned())
}

fn ok(r: Result<HumanResponse, String>) -> Value {
    match r {
        Ok(HumanResponse::Ok { result }) => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn phone(data: &Path, name: &str) -> Value {
    let all = ok(human::request(data, HumanRequest::Phones));
    all.as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|p| p["name"] == name)
        .cloned()
        .unwrap_or_else(|| panic!("no phone {name}: {all}"))
}

/// Done when, against the real kernel: a phone paired in the kernel claims
/// its code through the network server, is served with its token, is told
/// it does not decide, cannot hand over a decision, is still served after
/// the server restarts, and is refused once the kernel logs its removal.
/// The server's link is in the data folder.
#[test]
fn a_phone_pairs_claims_and_is_removed_through_the_network_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let _kernel = start_kernel(&data, &cfg);

    // The desktop pairs a phone (part 1); no device is enrolled, so it is
    // unsigned.
    let code = "the-phone-s-one-time-code";
    ok(human::request(
        &data,
        HumanRequest::PairPhone {
            name: "pixel".into(),
            code_hash: sha256_hex(code),
        },
    ));

    let port = free_port();
    let server = start_network(&data, port);

    // Done when: "the server writes `dashboard-network.json`".
    let file = data.join("dashboard-network.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !file.exists() {
        assert!(Instant::now() < deadline, "no {}", file.display());
        std::thread::sleep(Duration::from_millis(50));
    }
    let link: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(link, json!({ "link": format!("http://{NAME}:{port}") }));

    // A code the kernel refuses gives no session.
    let (status, head, _) = send(port, "GET", "/?pair=a-wrong-code", None);
    assert_eq!(status, 403, "{head}");
    assert!(!phone(&data, "pixel")["claimed"].as_bool().unwrap());

    // The phone opens its link.
    let (status, head, body) = send(port, "GET", &format!("/?pair={code}"), None);
    assert_eq!(status, 303, "{head}\n{body}");
    let token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap_or_else(|| panic!("{head}"))
        .trim()
        .to_owned();
    let p = phone(&data, "pixel");
    assert_eq!(p["claimed"], true, "{p}");
    assert_eq!(p["session_hash"], sha256_hex(&token), "{p}");

    let (status, _, body) = send(port, "GET", "/api/status", Some(&token));
    assert_eq!(status, 200, "{body}");
    let (status, _, body) = send(port, "GET", "/api/me", Some(&token));
    assert_eq!(status, 200, "{body}");
    // #142 adds `enrolled` to a phone's `me`: what this line pins is that
    // the phone does not decide, and its name.
    let me: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(me["decisions"], json!(false), "{me}");
    assert_eq!(me["phone"], json!("pixel"), "{me}");
    let (status, _, body) = send(port, "POST", "/api/handover", Some(&token));
    assert_eq!(status, 403, "{body}");
    let (status, _, _) = send(port, "GET", "/api/status", Some("not-a-session"));
    assert_eq!(status, 401);

    // The server restarts: the phone is still served, from the log. A port
    // of its own, so the test does not wait on the last one's release.
    drop(server);
    let port = free_port();
    let _server = start_network(&data, port);
    let (status, _, body) = send(port, "GET", "/api/status", Some(&token));
    assert_eq!(status, 200, "after a restart: {body}");

    // The phone is removed by hand: its next request is refused.
    ok(human::request(
        &data,
        HumanRequest::UnpairPhone {
            name: "pixel".into(),
            reason: "lost".into(),
        },
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, _, _) = send(port, "GET", "/api/status", Some(&token));
        if status == 401 {
            break;
        }
        assert_eq!(status, 200);
        assert!(
            Instant::now() < deadline,
            "the removed phone is still served"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
