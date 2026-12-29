//! Stage C part 4, part 2 (#64): the network dashboard (D-104, D-105). The
//! server in its network mode: it listens on the mesh's address, answers
//! only its own host names, admits a paired phone by its code, keeps the
//! phones' sessions from the kernel's log, starts no decision and removes a
//! phone left unused. These run the server against a stand-in kernel that
//! knows the phone operations, on every platform; `127.0.0.2` stands in
//! for the mesh's address. `part4_command_and_pages.rs` runs the program
//! and reads the pages; `chat_c4_network.rs` in the kernel's tests runs the
//! real kernel.
//!
//! The library's surface for the network mode is the brief's, settled as
//! `[default]` on the issue: `Options::network`, a [`Network`] with the
//! `listen` address, the `hosts` names and an injectable [`Clock`].

mod common;

use by_your_leave_dashboard::{Clock, Dashboard, Kernel, Network, Options};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::{Reply, bearer, get, send, send_body};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 24 * 60 * 60 * 1000;
const MINUTE: i64 = 60 * 1000;
/// When the tests' clock starts.
const T0: i64 = 1_800_000_000_000;
/// The global `phone_idle_days` the stand-in kernel's status gives.
const IDLE_DAYS: i64 = 2;
/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const HOSTS: [&str; 2] = ["desk.mesh", "desk"];

/// SHA-256 of `text`, as lowercase hex: how a session token reaches the
/// kernel (D-104).
fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// -- a clock the tests move ---------------------------------------------------

struct TestClock(AtomicI64);

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(T0)))
    }

    fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    fn ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.ms()
    }
}

// -- a stand-in kernel that knows phones ------------------------------------

#[derive(Clone)]
struct Phone {
    name: String,
    /// The code that claims it, while it is unclaimed.
    code: Option<String>,
    session_hash: Option<String>,
    removed: bool,
}

type Pushed = (Value, Option<Sender<()>>);

/// A kernel that answers reads, pairs and removes phones as D-104 says, and
/// streams the events a test pushes. A claim or a removal it accepts is
/// also streamed, as the kernel logs it.
struct Phones {
    requests: Mutex<Vec<HumanRequest>>,
    phones: Mutex<Vec<Phone>>,
    events: Mutex<Option<Sender<Pushed>>>,
    subscriptions: AtomicUsize,
    seq: AtomicU64,
    clock: Arc<TestClock>,
    /// Each `unpair_phone` received: the name, the reason, and the clock's
    /// time when it arrived.
    unpairs: Mutex<Vec<(String, String, i64)>>,
}

impl Phones {
    fn new(clock: Arc<TestClock>, phones: Vec<Phone>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            phones: Mutex::new(phones),
            events: Mutex::new(None),
            subscriptions: AtomicUsize::new(0),
            seq: AtomicU64::new(7),
            clock,
            unpairs: Mutex::new(Vec::new()),
        })
    }

    /// Two pairings waiting for their codes: `pixel` and `tablet`.
    fn waiting(clock: Arc<TestClock>) -> Arc<Self> {
        Self::new(
            clock,
            vec![
                Phone {
                    name: "pixel".into(),
                    code: Some("pixel-code".into()),
                    session_hash: None,
                    removed: false,
                },
                Phone {
                    name: "tablet".into(),
                    code: Some("tablet-code".into()),
                    session_hash: None,
                    removed: false,
                },
            ],
        )
    }

    fn subscriptions(&self) -> usize {
        self.subscriptions.load(Ordering::SeqCst)
    }

    fn sent(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn unpairs(&self) -> Vec<(String, String, i64)> {
        self.unpairs.lock().unwrap().clone()
    }

    fn event(&self, event_type: &str, payload: Value) -> Value {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        json!({
            "seq": seq, "id": format!("e{seq}"), "event_type": event_type,
            "goal": null, "payload": payload,
        })
    }

    /// Stream an event, without waiting for the server.
    fn emit(&self, event: Value) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send((event, None));
        }
    }

    /// Stream an event and wait until the server's handler has returned
    /// from it.
    fn push(&self, event_type: &str, payload: Value) -> Value {
        let event = self.event(event_type, payload);
        let (ack, acked) = channel();
        self.events
            .lock()
            .unwrap()
            .as_ref()
            .expect("subscribed")
            .send((event.clone(), Some(ack)))
            .unwrap();
        acked
            .recv_timeout(Duration::from_secs(10))
            .expect("the server took the event");
        event
    }

    fn status(&self) -> Value {
        json!({
            "goals": [{ "id": "g1", "pack": "notes", "description": "a note",
                        "status": "working", "detail": null }],
            "escalations": [{
                "id": "esc-1", "kind": "action", "goal": "g1", "pack": "notes", "role": "writer",
                "question": "May the writer publish?", "options": ["approve", "reject"],
                "tool": "t.publish", "arguments": {}, "class": 2, "events": []
            }],
            "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                        "budget_model_calls": 1, "budget_actions": 1 },
            "kill_switch": "stopped from the desk",
            "last_seq": 7,
            "phone_idle_days": IDLE_DAYS,
        })
    }
}

