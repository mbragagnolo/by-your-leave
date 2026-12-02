//! Stage C part 1 exit criteria (`docs/ROADMAP.md`): the dashboard's server,
//! read-only (D-93, D-95). These run the server against a stand-in kernel,
//! on every platform; `chat_c1_dashboard.rs` in the kernel's tests runs it
//! against the real one, on Windows.

use by_your_leave_dashboard::{Dashboard, Kernel, Options, is_read};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A kernel that answers reads from a fixed status and streams the events
/// a test pushes. `stop` ends its subscription, as a kernel that stops.
struct Stand {
    up: AtomicBool,
    requests: Mutex<Vec<HumanRequest>>,
    subscriptions: AtomicUsize,
    after: Mutex<Vec<u64>>,
    events: Mutex<Option<Sender<Value>>>,
    status: Value,
}

impl Stand {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            up: AtomicBool::new(true),
            requests: Mutex::new(Vec::new()),
            subscriptions: AtomicUsize::new(0),
            after: Mutex::new(Vec::new()),
            events: Mutex::new(None),
            status: json!({
                "goals": [{ "id": "g1", "pack": "notes", "description": "<script>alert(1)</script>",
                            "status": "working", "detail": null }],
                "escalations": [],
                "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                            "budget_model_calls": 1, "budget_actions": 1 },
                "kill_switch": null,
                "last_seq": 7,
            }),
        })
    }

    fn push(&self, event: Value) {
        self.events
            .lock()
            .unwrap()
            .as_ref()
            .expect("subscribed")
            .send(event)
            .unwrap();
    }

    /// The kernel stops: its subscription ends, and it answers nothing.
    fn stop(&self) {
        self.up.store(false, Ordering::SeqCst);
        self.events.lock().unwrap().take();
    }

    fn start_again(&self) {
        self.up.store(true, Ordering::SeqCst);
    }

    fn subscriptions(&self) -> usize {
        self.subscriptions.load(Ordering::SeqCst)
    }
}

impl Kernel for Stand {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        if !self.up.load(Ordering::SeqCst) {
            return Err("no kernel serves this folder".into());
        }
        Ok(match request {
            HumanRequest::Status => HumanResponse::Ok {
                result: self.status.clone(),
            },
            HumanRequest::GoalTree { goal } if goal != "g1" => HumanResponse::Error {
                message: format!("there is no goal {goal}"),
            },
            other => HumanResponse::Ok {
                result: json!({ "asked": format!("{other:?}") }),
            },
        })
    }

    fn subscribe(
        &self,
        after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String> {
        self.requests
            .lock()
            .unwrap()
            .push(HumanRequest::Subscribe { after_seq });
        if !self.up.load(Ordering::SeqCst) {
            return Err("no kernel serves this folder".into());
        }
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        self.after.lock().unwrap().push(after_seq);
        let (tx, rx) = channel();
        *self.events.lock().unwrap() = Some(tx);
        for e in rx {
            if !on_event(e) {
                break;
            }
        }
        Ok(())
    }
}

// -- an HTTP client of the simplest kind --------------------------------------

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    }
}

