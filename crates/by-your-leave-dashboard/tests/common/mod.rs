//! What the dashboard server's tests share: a stand-in kernel and an HTTP
//! client of the simplest kind.
#![allow(dead_code)]

use by_your_leave_dashboard::{Dashboard, Kernel, Options};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A kernel that answers reads from a fixed status and streams the events
/// a test pushes. `stop` ends its subscription, as a kernel that stops.
pub struct Stand {
    up: AtomicBool,
    pub requests: Mutex<Vec<HumanRequest>>,
    subscriptions: AtomicUsize,
    pub after: Mutex<Vec<u64>>,
    events: Mutex<Option<Sender<Value>>>,
    pub status: Mutex<Value>,
}

impl Stand {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            up: AtomicBool::new(true),
            requests: Mutex::new(Vec::new()),
            subscriptions: AtomicUsize::new(0),
            after: Mutex::new(Vec::new()),
            events: Mutex::new(None),
            status: Mutex::new(json!({
                "goals": [{ "id": "g1", "pack": "notes", "description": "<script>alert(1)</script>",
                            "status": "working", "detail": null }],
                "escalations": [],
                "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                            "budget_model_calls": 1, "budget_actions": 1 },
                "kill_switch": null,
                "last_seq": 7,
            })),
        })
    }

    pub fn push(&self, event: Value) {
        self.events
            .lock()
            .unwrap()
            .as_ref()
            .expect("subscribed")
            .send(event)
            .unwrap();
    }

    /// The kernel stops: its subscription ends, and it answers nothing.
    pub fn stop(&self) {
        self.up.store(false, Ordering::SeqCst);
        self.events.lock().unwrap().take();
    }

    pub fn start_again(&self) {
        self.up.store(true, Ordering::SeqCst);
    }

    pub fn subscriptions(&self) -> usize {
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
                result: self.status.lock().unwrap().clone(),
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

pub struct Reply {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    }
}

pub fn send(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, String)]) -> Reply {
    send_body(addr, method, path, headers, "")
}

/// A request with `body` as it is, of the length it has.
pub fn send_body(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &str,
) -> Reply {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Host")) {
        text.push_str(&format!("Host: {addr}\r\n"));
    }
    for (k, v) in headers {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    if method != "GET" || !body.is_empty() {
        text.push_str(&format!("Content-Length: {}\r\n", body.len()));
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
    Reply {
        status,
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

pub fn get(addr: SocketAddr, path: &str, headers: &[(&str, String)]) -> Reply {
    send(addr, "GET", path, headers)
}

pub fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

/// Start a server on `kernel` and open its link: the session token.
pub fn started(kernel: Arc<Stand>, options: Options) -> (Dashboard, String) {
    let d = Dashboard::start(kernel.clone(), options).unwrap();
    // The server reads the status and subscribes on a thread of its own:
    // until it has, a test counting what reached the kernel would race it.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while kernel.subscriptions() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the server did not subscribe"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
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
pub struct Stream {
    c: TcpStream,
    seen: String,
}

impl Stream {
    pub fn open(addr: SocketAddr, token: &str) -> Self {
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
    pub fn until(&mut self, want: &str) -> String {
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

pub const ROUTES: &[&str] = &[
    "/api/status",
    "/api/tree?goal=g1",
    "/api/result?goal=a1111111-1111-7111-8111-111111111111",
    "/api/trace?event=e1",
    "/api/search?type=action.*",
    "/api/events",
    "/api/reconnect",
];
