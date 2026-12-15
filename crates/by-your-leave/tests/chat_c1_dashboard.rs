//! Stage C part 1 exit criteria (`docs/ROADMAP.md`) against the real kernel:
//! `byleave dashboard` starts the dashboard's server, which reads the kernel
//! over the human channel and passes its changes to an open page (D-95). The
//! server's own criteria, its refusals among them, are tested against a
//! stand-in kernel in `by-your-leave-dashboard`'s tests. Windows only until
//! the Linux sandbox exists (D-26).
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

struct Stream {
    c: TcpStream,
    seen: String,
}

impl Stream {
    fn open(addr: SocketAddr, token: &str) -> Self {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        write!(
            c,
            "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
        )
        .unwrap();
        Self {
            c,
            seen: String::new(),
        }
    }

    fn until(&mut self, want: &str) -> String {
        let start = self.seen.len();
        let mut buf = [0u8; 4096];
        while !self.seen[start..].contains(want) {
            let n = self
                .c
                .read(&mut buf)
                .unwrap_or_else(|e| panic!("waiting for {want:?}: {e}; seen {:?}", self.seen));
            assert!(n > 0, "the stream ended waiting for {want:?}");
            self.seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        self.seen[start..].to_owned()
    }
}

#[test]
fn the_dashboard_shows_the_kernel_and_its_changes_without_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let mut kernel = Some(start_kernel(&data, &cfg));

    // `byleave dashboard` starts the server, a process of its own, and gives
    // the link that works once.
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
    let dashboard = Killed(dashboard);
    let link = link.trim();
    let rest = link.strip_prefix("http://").expect(link);
    let (host, path) = rest.split_once('/').unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    assert!(addr.ip().is_loopback());
    let (status, head, _) = get(addr, &format!("/{path}"), None);
    assert_eq!(status, 303);
    let token = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap()
        .to_owned();
    assert_eq!(
        get(addr, &format!("/{path}"), None).0,
        403,
        "the link worked twice"
    );

    let mut page = Stream::open(addr, &token);
    page.until("event: connected");
    let before = read(addr, "/api/status", &token);
    assert!(before["goals"].as_array().unwrap().is_empty());