impl Kernel for Phones {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        let refused = |message: &str| {
            Ok(HumanResponse::Error {
                message: message.into(),
            })
        };
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::Phones => ok(Value::Array(
                self.phones
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        let mut v = json!({
                            "name": p.name, "paired_at": T0 - 100 * DAY,
                            "claimed": p.code.is_none(), "removed": p.removed,
                        });
                        if let (Some(h), false) = (&p.session_hash, p.removed) {
                            v["session_hash"] = json!(h);
                        }
                        v
                    })
                    .collect(),
            )),
            HumanRequest::ClaimPhone { code, session_hash } => {
                let name = {
                    let mut phones = self.phones.lock().unwrap();
                    let Some(p) = phones
                        .iter_mut()
                        .find(|p| !p.removed && p.code.as_deref() == Some(code.as_str()))
                    else {
                        return refused("no pairing waits for that code");
                    };
                    p.code = None;
                    p.session_hash = Some(session_hash.clone());
                    p.name.clone()
                };
                self.emit(self.event(
                    "phone.claimed",
                    json!({ "name": name, "session_hash": session_hash }),
                ));
                ok(json!({ "claimed": name }))
            }
            HumanRequest::UnpairPhone { name, reason } => {
                self.unpairs
                    .lock()
                    .unwrap()
                    .push((name.clone(), reason.clone(), self.clock.ms()));
                {
                    let mut phones = self.phones.lock().unwrap();
                    let Some(p) = phones.iter_mut().find(|p| !p.removed && p.name == name) else {
                        return refused("no phone of that name is paired");
                    };
                    p.removed = true;
                    p.session_hash = None;
                }
                self.emit(self.event("phone.unpaired", json!({ "name": name, "reason": reason })));
                ok(json!({ "removed": name }))
            }
            other => ok(json!({ "asked": format!("{other:?}") })),
        }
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
        let (tx, rx) = channel::<Pushed>();
        *self.events.lock().unwrap() = Some(tx);
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        for (e, ack) in rx {
            let go_on = on_event(e);
            if let Some(ack) = ack {
                let _ = ack.send(());
            }
            if !go_on {
                break;
            }
        }
        Ok(())
    }
}

// -- the server --------------------------------------------------------------

/// The network mode on the mesh's stand-in address, any free port, with
/// both host names and the test's clock.
fn network_options(clock: &Arc<TestClock>) -> Options {
    Options {
        network: Some(Network {
            listen: SocketAddr::new(IpAddr::V4(MESH), 0),
            hosts: HOSTS.iter().map(|h| (*h).to_owned()).collect(),
            clock: clock.clone() as Arc<dyn Clock>,
        }),
        ..Options::default()
    }
}