fn send(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, String)]) -> Reply {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Host")) {
        text.push_str(&format!("Host: {addr}\r\n"));
    }
    for (k, v) in headers {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    if method == "POST" {
        text.push_str("Content-Length: 0\r\n");
    }
    text.push_str("\r\n");
    c.write_all(text.as_bytes()).unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Reply {
        status,
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

fn get(addr: SocketAddr, path: &str, headers: &[(&str, String)]) -> Reply {
    send(addr, "GET", path, headers)
}

fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

/// Start a server on `kernel` and open its link: the session token.
fn started(kernel: Arc<Stand>, options: Options) -> (Dashboard, String) {
    let d = Dashboard::start(kernel, options).unwrap();
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    let r = get(d.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let token = r
        .header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned();
    (d, token)
}

/// A page's open stream of changes.
struct Stream {
    c: TcpStream,
    seen: String,
}

impl Stream {
    fn open(addr: SocketAddr, token: &str) -> Self {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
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

    /// Read until `want` has arrived; return what arrived after the last
    /// time.
    fn until(&mut self, want: &str) -> String {
        let start = self.seen.len();
        let mut buf = [0u8; 4096];
        while !self.seen[start..].contains(want) {
            let n = self
                .c
                .read(&mut buf)
                .unwrap_or_else(|e| panic!("waiting for {want:?}: {e}; seen {:?}", self.seen));
            assert!(
                n > 0,
                "the stream ended waiting for {want:?}: {:?}",
                self.seen
            );
            self.seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        self.seen[start..].to_owned()
    }
}

const ROUTES: &[&str] = &[
    "/api/status",
    "/api/tree?goal=g1",
    "/api/trace?event=e1",
    "/api/search?type=action.*",
    "/api/events",
    "/api/reconnect",
];

// -- the criteria --------------------------------------------------------------

/// The server listens on the loopback address only. A connection to the
/// machine's other addresses is not accepted (FR-ENC-4).
#[test]
fn the_server_listens_on_the_loopback_address_only() {
    let (d, _) = started(Stand::new(), Options::default());
    assert!(d.addr.ip().is_loopback(), "{}", d.addr);
    // This machine's address toward the outside: a UDP connect sends nothing.
    let other = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|a| a.ip())
        .ok()
        .filter(|ip: &IpAddr| !ip.is_loopback() && !ip.is_unspecified());
    match other {
        Some(ip) => {
            let r = TcpStream::connect_timeout(
                &SocketAddr::new(ip, d.addr.port()),
                Duration::from_secs(2),
            );
            assert!(r.is_err(), "the server answered on {ip}");
        }
        None => eprintln!("this machine has no address but loopback: nothing more to try"),
    }
}

/// A request with no secret, or a wrong one, is refused, for the pages'
/// data and for every operation.
#[test]
fn a_request_with_no_session_or_a_wrong_one_is_refused() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let before = kernel.requests.lock().unwrap().len();
    for route in ROUTES {
        for method in ["GET", "POST"] {
            for auth in [
                vec![],
                vec![bearer("wrong")],
                vec![bearer(&token[..token.len() - 1])],
            ] {
                let r = send(d.addr, method, route, &auth);
                assert_eq!(r.status, 401, "{method} {route} {auth:?}: {}", r.body);
            }
        }
    }
    assert_eq!(
        kernel.requests.lock().unwrap().len(),
        before,
        "a refused request reached the kernel"
    );
    assert_eq!(get(d.addr, "/api/status", &[bearer(&token)]).status, 200);
}

/// The link `byleave` opens works once: a second use of it is refused.
#[test]
fn the_link_works_once() {
    let d = Dashboard::start(Stand::new(), Options::default()).unwrap();
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    assert!(path.starts_with("/?once="), "{path}");
    // A wrong secret does not use it up.
    assert_eq!(get(d.addr, "/?once=0123456789abcdef", &[]).status, 403);
    let first = get(d.addr, &path, &[]);
    assert_eq!(first.status, 303);
    let token = first.header("Location").unwrap()["/#session=".len()..].to_owned();
    let second = get(d.addr, &path, &[]);
    assert_eq!(second.status, 403, "{}", second.body);
    assert!(second.header("Location").is_none());
    // The session it gave still works.
    assert_eq!(get(d.addr, "/api/status", &[bearer(&token)]).status, 200);
}

/// A request that a page of another site makes from the owner's browser is
/// refused, though the browser adds what it holds for the server. A request
/// whose `Host` is not the server's own address is refused.
#[test]
fn a_request_from_another_site_or_for_another_host_is_refused() {
    let kernel = Stand::new();
    let d = Dashboard::start(kernel.clone(), Options::default()).unwrap();
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    let port = d.addr.port();
    // Not even the link is used up by a foreign request.
    for foreign in [
        vec![("Host", format!("localhost:{port}"))],
        vec![("Host", "evil.example".to_owned())],
        vec![("Sec-Fetch-Site", "cross-site".to_owned())],
    ] {
        assert_eq!(get(d.addr, &path, &foreign).status, 403, "{foreign:?}");
    }
    let r = get(d.addr, &path, &[("Sec-Fetch-Site", "none".to_owned())]);
    assert_eq!(r.status, 303, "the link opened from outside the browser");
    let token = r.header("Location").unwrap()["/#session=".len()..].to_owned();
    let before = kernel.requests.lock().unwrap().len();
    for route in ROUTES {
        for foreign in [
            ("Host", format!("localhost:{port}")),
            ("Host", format!("dashboard.evil.example:{port}")),
            ("Origin", "http://evil.example".to_owned()),
            ("Origin", format!("http://127.0.0.1:{}", port + 1)),
            ("Origin", "null".to_owned()),
            ("Sec-Fetch-Site", "cross-site".to_owned()),
            // Another port of this machine is the same site, not the same
            // origin.
            ("Sec-Fetch-Site", "same-site".to_owned()),
        ] {
            let r = send(d.addr, "GET", route, &[bearer(&token), foreign.clone()]);
            assert_eq!(r.status, 403, "{route} {foreign:?}: {}", r.body);
        }
    }
    assert_eq!(kernel.requests.lock().unwrap().len(), before);
    let own = [
        bearer(&token),
        ("Origin", format!("http://{}", d.addr)),
        ("Sec-Fetch-Site", "same-origin".to_owned()),
    ];
    assert_eq!(get(d.addr, "/api/status", &own).status, 200);
}

/// In part 1 the server offers no operation that changes anything in the
/// kernel: whatever is asked, it sends the kernel only reads.
#[test]
fn the_server_sends_the_kernel_only_reads() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let auth = [bearer(&token)];
    let mut paths: Vec<String> = ROUTES.iter().map(|r| (*r).to_owned()).collect();
    for op in [
        "submit_goal",
        "answer",
        "set_policy",
        "engage_kill_switch",
        "release_kill_switch",
        "cancel_goal",
        "load_pack",
        "signed",
        "prepare",
        "open_root",
        "undo",
    ] {
        paths.push(format!("/api/{op}"));
        paths.push(format!("/api/status?op={op}"));
    }
    paths.push("/api/".into());
    paths.push("/api/status/../answer".into());
    for path in &paths {
        for method in ["GET", "POST", "PUT", "DELETE", "PATCH"] {
            if path == "/api/events" && method == "GET" {
                continue;
            }
            let r = send(d.addr, method, path, &auth);
            assert!(
                matches!(r.status, 200 | 202 | 400 | 404 | 405),
                "{method} {path}: {} {}",
                r.status,
                r.body
            );
        }
    }
    let _stream = Stream::open(d.addr, &token);
    for r in kernel.requests.lock().unwrap().iter() {
        assert!(is_read(r), "the server sent the kernel {r:?}");
    }
    // A write to a read is refused as a method, not passed on.
    assert_eq!(send(d.addr, "POST", "/api/status", &auth).status, 405);
    assert_eq!(
        send(d.addr, "DELETE", "/api/tree?goal=g1", &auth).status,
        405
    );
}

/// An escalation raised, and a goal's change of status, appear on an open
/// page with no reload. The server holds one subscription to the kernel and
/// the page one connection to the server.
#[test]
fn changes_reach_every_open_page_through_one_subscription() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let mut pages: Vec<Stream> = (0..3).map(|_| Stream::open(d.addr, &token)).collect();
    for p in &mut pages {
        p.until("event: connected");
    }
    assert_eq!(kernel.subscriptions(), 1, "one subscription for every page");
    // It subscribed after the last event the status named, so it does not
    // read the whole log again.
    assert_eq!(*kernel.after.lock().unwrap(), vec![7]);
    kernel.push(json!({
        "seq": 8, "id": "e8", "event_type": "escalation.raised",
        "goal": { "goal_id": "g1", "root_goal_id": "g1" },
        "payload": { "question": "<b>secret words</b>" },
    }));
    kernel.push(json!({
        "seq": 9, "id": "e9", "event_type": "goal.completed",
        "goal": { "goal_id": "g1", "root_goal_id": "g1" }, "payload": {},
    }));
    for p in &mut pages {
        let got = p.until("\"seq\":9");
        assert!(got.contains("event: log"), "{got}");
        assert!(got.contains("\"type\":\"escalation.raised\""), "{got}");
        assert!(got.contains("\"goal\":\"g1\""), "{got}");
        // A summary of where it is, not what it says.
        assert!(!got.contains("secret words"), "{got}");
    }
    assert_eq!(kernel.subscriptions(), 1);
}

/// When the kernel stops, the open page says that it is not connected.
/// While it is not connected, the server tries the kernel again only when a
/// page asks: when a page is loaded, or when the owner chooses to reconnect.
#[test]
fn when_the_kernel_stops_the_page_is_told_and_nothing_tries_again_unasked() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let mut page = Stream::open(d.addr, &token);
    page.until("event: connected");
    kernel.stop();
    let got = page.until("event: disconnected");
    assert!(got.contains("the kernel stopped"), "{got}");
    // The kernel is back, but no one asks: the server does not try.
    kernel.start_again();
    let asked = kernel.requests.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        kernel.requests.lock().unwrap().len(),
        asked,
        "the server tried on its own"
    );
    assert_eq!(kernel.subscriptions(), 1);
    // The owner chooses to reconnect.
    let r = send(d.addr, "POST", "/api/reconnect", &[bearer(&token)]);
    assert_eq!(r.status, 202, "{}", r.body);
    page.until("event: connected");
    assert_eq!(kernel.subscriptions(), 2);
    // Down again; a page being loaded is the other way to ask.
    kernel.stop();
    page.until("event: disconnected");
    kernel.start_again();
    let mut loaded = Stream::open(d.addr, &token);
    loaded.until("event: connected");
    page.until("event: connected");
    assert_eq!(kernel.subscriptions(), 3);
}

