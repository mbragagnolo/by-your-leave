//! Functional tests for issue #92 (K-12, D-111): one settings file for a
//! distribution's pages. `byleave-dashboard --settings F` names the file;
//! `GET /api/settings` reads it and `PUT /api/settings` replaces it. Written
//! from the brief alone, before the build.
//!
//! They run the real server, `byleave-dashboard`, as a distribution starts
//! it. No kernel serves the data folder: the settings routes need none, and
//! nothing here reads the kernel. That the settings never reach the kernel
//! is tested against a stand-in kernel in `k12_settings_kernel.rs`, and
//! `byleave dashboard --settings` in the kernel crate's
//! `k12_dashboard_settings.rs`.
//!
//! Run alone: `cargo test -p by-your-leave-dashboard --test k12_settings`

mod common;

use common::{Reply, bearer, get, send, send_body};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_byleave-dashboard");

/// 64 KiB: the most a settings `PUT` may send.
const SETTINGS_LIMIT: usize = 65_536;

// -- helpers -----------------------------------------------------------------

/// A folder of the test's own, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "k12-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// An empty data folder: no kernel serves it.
    fn data(&self) -> PathBuf {
        let d = self.0.join("data");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A running `byleave-dashboard`, signed in through its link. Stopped when
/// dropped.
struct Server {
    child: Child,
    addr: SocketAddr,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn auth(&self) -> Vec<(&'static str, String)> {
        vec![bearer(&self.token)]
    }

    fn get_settings(&self) -> Reply {
        get(self.addr, "/api/settings", &self.auth())
    }

    fn put_settings(&self, body: &str) -> Reply {
        put(self.addr, &self.token, body)
    }

    /// Stop the server at once, as a crash would.
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn put(addr: SocketAddr, token: &str, body: &str) -> Reply {
    send_body(
        addr,
        "PUT",
        "/api/settings",
        &[
            bearer(token),
            ("Content-Type", "application/json".to_owned()),
        ],
        body,
    )
}

/// What the command did when it did not start: its exit code and what it
/// wrote.
#[derive(Debug)]
struct Refused {
    code: Option<i32>,
    #[allow(dead_code)] // shown when a test fails
    stdout: String,
    stderr: String,
}

/// Run `byleave-dashboard` with `args`. `Ok` when it prints its link: the
/// link is then opened, as a browser does, for the session.
fn launch(args: &[OsString]) -> Result<Server, Refused> {
    let mut child = Command::new(EXE)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start byleave-dashboard");
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = BufReader::new(stdout);
        let mut line = String::new();
        let _ = out.read_line(&mut line);
        let _ = tx.send(line.clone());
        let mut rest = String::new();
        let _ = out.read_to_string(&mut rest);
    });
    let line = match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(line) => line,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("byleave-dashboard printed nothing in 30 s and did not exit");
        }
    };
    let link = line.trim().to_owned();
    if !link.starts_with("http://127.0.0.1:") {
        let status = child.wait().unwrap();
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        return Err(Refused {
            code: status.code(),
            stdout: line,
            stderr: err,
        });
    }
    // It runs: keep its error output from filling the pipe.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
    });
    let rest = link.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let r = get(addr, &format!("/{path}"), &[]);
    let token = r
        .header("Location")
        .and_then(|l| l.strip_prefix("/#session=").map(str::to_owned));
    let mut server = Server {
        child,
        addr,
        token: String::new(),
    };
    assert_eq!(r.status, 303, "the link did not open: {}", r.body);
    server.token = token.expect("the link gave no session");
    Ok(server)
}

fn args(list: &[&dyn AsRef<std::ffi::OsStr>]) -> Vec<OsString> {
    list.iter().map(|a| a.as_ref().to_owned()).collect()
}

/// `byleave-dashboard --data <data> --settings <file>`, started.
fn start(data: &Path, settings: &Path) -> Server {
    launch(&args(&[&"--data", &data, &"--settings", &settings]))
        .unwrap_or_else(|r| panic!("the server did not start with --settings: {r:?}"))
}

fn json_of(r: &Reply) -> Value {
    serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {} {:?}", r.status, r.body))
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("the file is not JSON ({e}): {text:?}"))
}