/// Start the network server and wait until it has subscribed.
fn network(kernel: &Arc<Phones>, clock: &Arc<TestClock>) -> Dashboard {
    let before = kernel.subscriptions();
    let d = Dashboard::start(kernel.clone(), network_options(clock)).unwrap();
    wait_for("the server to subscribe", || {
        kernel.subscriptions() > before
    });
    d
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn host(d: &Dashboard, name: &str) -> (&'static str, String) {
    ("Host", format!("{name}:{}", d.addr.port()))
}

/// Open the phone's link, as the phone's browser does, by the first name.
fn pair(d: &Dashboard, code: &str) -> Reply {
    get(d.addr, &format!("/?pair={code}"), &[host(d, HOSTS[0])])
}

/// Claim a pairing with its code: the session token the server gives.
fn claim(d: &Dashboard, code: &str) -> String {
    let r = pair(d, code);
    assert_eq!(r.status, 303, "{}", r.body);
    r.header("Location")
        .expect("a redirect")
        .strip_prefix("/#session=")
        .expect("to the session's fragment")
        .to_owned()
}

fn status(d: &Dashboard, token: &str) -> u16 {
    get(d.addr, "/api/status", &[bearer(token)]).status
}

fn post(d: &Dashboard, token: &str, path: &str, body: &str) -> Reply {
    send_body(
        d.addr,
        "POST",
        path,
        &[bearer(token), ("Content-Type", "application/json".into())],
        body,
    )
}

/// A page's open stream of changes, which a test can watch end.
struct Sse {
    c: TcpStream,
    seen: String,
}

impl Sse {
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

    fn until(&mut self, want: &str) {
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
    }

    /// Read until the server ends the stream: it closes the connection or,
    /// for a chunked response, sends the last chunk, which is where a
    /// browser's reader of the stream is done.
    fn ends(&mut self) {
        let mut buf = [0u8; 4096];
        loop {
            if self.seen.contains("Transfer-Encoding: chunked\r\n")
                && self.seen.ends_with("\r\n0\r\n\r\n")
            {
                return;
            }
            match self.c.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => self.seen.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(e) => panic!("the stream stayed open: {e}; seen {:?}", self.seen),
            }
        }
    }
}

/// The operations D-65 lists, which the server never sends (D-94, D-105):
/// every decision, and what prepares and signs one.
fn decides(r: &HumanRequest) -> bool {
    matches!(
        r,
        HumanRequest::Answer { .. }
            | HumanRequest::SetPolicy { .. }
            | HumanRequest::Undo { .. }
            | HumanRequest::LoadPack { .. }
            | HumanRequest::RemovePack { .. }
            | HumanRequest::ReleaseKillSwitch { .. }
            | HumanRequest::AcceptKnowledge { .. }
            | HumanRequest::RejectKnowledge { .. }
            | HumanRequest::RevertKnowledge { .. }
            | HumanRequest::EnrolDevice { .. }
            | HumanRequest::RevokeDevice { .. }
            | HumanRequest::ReopenRoot { .. }
            | HumanRequest::SetRootBudget { .. }
            | HumanRequest::PairPhone { .. }
            | HumanRequest::Prepare { .. }
            | HumanRequest::Signed { .. }
    )
}

// -- listening -----------------------------------------------------------------

/// Done when: "`byleave-dashboard --data DIR --listen ADDR:PORT --host NAME
/// [--host NAME...]` listens on `ADDR:PORT` and on no other address
/// (FR-ENC-4)."
#[test]
fn network_mode_listens_on_its_address_and_on_no_other() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    assert_eq!(
        d.addr.ip(),
        IpAddr::V4(MESH),
        "it listens on the mesh's address"
    );
    assert_eq!(
        get(d.addr, "/", &[]).status,
        200,
        "the page, on its address"
    );
    let other = SocketAddr::from((Ipv4Addr::LOCALHOST, d.addr.port()));
    assert!(
        TcpStream::connect_timeout(&other, Duration::from_secs(2)).is_err(),
        "something answered on {other}"
    );
}

/// Done when: "Without `--listen` the server behaves exactly as today." The
/// loopback mode's own criteria are `part1_exit_criteria.rs` to
/// `part3_exit_criteria.rs`, unchanged; this is the one thing part 4 adds to
/// it, `/api/me`.
#[test]
fn the_loopback_mode_says_it_decides() {
    let kernel = common::Stand::new();
    let (d, token) = common::started(kernel, Options::default());
    assert!(d.addr.ip().is_loopback());
    // Done when: "`GET /api/me` → ... `{ "decisions": true }` in loopback mode."
    let r = get(d.addr, "/api/me", &[bearer(&token)]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        serde_json::from_str::<Value>(&r.body).unwrap(),
        json!({ "decisions": true })
    );
}

// -- whose requests -----------------------------------------------------------