/// A read while the kernel is down says so, and is a page asking.
#[test]
fn a_read_while_the_kernel_is_down_says_it_is_not_connected() {
    let kernel = Stand::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let mut page = Stream::open(d.addr, &token);
    page.until("event: connected");
    kernel.stop();
    page.until("event: disconnected");
    let r = get(d.addr, "/api/status", &[bearer(&token)]);
    assert_eq!(r.status, 503, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(body["connected"], false);
}

/// Text that a model or the environment wrote is shown as text: the server
/// sends the kernel's answers as JSON the browser will not take for a page,
/// and the pages run only the server's own scripts.
#[test]
fn the_kernel_s_text_is_sent_as_data_and_pages_run_only_their_own_scripts() {
    let (d, token) = started(Stand::new(), Options::default());
    let r = get(d.addr, "/api/status", &[bearer(&token)]);
    assert_eq!(r.status, 200);
    assert!(r.body.contains("<script>alert(1)</script>"));
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(
        r.header("X-Content-Type-Options").as_deref(),
        Some("nosniff")
    );
    let page = get(d.addr, "/", &[]);
    assert_eq!(page.status, 200);
    assert!(
        page.header("Content-Type")
            .unwrap()
            .starts_with("text/html")
    );
    let csp = page.header("Content-Security-Policy").unwrap();
    for rule in [
        "default-src 'none'",
        "script-src 'self'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(csp.contains(rule), "{csp}");
    }
    assert!(
        !csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"),
        "{csp}"
    );
    assert_eq!(
        get(d.addr, "/app.js", &[])
            .header("Content-Type")
            .as_deref(),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(get(d.addr, "/../Cargo.toml", &[]).status, 404);
    assert_eq!(send(d.addr, "POST", "/", &[]).status, 405);
}

/// The built-in pages set every text from the kernel as text, draw cards
/// only from the kernel's fields, and run nothing on a timer. A check of the
/// source, as no browser runs in these tests.
#[test]
fn the_built_in_pages_interpret_no_markup_and_run_on_no_timer() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("pages");
    let js = std::fs::read_to_string(dir.join("app.js")).unwrap();
    for banned in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "new Function",
        "setTimeout",
        "setInterval",
        "EventSource",
        "srcdoc",
        "createContextualFragment",
        "DOMParser",
        ".href",
        "javascript:",
    ] {
        assert!(!js.contains(banned), "app.js uses {banned}");
    }
    // `el` sets no attribute from the kernel's text.
    assert!(js.contains("k === 'type' || k === 'name' || k === 'placeholder' || k === 'colspan'"));
    let html = std::fs::read_to_string(dir.join("index.html")).unwrap();
    assert_eq!(
        html.matches("<script").count(),
        html.matches("<script src=").count(),
        "an inline script"
    );
    assert!(!html.contains(" on"), "an inline handler");
}

