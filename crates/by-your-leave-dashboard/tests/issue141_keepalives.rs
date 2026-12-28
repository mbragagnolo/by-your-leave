//! Functional tests for issue #141, part 2 of #139: the dashboard's side of
//! the phone app's notifications. The dashboard writes a keepalive comment
//! frame on every open `/api/events` stream while nothing else is sent, so
//! the phone app (and a page) can tell a live stream from a dead one.
//! Written from the brief alone, before the build.
//!
//! The brief's build notes: "a stream with no events gets a keepalive within
//! 30 s. Use a shorter interval under test only if the code takes it as a
//! parameter." The code takes none today, so these wait on the real clock,
//! up to 30 s per keepalive.
//!
//! The app's side of #141 (the service, the notifications, the reminders,
//! the reconnects) is driven on an emulator by the instrumented tests in
//! `android/app/src/androidTest/` (`Issue141NotificationsTest`).

mod common;

use by_your_leave_dashboard::{Clock, Dashboard, Kernel, Network, Options, SystemClock};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::Stand;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The keepalive comment frame, as the brief gives it.
const KEEPALIVE: &str = ": keepalive\n\n";

/// How long a stream with nothing else to send may go without a keepalive:
/// the build notes' 30 s (the brief's interval is "at least every 25 s").
const WITHIN: Duration = Duration::from_secs(30);

/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// The session token of `pixel`, the phone already claimed.
const PIXEL_TOKEN: &str = "pixel-session-token";

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// -- a stand-in kernel with one claimed phone ---------------------------------

/// A kernel with one phone, `pixel`, claimed with [`PIXEL_TOKEN`], that
/// streams the events a test pushes.
struct OnePhone {
    events: Mutex<Option<Sender<Value>>>,
    subscriptions: AtomicUsize,
    seq: AtomicU64,
}

impl OnePhone {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(None),
            subscriptions: AtomicUsize::new(0),
            seq: AtomicU64::new(7),
        })
    }

    fn push(&self, event_type: &str) {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = json!({
            "seq": seq, "id": format!("e{seq}"), "event_type": event_type,
            "goal": null, "payload": {},
        });
        self.events
            .lock()
            .unwrap()
            .as_ref()
            .expect("subscribed")
            .send(event)
            .unwrap();
    }
}

impl Kernel for OnePhone {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        let ok = |result| Ok(HumanResponse::Ok { result });
        match request {
            HumanRequest::Status => ok(json!({
                "goals": [], "escalations": [],
                "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                            "budget_model_calls": 1, "budget_actions": 1 },
                "kill_switch": null, "last_seq": 7, "phone_idle_days": 30,
            })),
            HumanRequest::Phones => ok(json!([{
                "name": "pixel", "paired_at": 0, "claimed": true, "removed": false,
                "session_hash": sha256_hex(PIXEL_TOKEN),
            }])),
            other => ok(json!({ "asked": format!("{other:?}") })),
        }
    }

    fn subscribe(
        &self,
        _after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String> {
        let (tx, rx) = channel();
        *self.events.lock().unwrap() = Some(tx);
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        for e in rx {
            if !on_event(e) {
                break;
            }
        }
        Ok(())
    }
}

// -- a client that reads a stream with a clock --------------------------------

/// An open `/api/events` stream, read as its body arrives: decoded from its
/// chunks when the response is chunked (the phone's), as it is otherwise
/// (the desktop's).
struct Events {
    c: TcpStream,
    raw: Vec<u8>,
    head: Option<String>,
    /// Where the undecoded part of `raw` starts, past the head.
    at: usize,
    /// The body so far, decoded.
    body: String,
    /// The stream's last chunk arrived.
    ended: bool,
}

impl Events {
    fn open(addr: SocketAddr, token: &str) -> Self {
        let mut c = TcpStream::connect(addr).unwrap();
        write!(
            c,
            "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
        )
        .unwrap();
        Self {
            c,
            raw: Vec::new(),
            head: None,
            at: 0,
            body: String::new(),
            ended: false,
        }
    }

    fn chunked(&self) -> bool {
        self.head.as_deref().is_some_and(|h| {
            h.to_ascii_lowercase()
                .contains("transfer-encoding: chunked")
        })
    }