/// Done when: "In network mode, a request whose `Host` is neither
/// `ADDR:PORT` nor `NAME:PORT` for a given name is refused."
#[test]
fn network_mode_answers_only_its_address_and_its_names() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    let port = d.addr.port();
    for ok in [
        format!("{MESH}:{port}"),
        format!("desk.mesh:{port}"),
        format!("desk:{port}"),
    ] {
        let r = get(
            d.addr,
            "/api/status",
            &[bearer(&token), ("Host", ok.clone())],
        );
        assert_eq!(r.status, 200, "Host {ok}: {}", r.body);
    }
    for refused in [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("desk.mesh:{}", port.wrapping_add(1)),
        "desk.mesh".to_owned(),
        format!("evil.example:{port}"),
        format!("desk.mesh.evil.example:{port}"),
    ] {
        for path in ["/api/status", "/"] {
            let r = get(d.addr, path, &[bearer(&token), ("Host", refused.clone())]);
            assert_eq!(r.status, 403, "Host {refused} {path}: {}", r.body);
        }
        let r = get(d.addr, "/?pair=tablet-code", &[("Host", refused.clone())]);
        assert_eq!(r.status, 403, "pairing with Host {refused}: {}", r.body);
    }
    assert!(
        !kernel
            .sent()
            .iter()
            .any(|r| matches!(r, HumanRequest::ClaimPhone { code, .. } if code == "tablet-code")),
        "a refused host's pairing reached the kernel"
    );
}

/// Done when: "`Origin` and `Sec-Fetch-Site` are checked against the same,
/// as the loopback mode checks its own."
#[test]
fn network_mode_checks_origin_against_its_address_and_its_names() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    let port = d.addr.port();
    for name in [MESH.to_string(), "desk.mesh".into(), "desk".into()] {
        let r = get(
            d.addr,
            "/api/status",
            &[
                bearer(&token),
                ("Host", format!("{name}:{port}")),
                ("Origin", format!("http://{name}:{port}")),
            ],
        );
        assert_eq!(r.status, 200, "Origin {name}: {}", r.body);
    }
    for origin in [
        format!("http://127.0.0.1:{port}"),
        format!("http://desk.mesh:{}", port.wrapping_add(1)),
        "http://evil.example".to_owned(),
        "null".to_owned(),
    ] {
        let r = get(
            d.addr,
            "/api/status",
            &[bearer(&token), ("Origin", origin.clone())],
        );
        assert_eq!(r.status, 403, "Origin {origin}: {}", r.body);
    }
}

/// Done when: "`Origin` and `Sec-Fetch-Site` are checked against the same,
/// as the loopback mode checks its own."
#[test]
fn network_mode_refuses_what_the_browser_marks_as_another_site() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    for site in ["cross-site", "same-site"] {
        let r = get(
            d.addr,
            "/api/status",
            &[bearer(&token), ("Sec-Fetch-Site", site.into())],
        );
        assert_eq!(r.status, 403, "Sec-Fetch-Site {site}: {}", r.body);
    }
    let r = get(
        d.addr,
        "/api/status",
        &[bearer(&token), ("Sec-Fetch-Site", "same-origin".into())],
    );
    assert_eq!(r.status, 200, "{}", r.body);
}

// -- pairing -------------------------------------------------------------------

/// Done when: "`GET /?pair=CODE` with a code part 1 accepts: the server
/// sends `claim_phone` with the SHA-256 of a new session token S and answers
/// `303` to `/#session=S`."
#[test]
fn a_code_the_kernel_accepts_gives_the_phone_a_session() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let r = pair(&d, "pixel-code");
    assert_eq!(r.status, 303, "{}", r.body);
    let location = r.header("Location").expect("a redirect");
    let session = location
        .strip_prefix("/#session=")
        .unwrap_or_else(|| panic!("redirected to {location}"));
    assert!(!session.is_empty());
    assert_ne!(session, "pixel-code", "the session is a new token");
    let claims: Vec<HumanRequest> = kernel
        .sent()
        .into_iter()
        .filter(|r| matches!(r, HumanRequest::ClaimPhone { .. }))
        .collect();
    assert_eq!(
        claims,
        vec![HumanRequest::ClaimPhone {
            code: "pixel-code".into(),
            session_hash: sha256_hex(session),
        }]
    );
    // The phone uses it at once, as its page does on load.
    assert_eq!(status(&d, session), 200);
}

