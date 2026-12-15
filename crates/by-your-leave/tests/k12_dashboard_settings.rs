//! Functional tests for issue #92 (K-12, D-111): `byleave dashboard
//! --settings F` passes the settings file on to the dashboard's server, and
//! a distribution's home page keeps its layout across restarts. Written from
//! the brief alone, before the build.
//!
//! They run the real `byleave dashboard --no-browser`. Most run with no
//! kernel serving the data folder: the settings need none. The one that
//! checks the settings never reach the kernel runs the real kernel, on
//! Windows only until the Linux sandbox exists (D-26). The server's own
//! handling of the file is tested in `by-your-leave-dashboard`'s
//! `k12_settings.rs`.
//!
//! Run alone: `cargo test -p by-your-leave --test k12_dashboard_settings`

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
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
            "by-your-leave-dashboard",
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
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

/// `byleave dashboard`, running, signed in through its link. Stopped when
/// dropped: its server stops with it.
struct Dashboard {
    child: Child,
    addr: SocketAddr,
    token: String,
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `byleave dashboard --no-browser` with `args`, run in `cwd`.
fn dashboard(cwd: &Path, args: &[&str]) -> Dashboard {
    let mut child = Command::new(bin("byleave"))
        .current_dir(cwd)
        .args(["dashboard", "--no-browser"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = BufReader::new(stdout);
        let mut line = String::new();
        let _ = out.read_line(&mut line);
        let _ = tx.send(line);
        let _ = std::io::copy(&mut out, &mut std::io::sink());
    });
    let mut d = Dashboard {
        child,
        addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        token: String::new(),
    };
    let link = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("byleave dashboard printed no link");
    let link = link.trim();
    let rest = link
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("byleave dashboard did not start: {link:?}"));
    let (host, path) = rest.split_once('/').unwrap();
    d.addr = host.parse().unwrap();
    let (status, head, body) = request(d.addr, "GET", &format!("/{path}"), None, "");
    assert_eq!(status, 303, "the link did not open: {body}");
    d.token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .expect("the link gave no session")
        .trim()
        .to_owned();
    d
}

fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> (u16, String, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(t) = token {
        text.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    if method != "GET" {
        text.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    text.push_str("\r\n");
    text.push_str(body);
    c.write_all(text.as_bytes()).unwrap();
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

impl Dashboard {
    fn get_settings(&self) -> (u16, Value) {
        let (status, _, body) = request(self.addr, "GET", "/api/settings", Some(&self.token), "");
        let v = serde_json::from_str(&body).unwrap_or(Value::String(body));
        (status, v)
    }

    fn put_settings(&self, value: &Value) -> u16 {
        request(
            self.addr,
            "PUT",
            "/api/settings",
            Some(&self.token),
            &value.to_string(),
        )
        .0
    }
}

/// Done when: "`byleave dashboard --data D --settings F` start[s] the
/// dashboard with that settings file. `byleave dashboard` passes
/// `--settings` on to the server."
#[test]
fn byleave_dashboard_passes_settings_on_to_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let file = dir.path().join("dashboard.json");
    std::fs::write(&file, r#"{"cards":["inbox","goals"]}"#).unwrap();
    let d = dashboard(
        dir.path(),
        &[
            "--data",
            data.to_str().unwrap(),
            "--settings",
            file.to_str().unwrap(),
        ],
    );
    assert_eq!(
        d.get_settings(),
        (200, json!({ "cards": ["inbox", "goals"] }))
    );
    let new = json!({ "cards": ["goals"] });
    assert_eq!(d.put_settings(&new), 204);
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(on_disk, new, "the PUT did not reach the file named");
}

/// What the user sees and does: "A distribution starts `byleave dashboard
/// --data D --settings config/dashboard.json`. Its home page `GET`s the
/// settings at load ... When the owner drags or hides a card, it `PUT`s the
/// whole new object. After a restart, at a new address with a new link, the
/// layout is the same."
#[test]
fn the_layout_survives_a_restart_at_a_new_link() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    let args = ["--data", "data", "--settings", "config/dashboard.json"];

    let first = dashboard(dir.path(), &args);
    // The first load: no layout kept yet.
    assert_eq!(first.get_settings(), (200, Value::Null));
    let layout = json!({ "cards": [{ "id": "goals", "x": 0 }, { "id": "inbox", "x": 1 }],
                         "hidden": ["log"] });
    assert_eq!(first.put_settings(&layout), 204);
    // The owner drags a card: the whole new object.
    let dragged = json!({ "cards": [{ "id": "inbox", "x": 0 }, { "id": "goals", "x": 1 }],
                          "hidden": ["log"] });
    assert_eq!(first.put_settings(&dragged), 204);
    let (old_addr, old_token) = (first.addr, first.token.clone());
    drop(first);
    // The old server is gone: this is a restart.
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect_timeout(&old_addr, Duration::from_millis(500)).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the first server did not stop with byleave dashboard"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    let second = dashboard(dir.path(), &args);
    assert_ne!(second.token, old_token, "the same session twice");
    assert_eq!(second.get_settings(), (200, dragged));
    assert!(
        dir.path().join("config").join("dashboard.json").is_file(),
        "the settings are not in the file named"
    );
}

/// Behavior: "The file's content never reaches the kernel, the log, or any
/// agent." And: "It changes no kernel state and logs nothing." Run against
/// the real kernel: the log is read before and after.
#[cfg(windows)]
mod with_the_kernel {
    use super::*;
    use by_your_leave::human;
    use by_your_leave::protocol::human::{HumanRequest, HumanResponse};

    /// A word that appears only in the settings.
    const MARK: &str = "K12SETTINGSMARKQZV";

    struct Killed(Child);

    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn write_file(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// One pack, `notes`, with one role woken by its goals.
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
        let cfg = json!({
            "packs": ["notes"],
            "pack_dirs": ["packs"],
            "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
            "models": { "m": {
                "adapter": "scripted",
                "settings": { "model": "scripted-m",
                              "rules": [{ "when_contains": "NOTES-WRITER",
                                          "text": json!({ "work": { "summary": "a note" } }).to_string() }] },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
            } }
        });
        let path = root.join("byleave.json");
        write_file(&path, &cfg.to_string());
        path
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

    /// Every event in the log, as the kernel gives them.
    fn log(data: &Path) -> Vec<Value> {
        let request: HumanRequest =
            serde_json::from_value(json!({ "op": "search_log", "limit": 1000 })).unwrap();
        match human::request(data, request).unwrap() {
            HumanResponse::Ok { result } => result["events"].as_array().unwrap().clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_settings_never_reach_the_kernel_or_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = setup(dir.path());
        let data = dir.path().join("data");
        bin("byleave-agent");
        let _kernel = start_kernel(&data, &cfg);
        let file = dir.path().join("dashboard.json");
        std::fs::write(&file, json!({ "cards": [MARK] }).to_string()).unwrap();
        let d = dashboard(
            dir.path(),
            &[
                "--data",
                data.to_str().unwrap(),
                "--settings",
                file.to_str().unwrap(),
            ],
        );
        // The server has the kernel: its reads go through.
        let (status, _, body) = request(d.addr, "GET", "/api/status", Some(&d.token), "");
        assert_eq!(status, 200, "{body}");
        let before = log(&data);

        assert_eq!(d.get_settings(), (200, json!({ "cards": [MARK] })));
        let new = json!({ "cards": [MARK, "goals"], "hidden": [MARK] });
        assert_eq!(d.put_settings(&new), 204);
        assert_eq!(d.get_settings(), (200, new));

        let after = log(&data);
        let text = Value::Array(after.clone()).to_string();
        assert!(!text.contains(MARK), "the settings reached the log: {text}");
        assert_eq!(after, before, "reading and writing the settings logged");
    }
}