/// A JSON object of exactly `len` bytes: `{"pad":"xxx…"}`.
fn object_of_len(len: usize) -> String {
    let empty = r#"{"pad":""}"#;
    let s = format!(r#"{{"pad":"{}"}}"#, "x".repeat(len - empty.len()));
    assert_eq!(s.len(), len);
    s
}

/// A layout a home page might keep: big enough that a write takes a while.
fn layout(tag: &str, round: usize) -> Value {
    json!({
        "tag": tag,
        "round": round,
        "cards": (0..400).map(|i| json!({ "id": format!("{tag}-{i}"), "x": i, "hidden": i % 3 == 0 }))
            .collect::<Vec<_>>(),
    })
}

// -- Done when ---------------------------------------------------------------

/// Done when: "`byleave-dashboard --data D --settings F` ... start the
/// dashboard with that settings file."
#[test]
fn the_server_starts_with_a_settings_file_and_serves_it() {
    let s = Scratch::new("starts");
    let file = s.path().join("dashboard.json");
    std::fs::write(&file, r#"{"cards":["inbox","goals"]}"#).unwrap();
    let server = start(&s.data(), &file);
    let r = server.get_settings();
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r), json!({ "cards": ["inbox", "goals"] }));
}

/// Done when: "`GET /api/settings`, signed in, answers 200 with the file's
/// JSON when the file exists".
#[test]
fn get_answers_200_with_the_file_s_json_when_it_exists() {
    let s = Scratch::new("get-exists");
    let file = s.path().join("dashboard.json");
    let value = json!({ "cards": [{ "id": "a", "x": 1 }, { "id": "b", "hidden": true }],
                        "theme": "dark", "n": 3.5, "none": null });
    std::fs::write(&file, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let server = start(&s.data(), &file);
    let r = server.get_settings();
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r), value);
}

/// Done when: "... and 200 with `null` when it does not."
#[test]
fn get_answers_200_with_null_when_the_file_does_not_exist() {
    let s = Scratch::new("get-absent");
    let file = s.path().join("dashboard.json");
    let server = start(&s.data(), &file);
    let r = server.get_settings();
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r), Value::Null);
    assert!(!file.exists(), "a GET created the file");
}

/// Done when: "`PUT /api/settings`, signed in, with a JSON object body,
/// replaces the file's content: a following `GET` returns that object."
#[test]
fn put_replaces_the_content_and_a_following_get_returns_it() {
    let s = Scratch::new("put-replaces");
    let file = s.path().join("dashboard.json");
    std::fs::write(&file, r#"{"old":true,"cards":["x"]}"#).unwrap();
    let server = start(&s.data(), &file);
    let new = json!({ "cards": ["goals", "inbox"], "hidden": ["log"] });
    let r = server.put_settings(&new.to_string());
    assert!(
        r.status == 200 || r.status == 204,
        "{} {}",
        r.status,
        r.body
    );
    // Replaced, not merged: the old keys are gone.
    let r = server.get_settings();
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r), new);
}

/// Done when: "It answers 200 or 204 [default: 204]."
#[test]
fn put_answers_204() {
    let s = Scratch::new("put-204");
    let server = start(&s.data(), &s.path().join("dashboard.json"));
    let r = server.put_settings(r#"{"cards":[]}"#);
    assert_eq!(r.status, 204, "{}", r.body);
}

/// Done when: "A `PUT` body that is not a JSON object answers 400, and the
/// file is unchanged." JSON that is not an object.
#[test]
fn a_put_of_json_that_is_not_an_object_answers_400_and_leaves_the_file() {
    let s = Scratch::new("put-not-object");
    let file = s.path().join("dashboard.json");
    let original = "{\"cards\": [\"inbox\"]}\n";
    std::fs::write(&file, original).unwrap();
    let server = start(&s.data(), &file);
    for body in ["[]", r#"["inbox"]"#, r#""cards""#, "42", "true", "null"] {
        let r = server.put_settings(body);
        assert_eq!(r.status, 400, "PUT {body}: {}", r.body);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            original,
            "PUT {body} changed the file"
        );
    }
    assert_eq!(
        json_of(&server.get_settings()),
        json!({ "cards": ["inbox"] })
    );
}

/// Done when: "A `PUT` body that is not a JSON object answers 400, and the
/// file is unchanged." A body that is not JSON at all.
#[test]
fn a_put_that_is_not_json_answers_400_and_leaves_the_file() {
    let s = Scratch::new("put-not-json");
    let file = s.path().join("dashboard.json");
    let original = "{\"cards\": [\"inbox\"]}\n";
    std::fs::write(&file, original).unwrap();
    let server = start(&s.data(), &file);
    for body in [
        "",
        "not json",
        r#"{"cards":"#,
        r#"{"cards":[]}}"#,
        "{'cards':[]}",
    ] {
        let r = server.put_settings(body);
        assert_eq!(r.status, 400, "PUT {body:?}: {}", r.body);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            original,
            "PUT {body:?} changed the file"
        );
    }
}