/// Done when: "With a code the kernel refuses: refused, no session." A code
/// never paired, and one already claimed.
#[test]
fn a_code_the_kernel_refuses_gives_no_session() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let first = claim(&d, "pixel-code");
    for code in ["no-such-code", "pixel-code"] {
        let r = pair(&d, code);
        assert_eq!(r.status, 403, "{code}: {}", r.body);
        assert_eq!(r.header("Location"), None, "{code}");
    }
    let claims = kernel
        .sent()
        .iter()
        .filter(|r| matches!(r, HumanRequest::ClaimPhone { .. }))
        .count();
    assert_eq!(claims, 3, "each code was put to the kernel");
    // The first phone keeps its session.
    assert_eq!(status(&d, &first), 200);
}

// -- sessions --------------------------------------------------------------------

/// Done when: "A request with a claimed phone's token (as `Authorization:
/// Bearer`) is served; with no token, an unknown one, or the desktop's
/// token: `401`."
#[test]
fn a_claimed_phone_s_token_is_served_and_no_other() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    assert_eq!(status(&d, &token), 200);
    let mut routes: Vec<&str> = common::ROUTES.to_vec();
    routes.push("/api/me");
    for route in routes {
        for auth in [
            vec![],
            vec![bearer("an-unknown-token")],
            vec![bearer(&token[..token.len() - 1])],
            // The session's hash is what the log holds; it is not a token.
            vec![bearer(&sha256_hex(&token))],
        ] {
            let r = send(d.addr, "GET", route, &auth);
            assert_eq!(r.status, 401, "{route} {auth:?}: {}", r.body);
        }
    }
}

/// Done when: "... or the desktop's token: `401`." And the parent's edge
/// case the other way: a desktop page sending a phone's token is refused.
#[test]
fn a_desktop_token_is_refused_by_the_network_server_and_a_phone_s_by_the_desktop() {
    let desk_kernel = common::Stand::new();
    let (desk, desk_token) = common::started(desk_kernel, Options::default());
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let phone_token = claim(&d, "pixel-code");
    assert_eq!(status(&d, &desk_token), 401);
    assert_eq!(
        get(desk.addr, "/api/status", &[bearer(&phone_token)]).status,
        401
    );
    assert_eq!(
        get(desk.addr, "/api/status", &[bearer(&desk_token)]).status,
        200
    );
}

/// Done when: "After the server restarts, a phone claimed before is still
/// served: sessions come from `phones` at start ..." A removed phone's old
/// token is not.
#[test]
fn a_phone_claimed_before_the_server_started_is_served() {
    let clock = TestClock::new();
    let kernel = Phones::new(
        clock.clone(),
        vec![
            Phone {
                name: "pixel".into(),
                code: None,
                session_hash: Some(sha256_hex("old-token")),
                removed: false,
            },
            Phone {
                name: "old".into(),
                code: None,
                session_hash: Some(sha256_hex("gone-token")),
                removed: true,
            },
        ],
    );
    let d = network(&kernel, &clock);
    assert_eq!(status(&d, "old-token"), 200);
    assert_eq!(status(&d, "gone-token"), 401);
}

/// Done when: "... and from the subscription after." A phone claimed while
/// the server runs, through another server or by hand, is served once its
/// `phone.claimed` arrives.
#[test]
fn a_phone_claimed_while_the_server_runs_is_served_from_the_subscription() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    assert_eq!(status(&d, "later-token"), 401);
    kernel.push(
        "phone.claimed",
        json!({ "name": "tablet", "session_hash": sha256_hex("later-token") }),
    );
    wait_for("the claimed phone to be served", || {
        status(&d, "later-token") == 200
    });
}

/// Done when: "After the server restarts, a phone claimed before is still
/// served." The same kernel, the server stopped and started again.
#[test]
fn a_phone_claimed_through_one_server_is_served_by_the_next() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let first = network(&kernel, &clock);
    let token = claim(&first, "pixel-code");
    drop(first);
    let next = network(&kernel, &clock);
    assert_eq!(status(&next, &token), 200);
}