/// With the setting naming another folder, the server serves those pages.
/// Its operations and its refusals are the same.
#[test]
fn another_folder_of_pages_is_served_with_the_same_operations_and_refusals() {
    let dir = std::env::temp_dir().join(format!("byleave-pages-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("css")).unwrap();
    std::fs::write(dir.join("index.html"), "<p>a distribution's page</p>").unwrap();
    std::fs::write(dir.join("css/site.css"), "p{}").unwrap();
    let kernel = Stand::new();
    let (d, token) = started(
        kernel.clone(),
        Options {
            pages: Some(dir.clone()),
            port: 0,
        },
    );
    let r = get(d.addr, "/", &[]);
    assert_eq!(r.status, 200);
    assert_eq!(r.body, "<p>a distribution's page</p>");
    assert_eq!(
        get(d.addr, "/css/site.css", &[])
            .header("Content-Type")
            .as_deref(),
        Some("text/css; charset=utf-8")
    );
    assert_eq!(
        get(d.addr, "/app.js", &[]).status,
        404,
        "the built-in pages are not mixed in"
    );
    assert_eq!(get(d.addr, "/../index.html", &[]).status, 404);
    assert_eq!(get(d.addr, "/api/status", &[]).status, 401);
    assert_eq!(get(d.addr, "/api/status", &[bearer(&token)]).status, 200);
    assert_eq!(
        get(
            d.addr,
            "/api/status",
            &[bearer(&token), ("Host", "evil.example".into())]
        )
        .status,
        403
    );
    assert_eq!(
        send(d.addr, "POST", "/api/status", &[bearer(&token)]).status,
        405
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The kernel's process depends on no HTTP crate (D-25): the HTTP server is
/// this crate's alone.
#[test]
fn the_kernel_depends_on_no_http_crate() {
    let out = std::process::Command::new(env!("CARGO"))
        .args([
            "tree",
            "-q",
            "-p",
            "by-your-leave",
            "-e",
            "normal",
            "--prefix",
            "none",
            "--offline",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8_lossy(&out.stdout);
    for http in [
        "tiny_http",
        "hyper",
        "axum",
        "actix",
        "warp",
        "rouille",
        "reqwest",
        "ureq",
        "httparse",
        "h2 ",
    ] {
        assert!(
            !tree.lines().any(|l| l.starts_with(http)),
            "the kernel depends on {http}"
        );
    }
    assert!(
        tree.lines().any(|l| l.starts_with("rusqlite")),
        "the tree was read: {tree}"
    );
}