/// Done when: "A `PUT` body that is not a JSON object answers 400, and the
/// file is unchanged." With no file yet, there is still none.
#[test]
fn a_refused_put_creates_no_file() {
    let s = Scratch::new("put-refused-absent");
    let file = s.path().join("dashboard.json");
    let server = start(&s.data(), &file);
    for body in ["[]", "not json"] {
        assert_eq!(server.put_settings(body).status, 400, "PUT {body}");
    }
    assert!(!file.exists(), "a refused PUT created the file");
    assert_eq!(json_of(&server.get_settings()), Value::Null);
}

/// Done when: "A `PUT` body over 64 KiB (65,536 bytes) answers 413, and the
/// file is unchanged."
#[test]
fn a_put_over_64_kib_answers_413_and_leaves_the_file() {
    let s = Scratch::new("put-413");
    let file = s.path().join("dashboard.json");
    let original = "{\"cards\": [\"inbox\"]}\n";
    std::fs::write(&file, original).unwrap();
    let server = start(&s.data(), &file);
    let r = server.put_settings(&object_of_len(SETTINGS_LIMIT + 1));
    assert_eq!(r.status, 413, "{}", r.body);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

/// Done when: "A `PUT` body over 64 KiB (65,536 bytes) answers 413" — and
/// one of 65,536 bytes is not over: it is stored.
#[test]
fn a_put_of_exactly_64_kib_is_stored() {
    let s = Scratch::new("put-64k");
    let file = s.path().join("dashboard.json");
    let server = start(&s.data(), &file);
    let body = object_of_len(SETTINGS_LIMIT);
    let r = server.put_settings(&body);
    assert_eq!(r.status, 204, "{}", r.body);
    let expected: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json_of(&server.get_settings()), expected);
}