/// Behavior: "One subscription per server, as today; the session set is
/// updated from it."
#[test]
fn network_mode_holds_one_subscription() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let pixel = claim(&d, "pixel-code");
    let tablet = claim(&d, "tablet-code");
    let mut streams = [Sse::open(d.addr, &pixel), Sse::open(d.addr, &tablet)];
    for s in &mut streams {
        s.until("event: connected");
    }
    let e = kernel.push("goal.submitted", json!({}));
    for s in &mut streams {
        s.until(e["id"].as_str().unwrap());
    }
    assert_eq!(
        kernel.subscriptions(),
        1,
        "one subscription for every phone"
    );
}

// -- what a phone may do ---------------------------------------------------------

/// Done when: "From a phone: `/api/status`, `/api/tree`, `/api/trace`,
/// `/api/search`, `/api/events`, `/api/reconnect` ... work as on the
/// desktop."
#[test]
fn a_phone_reads_as_the_desktop_does() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    for (path, sent) in [
        ("/api/status", HumanRequest::Status),
        (
            "/api/tree?goal=g1",
            HumanRequest::GoalTree { goal: "g1".into() },
        ),
        (
            "/api/trace?event=e1",
            HumanRequest::Trace { event: "e1".into() },
        ),
        (
            "/api/search?type=action.*",
            HumanRequest::SearchLog {
                event_type: Some("action.*".into()),
                goal: None,
                text: None,
                after_seq: None,
                before_seq: None,
                limit: None,
            },
        ),
    ] {
        let before = kernel.sent().len();
        let r = get(d.addr, path, &[bearer(&token)]);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(
            kernel.sent()[before..].contains(&sent),
            "{path} did not send {sent:?}"
        );
    }
    let r = send(d.addr, "POST", "/api/reconnect", &[bearer(&token)]);
    assert_eq!(r.status, 202, "{}", r.body);
    let mut s = Sse::open(d.addr, &token);
    s.until("event: connected");
    let e = kernel.push("goal.submitted", json!({}));
    s.until(e["id"].as_str().unwrap());
}

/// Done when: "From a phone: ... `/api/goals`, `/api/cancel` (any goal),
/// `/api/kill`, `/api/say` work as on the desktop; a goal entered is the
/// human's (FR-OWN-5)."
#[test]
fn a_phone_enters_and_cancels_goals_engages_the_switch_and_chats() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    for (path, body, sent) in [
        (
            "/api/goals",
            r#"{"description":"Write a note","pack":"notes"}"#,
            HumanRequest::SubmitGoal {
                description: "Write a note".into(),
                project: None,
                simulate: false,
                pack: Some("notes".into()),
            },
        ),
        (
            "/api/goals",
            r#"{"description":"The next chapter","under":"root-1"}"#,
            HumanRequest::FileGoal {
                under: "root-1".into(),
                description: "The next chapter".into(),
                project: None,
                simulate: false,
                pack: None,
            },
        ),
        // A goal entered on the desktop, not by this phone.
        (
            "/api/cancel",
            r#"{"goal":"g-from-the-desk","reason":"not needed"}"#,
            HumanRequest::CancelGoal {
                goal: "g-from-the-desk".into(),
                reason: "not needed".into(),
            },
        ),
        (
            "/api/kill",
            r#"{"reason":"stop everything"}"#,
            HumanRequest::EngageKillSwitch {
                reason: "stop everything".into(),
            },
        ),
        (
            "/api/say",
            r#"{"text":"How is the note going?"}"#,
            HumanRequest::Say {
                text: "How is the note going?".into(),
            },
        ),
    ] {
        let before = kernel.sent().len();
        let r = post(&d, &token, path, body);
        assert_eq!(r.status, 200, "{path} {body}: {}", r.body);
        assert!(
            kernel.sent()[before..].contains(&sent),
            "{path} did not send {sent:?}"
        );
    }
    // Refused as on the desktop: a body with anything more sends nothing.
    let before = kernel.sent().len();
    let r = post(
        &d,
        &token,
        "/api/goals",
        r#"{"description":"x","actor":"client"}"#,
    );
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(kernel.sent().len(), before);
}