    // A goal is submitted, and its action escalated: the open page hears of
    // both with no reload.
    let goal = match human::request(
        &data,
        HumanRequest::SubmitGoal {
            description: "Publish a note".into(),
            project: None,
            simulate: false,
            pack: Some("notes".into()),
        },
    )
    .unwrap()
    {
        HumanResponse::Ok { result } => result["goal"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    let got = page.until("\"type\":\"action.escalated\"");
    assert!(got.contains("\"type\":\"goal.submitted\""), "{got}");
    assert!(got.contains(&goal), "{got}");

    // The status, as the page reads it: the goal, and the escalation's
    // fields a card is drawn from.
    let status = read(addr, "/api/status", &token);
    let g = &status["goals"][0];
    assert_eq!(g["id"], goal.as_str());
    // A root goal has no parent, and is its own root: the view leaves both out.
    assert!(g["parent"].is_null() && g["root"].is_null(), "{g}");
    let e = &status["escalations"][0];
    assert_eq!(e["kind"], "action");
    assert_eq!(e["tool"], "t.publish");
    assert_eq!(e["class"], 2);
    assert_eq!(e["pack"], "notes");
    assert_eq!(e["options"], json!(["approve", "reject", "stop"]));
    assert_eq!(e["arguments"]["text"], "<img src=x onerror=alert(1)>");
    assert!(
        status["days"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["scope"] == "kernel")
    );
    assert!(status["kill_switch"].is_null());
    // The status names the last event, so the server subscribes after it.
    let last = match human::request(
        &data,
        HumanRequest::SearchLog {
            event_type: None,
            goal: None,
            text: None,
            after_seq: None,
            before_seq: None,
            limit: Some(1000),
        },
    )
    .unwrap()
    {
        HumanResponse::Ok { result } => {
            result["events"].as_array().unwrap().last().unwrap()["seq"].clone()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(status["last_seq"], last);

    // A goal's tree is walked, and an event reaches its causes and effects.
    let tree = read(addr, &format!("/api/tree?goal={goal}"), &token);
    assert_eq!(tree["goal"]["id"], goal.as_str());
    let escalation = e["id"].as_str().unwrap();
    let trace = read(addr, &format!("/api/trace?event={escalation}"), &token);
    let causes: Vec<&str> = trace["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(causes.first(), Some(&"goal.submitted"), "{causes:?}");
    let found = read(addr, "/api/search?type=action.*", &token);
    assert!(
        found["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|ev| ev["id"] == escalation)
    );
    // Nothing the dashboard did decided anything: the action still waits.
    assert_eq!(
        read(addr, "/api/status", &token)["escalations"][0]["id"],
        escalation
    );

    // The kernel stops: the open page is told.
    drop(kernel.take());
    page.until("event: disconnected");
    let (status, _, body) = get(addr, "/api/status", Some(&token));
    assert_eq!(status, 503, "{body}");

    // `byleave dashboard` stops, and its server with it.
    drop(dashboard);
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(addr).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the server outlived `byleave dashboard`"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A browser for the pages' own check: Edge, or the one `BYLEAVE_BROWSER`
/// names.
fn browser() -> Option<PathBuf> {
    std::env::var_os("BYLEAVE_BROWSER")
        .map(PathBuf::from)
        .or_else(|| {
            Some(PathBuf::from(
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            ))
        })
        .filter(|p| p.exists())
}

/// The page as a headless browser draws it, after its scripts have run.
fn drawn(browser: &Path, url: &str) -> String {
    let profile = tempfile::tempdir().unwrap();
    let out = Command::new(browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--virtual-time-budget=8000",
            "--dump-dom",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg(url)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The built-in pages draw what the kernel says, in a real browser: each
/// goal, the escalation as a card from its fields, and the kernel's text as
/// text, markup and all. When the kernel stops, the page shows nothing as
/// current. Ignored: it needs a browser, which CI does not install.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_pages_draw_the_kernel_s_data_in_a_real_browser() {
    let Some(browser) = browser() else {
        panic!("no browser: set BYLEAVE_BROWSER");
    };
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let mut kernel = Some(start_kernel(&data, &cfg));
    let goal = match human::request(
        &data,
        HumanRequest::SubmitGoal {
            description: "Publish a <b>note</b>".into(),
            project: None,
            simulate: false,
            pack: Some("notes".into()),
        },
    )
    .unwrap()
    {
        HumanResponse::Ok { result } => result["goal"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    let started = Instant::now();
    while !matches!(
        human::request(&data, HumanRequest::Escalations),
        Ok(HumanResponse::Ok { result }) if result.as_array().is_some_and(|a| !a.is_empty())
    ) {
        assert!(started.elapsed() < Duration::from_secs(60), "no escalation");
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut server = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(&data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut link = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut link)
        .unwrap();
    let _server = Killed(server);

    // The browser opens the link itself: the secret, then the session.
    let page = drawn(&browser, link.trim());
    assert!(page.contains("Connected to the kernel"), "{page}");
    assert!(page.contains(&goal[..8]), "{page}");
    // The kernel's text is text: escaped in the page, never an element.
    assert!(page.contains("Publish a &lt;b&gt;note&lt;/b&gt;"), "{page}");
    assert!(!page.contains("<b>note"), "{page}");
    assert!(page.contains("An action waits for your approval"), "{page}");
    assert!(page.contains("t.publish"), "{page}");
    assert!(
        page.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "{page}"
    );
    assert!(!page.contains("<img"), "{page}");
    // The card offers its options (part 2): choosing one opens `byleave`.
    assert!(
        page.contains(">approve</button>") && page.contains(">reject</button>"),
        "{page}"
    );
    assert!(
        page.contains("A choice opens byleave in a window of its own"),
        "{page}"
    );
    assert!(page.contains(">Engage…</button>"), "{page}");

    // A second browser session has no session: the link has been used.
    let again = drawn(&browser, link.trim());
    assert!(again.contains("this link has been used"), "{again}");

    // The kernel stops. A page opened now, with a session, shows nothing
    // as current: a second server's link is used here, and its session
    // given to the browser as the link's redirect gives it.
    let mut second = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(&data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut link = String::new();
    BufReader::new(second.stdout.take().unwrap())
        .read_line(&mut link)
        .unwrap();
    let _second = Killed(second);
    let (host, path) = link
        .trim()
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let (_, head, _) = get(addr, &format!("/{path}"), None);
    let session = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: "))
        .unwrap()
        .to_owned();
    drop(kernel.take());
    let stale = drawn(&browser, &format!("http://{addr}{session}"));
    assert!(stale.contains("Not connected"), "{stale}");
    assert!(stale.contains("Nothing on this page is current"), "{stale}");
    assert!(stale.contains("Reconnect"), "{stale}");
    assert!(!stale.contains(&goal[..8]), "{stale}");
}