/// Done when: "Without `--settings`, `GET` and `PUT /api/settings` answer
/// 404." Met today (no such route); kept so the build keeps it.
#[test]
fn without_settings_get_and_put_answer_404() {
    let s = Scratch::new("no-settings");
    let server = launch(&args(&[&"--data", &s.data()]))
        .unwrap_or_else(|r| panic!("the server did not start: {r:?}"));
    assert_eq!(server.get_settings().status, 404);
    assert_eq!(server.put_settings(r#"{"cards":[]}"#).status, 404);
}

/// Done when: "Without a session, `/api/settings` answers 401, as every API
/// route does." Nothing is written.
#[test]
fn without_a_session_settings_answers_401_and_writes_nothing() {
    let s = Scratch::new("401");
    let file = s.path().join("dashboard.json");
    let original = "{\"cards\": [\"inbox\"]}\n";
    std::fs::write(&file, original).unwrap();
    let server = start(&s.data(), &file);
    let wrong = server.token[..server.token.len() - 1].to_owned();
    for auth in [vec![], vec![bearer("wrong")], vec![bearer(&wrong)]] {
        for method in ["GET", "PUT", "POST", "DELETE"] {
            let r = send_body(
                server.addr,
                method,
                "/api/settings",
                &auth,
                if method == "GET" {
                    ""
                } else {
                    r#"{"cards":[]}"#
                },
            );
            assert_eq!(r.status, 401, "{method} {auth:?}: {}", r.body);
        }
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

/// Done when: "Other methods on `/api/settings` answer 405."
#[test]
fn other_methods_on_settings_answer_405() {
    let s = Scratch::new("405");
    let file = s.path().join("dashboard.json");
    let original = "{\"cards\": [\"inbox\"]}\n";
    std::fs::write(&file, original).unwrap();
    let server = start(&s.data(), &file);
    for method in ["POST", "DELETE", "PATCH"] {
        let r = send_body(
            server.addr,
            method,
            "/api/settings",
            &server.auth(),
            r#"{"cards":[]}"#,
        );
        assert_eq!(r.status, 405, "{method}: {}", r.body);
    }
    let r = send(server.addr, "OPTIONS", "/api/settings", &server.auth());
    assert_eq!(r.status, 405, "OPTIONS: {}", r.body);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

/// Done when: "The settings file is never served as a page: the server
/// refuses to start when it lies inside the `--pages` folder [default]."
/// The same file outside the folder starts it.
#[test]
fn the_server_refuses_to_start_when_the_settings_file_lies_inside_the_pages_folder() {
    let s = Scratch::new("inside-pages");
    let data = s.data();
    let pages = s.path().join("pages");
    std::fs::create_dir_all(pages.join("sub")).unwrap();
    std::fs::write(pages.join("index.html"), "<p>home</p>").unwrap();
    for inside in [
        pages.join("settings.json"),
        pages.join("sub").join("settings.json"),
        pages.join("sub").join("..").join("settings.json"),
    ] {
        std::fs::write(&inside, r#"{"cards":[]}"#).unwrap();
        let r = launch(&args(&[
            &"--data",
            &data,
            &"--pages",
            &pages,
            &"--settings",
            &inside,
        ]));
        match r {
            Ok(server) => {
                let page = get(server.addr, "/settings.json", &[]);
                panic!(
                    "the server started with its settings at {} inside the pages; \
                     /settings.json answered {}",
                    inside.display(),
                    page.status
                );
            }
            Err(refused) => assert_ne!(refused.code, Some(0), "{refused:?}"),
        }
    }
    let outside = s.path().join("settings.json");
    std::fs::write(&outside, r#"{"cards":[]}"#).unwrap();
    let server = launch(&args(&[
        &"--data",
        &data,
        &"--pages",
        &pages,
        &"--settings",
        &outside,
    ]))
    .unwrap_or_else(|r| panic!("with the settings outside the pages it did not start: {r:?}"));
    assert_eq!(json_of(&server.get_settings()), json!({ "cards": [] }));
}

// -- Behavior ------------------------------------------------------------------

/// Behavior: "The file holds what was `PUT`, as JSON. The bytes may be
/// reformatted; the value is the same."
#[test]
fn the_file_on_disk_holds_the_put_value_as_json() {
    let s = Scratch::new("on-disk");
    let file = s.path().join("dashboard.json");
    let server = start(&s.data(), &file);
    let value = json!({ "cards": [{ "id": "inbox", "x": 0, "y": 2 }], "hidden": ["log"],
                        "zoom": 1.25, "note": "é \"quoted\" <b>" });
    assert_eq!(server.put_settings(&value.to_string()).status, 204);
    assert_eq!(read_json(&file), value);
}

/// Behavior: "The write is atomic ... A reader never sees half a file."
/// Pages reading while another writes see one whole value each time.
#[test]
fn a_reader_never_sees_half_a_file_while_puts_run() {
    let s = Scratch::new("readers");
    let file = s.path().join("dashboard.json");
    let first = layout("first", 0);
    std::fs::write(&file, first.to_string()).unwrap();
    let server = start(&s.data(), &file);
    let (addr, token) = (server.addr, server.token.clone());
    let writer = std::thread::spawn(move || {
        for round in 0..150 {
            let tag = if round % 2 == 0 { "a" } else { "b" };
            let r = put(addr, &token, &layout(tag, round).to_string());
            assert_eq!(r.status, 204, "PUT {round}: {}", r.body);
        }
    });
    let mut reads = 0;
    while !writer.is_finished() || reads < 50 {
        let r = server.get_settings();
        assert_eq!(r.status, 200, "a read during writes: {}", r.body);
        let v = json_of(&r);
        let round = v["round"].as_u64().expect("a whole layout") as usize;
        let tag = v["tag"].as_str().expect("a whole layout");
        assert_eq!(v, layout(tag, round), "a read saw a mix");
        reads += 1;
    }
    writer.join().unwrap();
}

/// Behavior: "a crash mid-write leaves the old file whole." The server is
/// killed while `PUT`s are under way: the file holds one whole value.
#[test]
fn killing_the_server_mid_write_leaves_a_whole_file() {
    let s = Scratch::new("crash");
    let file = s.path().join("dashboard.json");
    std::fs::write(&file, layout("first", 0).to_string()).unwrap();
    let mut server = start(&s.data(), &file);
    let (addr, token) = (server.addr, server.token.clone());
    let stored = Arc::new(AtomicUsize::new(0));
    let writer = {
        let stored = stored.clone();
        std::thread::spawn(move || {
            for round in 1..10_000 {
                let r = std::panic::catch_unwind(|| {
                    put(addr, &token, &layout("w", round).to_string()).status
                });
                match r {
                    Ok(204) => {
                        stored.fetch_add(1, Ordering::SeqCst);
                    }
                    _ => return,
                }
            }
        })
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while stored.load(Ordering::SeqCst) < 20 {
        assert!(Instant::now() < deadline, "the PUTs did not go through");
        std::thread::sleep(Duration::from_millis(1));
    }
    server.kill();
    let _ = writer.join();
    let v = read_json(&file);
    let round = v["round"].as_u64().expect("a whole layout") as usize;
    let tag = v["tag"].as_str().expect("a whole layout");
    assert_eq!(v, layout(tag, round), "the file is not one whole value");
}

/// Behavior: "Two `PUT`s at once: one wins whole. The file is never a mix
/// of the two."
#[test]
fn two_puts_at_once_one_wins_whole() {
    let s = Scratch::new("two-puts");
    let file = s.path().join("dashboard.json");
    let server = start(&s.data(), &file);
    for round in 0..20 {
        let gate = Arc::new(Barrier::new(2));
        let writers: Vec<_> = ["left", "right"]
            .into_iter()
            .map(|tag| {
                let (gate, token, addr) = (gate.clone(), server.token.clone(), server.addr);
                std::thread::spawn(move || {
                    let body = layout(tag, round).to_string();
                    gate.wait();
                    put(addr, &token, &body).status
                })
            })
            .collect();
        for w in writers {
            assert_eq!(w.join().unwrap(), 204, "round {round}");
        }
        let (left, right) = (layout("left", round), layout("right", round));
        let read = json_of(&server.get_settings());
        assert!(
            read == left || read == right,
            "round {round}: a mix was read"
        );
        let on_disk = read_json(&file);
        assert!(
            on_disk == left || on_disk == right,
            "round {round}: the file is a mix"
        );
        assert_eq!(read, on_disk, "round {round}: the read is not the file");
    }
}

/// Behavior: "The file exists but is not valid JSON (edited by hand) →
/// `GET` answers 500 with a message naming the problem [default]."
#[test]
fn a_file_that_is_not_json_makes_get_answer_500_with_a_message() {
    let s = Scratch::new("bad-file-get");
    let file = s.path().join("dashboard.json");
    std::fs::write(&file, "{\"cards\": [\"inbox\",, }").unwrap();
    let server = start(&s.data(), &file);
    let r = server.get_settings();
    assert_eq!(r.status, 500, "{}", r.body);
    let why = json_of(&r)["error"].as_str().map(str::to_owned);
    assert!(
        why.as_deref().is_some_and(|w| !w.trim().is_empty()),
        "no message: {}",
        r.body
    );
}

/// Behavior: "The file exists but is not valid JSON ... a `PUT` replaces it
/// [default]."
#[test]
fn a_put_replaces_a_file_that_is_not_json() {
    let s = Scratch::new("bad-file-put");
    let file = s.path().join("dashboard.json");
    std::fs::write(&file, "cards = inbox, goals").unwrap();
    let server = start(&s.data(), &file);
    let value = json!({ "cards": ["inbox", "goals"] });
    assert_eq!(server.put_settings(&value.to_string()).status, 204);
    let r = server.get_settings();
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json_of(&r), value);
    assert_eq!(read_json(&file), value);
}

/// Behavior: "`--settings` names a path whose folder does not exist → the
/// server refuses to start, with a message naming the folder [default]."
#[test]
fn the_server_refuses_to_start_when_the_settings_folder_does_not_exist() {
    let s = Scratch::new("no-folder");
    let data = s.data();
    let folder = s.path().join("config");
    let r = launch(&args(&[
        &"--data",
        &data,
        &"--settings",
        &folder.join("dashboard.json"),
    ]));
    match r {
        Ok(_) => panic!("the server started with no folder {}", folder.display()),
        Err(refused) => {
            assert_ne!(refused.code, Some(0), "{refused:?}");
            assert!(
                refused.stderr.contains(&folder.display().to_string()),
                "the message does not name {}: {refused:?}",
                folder.display()
            );
        }
    }
    // With the folder made, the same command starts.
    std::fs::create_dir_all(&folder).unwrap();
    let server = start(&data, &folder.join("dashboard.json"));
    assert_eq!(json_of(&server.get_settings()), Value::Null);
}

/// Behavior: "A `--settings` with no value → the usage error, as other flags
/// give." The error `--pages` gives with no value, for `--settings`.
#[test]
fn settings_with_no_value_gives_the_usage_error_other_flags_give() {
    let s = Scratch::new("no-value");
    let data = s.data();
    let other = launch(&args(&[&"--data", &data, &"--pages"]))
        .err()
        .expect("--pages with no value started the server");
    let settings = launch(&args(&[&"--data", &data, &"--settings"]))
        .err()
        .expect("--settings with no value started the server");
    assert_ne!(settings.code, Some(0), "{settings:?}");
    assert_eq!(settings.code, other.code, "{settings:?} / {other:?}");
    // The same words, with the flag's name: "<flag> needs a value. usage: …".
    let (other_why, other_usage) = other.stderr.split_once("usage:").expect("a usage line");
    let (why, usage) = settings
        .stderr
        .split_once("usage:")
        .unwrap_or_else(|| panic!("no usage line: {settings:?}"));
    assert_eq!(why, other_why.replace("--pages", "--settings"));
    assert_eq!(usage, other_usage);
    assert!(
        usage.contains("--settings"),
        "the usage omits --settings: {usage}"
    );
}