/// Done when: "From a phone: `POST /api/handover` → `403`, nothing
/// launched, and the kernel receives no operation D-65 lists." Behavior:
/// "The network mode has **no** launcher ... the route refuses before
/// looking at it."
#[test]
fn a_phone_cannot_hand_over_a_decision() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    for body in [
        r#"{"escalation":"esc-1","answer":"approve"}"#,
        r#"{"release":true}"#,
        r#"{}"#,
    ] {
        let r = post(&d, &token, "/api/handover", body);
        assert_eq!(r.status, 403, "{body}: {}", r.body);
    }
    let sent = kernel.sent();
    assert!(
        !sent.iter().any(decides),
        "the network server sent a decision: {sent:?}"
    );
}

/// Done when: "`GET /api/me` → `{ "decisions": false, "phone": NAME }` in
/// network mode."
#[test]
fn api_me_tells_a_phone_it_does_not_decide() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let pixel = claim(&d, "pixel-code");
    let tablet = claim(&d, "tablet-code");
    for (token, name) in [(&pixel, "pixel"), (&tablet, "tablet")] {
        let r = get(d.addr, "/api/me", &[bearer(token)]);
        assert_eq!(r.status, 200, "{}", r.body);
        // #142 adds `enrolled` to a phone's `me`: what this line pins is
        // that the phone does not decide, and its name.
        let me: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(me["decisions"], json!(false), "{me}");
        assert_eq!(me["phone"], json!(name), "{me}");
    }
}

// -- removal -----------------------------------------------------------------------

/// Done when: "`phone.unpaired` for a phone (from part 3 or by hand) closes
/// that phone's open `/api/events` streams ..."
#[test]
fn unpairing_a_phone_closes_its_open_streams() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    let mut streams = [Sse::open(d.addr, &token), Sse::open(d.addr, &token)];
    for s in &mut streams {
        s.until("event: connected");
    }
    kernel.push(
        "phone.unpaired",
        json!({ "name": "pixel", "reason": "removed by hand" }),
    );
    for s in &mut streams {
        s.ends();
    }
}

/// Done when: "`phone.unpaired` for a phone ... closes *that* phone's open
/// `/api/events` streams": another phone's stream stays open and is served.
#[test]
fn unpairing_a_phone_leaves_other_phones_streams_open() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let pixel = claim(&d, "pixel-code");
    let tablet = claim(&d, "tablet-code");
    let mut gone = Sse::open(d.addr, &pixel);
    let mut kept = Sse::open(d.addr, &tablet);
    gone.until("event: connected");
    kept.until("event: connected");
    kernel.push(
        "phone.unpaired",
        json!({ "name": "pixel", "reason": "removed by hand" }),
    );
    gone.ends();
    let e = kernel.push("goal.submitted", json!({}));
    kept.until(e["id"].as_str().unwrap());
    assert_eq!(status(&d, &tablet), 200);
}

/// Done when: "`phone.unpaired` for a phone ... and its next request is
/// `401`."
#[test]
fn an_unpaired_phone_s_next_request_is_refused() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let token = claim(&d, "pixel-code");
    assert_eq!(status(&d, &token), 200);
    kernel.push(
        "phone.unpaired",
        json!({ "name": "pixel", "reason": "removed by hand" }),
    );
    wait_for("the removed phone to be refused", || {
        status(&d, &token) == 401
    });
    let r = get(d.addr, "/api/me", &[bearer(&token)]);
    assert_eq!(r.status, 401, "{}", r.body);
}

// -- idle expiry ------------------------------------------------------------------
//
// `[default]` on the issue: the server has no timer of its own (invariant
// 11). It looks for phones unused past `phone_idle_days`, which it reads from
// the kernel's status, when a request or an event from its subscription
// arrives, by the clock it was given.

/// The scenario of the idle tests: `pixel` and `tablet` claimed at `T0`,
/// `tablet` used a day later, and an event two days and a minute after
/// `T0`.
fn idle_scenario() -> (Arc<Phones>, Arc<TestClock>, Dashboard, String, String) {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let pixel = claim(&d, "pixel-code");
    let tablet = claim(&d, "tablet-code");
    clock.set(T0 + DAY);
    assert_eq!(status(&d, &tablet), 200);
    clock.set(T0 + IDLE_DAYS * DAY + MINUTE);
    kernel.push("goal.submitted", json!({}));
    wait_for("an idle phone to be removed", || {
        !kernel.unpairs().is_empty()
    });
    (kernel, clock, d, pixel, tablet)
}