    /// Decode what has arrived of the body.
    fn decode(&mut self) {
        if self.head.is_none() {
            let Some(i) = self.raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                return;
            };
            self.head = Some(String::from_utf8_lossy(&self.raw[..i]).into_owned());
            self.at = i + 4;
        }
        if !self.chunked() {
            self.body
                .push_str(&String::from_utf8_lossy(&self.raw[self.at..]));
            self.at = self.raw.len();
            return;
        }
        loop {
            let rest = &self.raw[self.at..];
            let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else {
                return;
            };
            let size = String::from_utf8_lossy(&rest[..eol]);
            let size = usize::from_str_radix(size.trim(), 16)
                .unwrap_or_else(|_| panic!("not a chunk size: {size:?} in {:?}", self.body));
            if rest.len() < eol + 2 + size + 2 {
                return;
            }
            let data = &rest[eol + 2..eol + 2 + size];
            assert_eq!(
                &rest[eol + 2 + size..eol + 2 + size + 2],
                b"\r\n",
                "a chunk not ended by CRLF"
            );
            self.body.push_str(&String::from_utf8_lossy(data));
            self.at += eol + 2 + size + 2;
            if size == 0 {
                self.ended = true;
                return;
            }
        }
    }

    /// Read until the body holds `want` after byte `from`, for at most
    /// `limit`; the body's length just past `want`, or `None` when `limit`
    /// passed first. Panics if the stream ends.
    fn until(&mut self, from: usize, want: &str, limit: Duration) -> Option<usize> {
        let deadline = Instant::now() + limit;
        let mut buf = [0u8; 4096];
        loop {
            if let Some(i) = self.body.get(from..).and_then(|b| b.find(want)) {
                return Some(from + i + want.len());
            }
            assert!(!self.ended, "the stream ended: {:?}", self.body);
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            self.c.set_read_timeout(Some(left)).unwrap();
            match self.c.read(&mut buf) {
                Ok(0) => panic!("the connection closed: {:?}", self.body),
                Ok(n) => {
                    self.raw.extend_from_slice(&buf[..n]);
                    self.decode();
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return None;
                }
                Err(e) => panic!("reading the stream: {e}; seen {:?}", self.body),
            }
        }
    }
}

/// Start a server and wait until it has subscribed to `kernel`.
fn start(kernel: Arc<dyn Kernel>, subscribed: impl Fn() -> usize, options: Options) -> Dashboard {
    let d = Dashboard::start(kernel, options).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while subscribed() == 0 {
        assert!(Instant::now() < deadline, "the server did not subscribe");
        std::thread::sleep(Duration::from_millis(5));
    }
    d
}

/// The stream's opening frame has arrived, then a keepalive within
/// [`WITHIN`] of it, and nothing else between the two; then, after
/// `event` has arrived as a frame, another keepalive within [`WITHIN`].
fn keepalives_on(s: &mut Events, push_event: impl FnOnce(), stream: &str) {
    let opened = s
        .until(0, "event: connected\n", Duration::from_secs(10))
        .unwrap_or_else(|| panic!("the {stream} stream sent no `connected` frame"));
    let opened = s.until(opened, "\n\n", Duration::from_secs(1)).unwrap();
    let first = s.until(opened, KEEPALIVE, WITHIN).unwrap_or_else(|| {
        panic!(
            "#141: the {stream} stream sent no keepalive within {WITHIN:?} with nothing else to \
             send: {:?}",
            s.body
        )
    });
    assert_eq!(
        &s.body[opened..first],
        KEEPALIVE,
        "the {stream} stream sent something besides the keepalive while it had nothing to send"
    );

    // Nothing else is sent for a while after an event either: the keepalive
    // follows the last frame, whatever it was.
    push_event();
    let logged = s
        .until(first, "event: log\n", Duration::from_secs(10))
        .unwrap_or_else(|| panic!("the event did not reach the {stream} stream"));
    let logged = s.until(logged, "\n\n", Duration::from_secs(1)).unwrap();
    s.until(logged, KEEPALIVE, WITHIN).unwrap_or_else(|| {
        panic!(
            "#141: the {stream} stream sent no keepalive within {WITHIN:?} after its last event: \
             {:?}",
            s.body
        )
    });
}

/// Done when: "Keepalives: the dashboard writes `: keepalive\n\n` on every
/// open `/api/events` stream at least every 25 s while nothing else is
/// sent, desktop and phone alike." The desktop's stream, on the loopback
/// address.
#[test]
fn issue141_the_desktop_stream_gets_a_keepalive_while_nothing_else_is_sent() {
    let kernel = Stand::new();
    let d = Dashboard::start(kernel.clone(), Options::default()).unwrap();
    // The desktop's session: the server's link, opened.
    let deadline = Instant::now() + Duration::from_secs(10);
    while kernel.subscriptions() == 0 {
        assert!(Instant::now() < deadline, "the server did not subscribe");
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    let r = common::get(d.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let token = r
        .header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned();

    let mut s = Events::open(d.addr, &token);
    keepalives_on(
        &mut s,
        || {
            kernel.push(json!({
                "seq": 8, "id": "e8", "event_type": "goal.submitted",
                "goal": { "goal_id": "g1" }, "payload": {},
            }))
        },
        "desktop",
    );
}

/// Done when: "Keepalives: ... desktop and phone alike." The phone's
/// stream, on the network server: chunked, so each keepalive is read from
/// the decoded body, and the stream does not end for it.
#[test]
fn issue141_the_phone_stream_gets_a_keepalive_while_nothing_else_is_sent() {
    let kernel = OnePhone::new();
    let k = kernel.clone();
    let d = start(
        kernel.clone(),
        move || k.subscriptions.load(Ordering::SeqCst),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".to_owned()],
                clock: Arc::new(SystemClock) as Arc<dyn Clock>,
            }),
            ..Options::default()
        },
    );

    let mut s = Events::open(d.addr, PIXEL_TOKEN);
    keepalives_on(&mut s, || kernel.push("goal.submitted"), "phone");
    assert!(
        s.chunked(),
        "the phone's stream is not chunked: {:?}",
        s.head
    );
    assert!(!s.ended, "the phone's stream ended: {:?}", s.body);
}