/// Done when: "A phone unused for longer than the global `phone_idle_days`
/// is removed by the server with `unpair_phone { name, reason: "unused for
/// N days" }`. Tests drive the clock through an injectable time source
/// `[default]`."
#[test]
fn a_phone_unused_longer_than_phone_idle_days_is_removed() {
    let (kernel, _clock, d, pixel, _) = idle_scenario();
    let unpairs = kernel.unpairs();
    assert_eq!(
        unpairs[0],
        (
            "pixel".to_owned(),
            format!("unused for {IDLE_DAYS} days"),
            T0 + IDLE_DAYS * DAY + MINUTE
        )
    );
    // The kernel logged `phone.unpaired`: the phone is refused from now on.
    wait_for("the removed phone to be refused", || {
        status(&d, &pixel) == 401
    });
}

/// Done when: "A phone unused for longer than the global `phone_idle_days`
/// is removed": one used within them is not.
#[test]
fn a_phone_used_within_phone_idle_days_is_kept() {
    let (kernel, _clock, d, _, tablet) = idle_scenario();
    let names: Vec<String> = kernel.unpairs().into_iter().map(|u| u.0).collect();
    assert_eq!(names, vec!["pixel".to_owned()], "only the unused phone");
    assert_eq!(status(&d, &tablet), 200);
}

/// Done when: "unused for *longer than* the global `phone_idle_days`": at
/// exactly that long, the phone stays.
#[test]
fn a_phone_unused_for_exactly_phone_idle_days_is_kept() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let _pixel = claim(&d, "pixel-code");
    clock.set(T0 + IDLE_DAYS * DAY);
    kernel.push("goal.submitted", json!({}));
    std::thread::sleep(Duration::from_millis(300));
    assert!(kernel.unpairs().is_empty(), "{:?}", kernel.unpairs());
    clock.set(T0 + IDLE_DAYS * DAY + 1);
    kernel.push("goal.submitted", json!({}));
    wait_for("the phone to be removed a moment later", || {
        !kernel.unpairs().is_empty()
    });
}

/// Done when: "A phone unused for longer than the global `phone_idle_days`
/// is removed by the server": the phone's own request, past that time, is
/// not served, and removes it `[default]`.
#[test]
fn an_idle_phone_s_own_late_request_is_refused_and_removes_it() {
    let clock = TestClock::new();
    let kernel = Phones::waiting(clock.clone());
    let d = network(&kernel, &clock);
    let pixel = claim(&d, "pixel-code");
    clock.set(T0 + IDLE_DAYS * DAY + MINUTE);
    assert_eq!(status(&d, &pixel), 401);
    wait_for("the phone to be removed", || !kernel.unpairs().is_empty());
    let unpairs = kernel.unpairs();
    assert_eq!(unpairs[0].0, "pixel");
    assert_eq!(unpairs[0].1, format!("unused for {IDLE_DAYS} days"));
}

/// Behavior: "The last-use time of each session is kept in memory; a
/// restart starts it again `[default]`." A phone claimed a hundred days
/// before the server started is not removed at once, and is removed
/// `phone_idle_days` after the start.
#[test]
fn after_a_restart_a_phone_s_idle_time_counts_from_the_start() {
    let clock = TestClock::new();
    let kernel = Phones::new(
        clock.clone(),
        vec![Phone {
            name: "pixel".into(),
            code: None,
            session_hash: Some(sha256_hex("old-token")),
            removed: false,
        }],
    );
    let _d = network(&kernel, &clock);
    clock.set(T0 + DAY);
    kernel.push("goal.submitted", json!({}));
    std::thread::sleep(Duration::from_millis(300));
    assert!(kernel.unpairs().is_empty(), "{:?}", kernel.unpairs());
    clock.set(T0 + IDLE_DAYS * DAY + MINUTE);
    kernel.push("goal.submitted", json!({}));
    wait_for("the phone to be removed", || !kernel.unpairs().is_empty());
    let (name, reason, at) = kernel.unpairs()[0].clone();
    assert_eq!(name, "pixel");
    assert_eq!(reason, format!("unused for {IDLE_DAYS} days"));
    assert!(at > T0 + IDLE_DAYS * DAY, "removed at {at}, too early");
}
