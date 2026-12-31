//! Stage C part 4, part 3 (#65): pairing a phone from the desktop dashboard
//! (D-104). The loopback server lists the kernel's phones, adds one by
//! handing `byleave pair-phone` a hash of a code it made, serves that code's
//! QR code for ten minutes, and removes a phone. These run the server
//! against a stand-in kernel and a stand-in for `byleave`, on every
//! platform; `127.0.0.2` stands in for the mesh's address where the network
//! server takes part. The Phones view of the pages is checked as
//! `part4_command_and_pages.rs` checks the pages: they ask the routes and
//! carry the words; what they draw is `verify-feature`'s.
//!
//! In a file of their own, not in `part4_exit_criteria.rs` as the brief's
//! build notes say: until the surface below exists this file does not
//! compile, and part 2's tests there must keep running meanwhile.
//!
//! The library's surface for this part, settled as `[default]` on the
//! issue: `Handover::PairPhone { name, code_hash }`, and two more
//! [`Options`]: `data`, the data folder the server reads
//! `dashboard-network.json` from, and `clock`, what tells the loopback
//! server a code's ten minutes are over (the system's clock when `None`).

mod common;

use by_your_leave_dashboard::{
    ByleaveLauncher, Clock, Dashboard, Handover, Kernel, Launcher, Network, Options,
};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::{Reply, Stream, bearer, get, send_body};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MINUTE: i64 = 60 * 1000;
/// When the tests' clock starts.
const T0: i64 = 1_800_000_000_000;
/// The network dashboard's link, as it writes it into the data folder.
const LINK: &str = "http://desk.mesh:8123";
/// The session token of `pixel`, the phone already claimed.
const PIXEL_TOKEN: &str = "pixel-session-token";
/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// SHA-256 of `text`, as lowercase hex: how a code reaches `byleave` and
/// the kernel (D-104).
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
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

// -- a stand-in for `byleave` -------------------------------------------------

/// Records each hand-over instead of starting `byleave`.
#[derive(Default)]
struct Recorder(Mutex<Vec<Handover>>);

impl Launcher for Recorder {
    fn launch(&self, handover: &Handover) -> Result<(), String> {
        self.0.lock().unwrap().push(handover.clone());
        Ok(())
    }
}

impl Recorder {
    fn started(&self) -> Vec<Handover> {
        self.0.lock().unwrap().clone()
    }
}

// -- a stand-in kernel with phones ----------------------------------------------

/// A kernel with three phones, as `phones` gives them (D-104): `pixel`
/// claimed, `tablet` paired and waiting for its code, `old` removed. It
/// removes a phone as `unpair_phone` does and streams `phone.unpaired` to
/// every server subscribed, so a desktop server and a network server can
/// share it.
struct Desk {
    requests: Mutex<Vec<HumanRequest>>,
    phones: Mutex<Vec<Value>>,
    subscribers: Mutex<Vec<Sender<Value>>>,
    subscriptions: AtomicUsize,
    seq: AtomicU64,
}

impl Desk {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            phones: Mutex::new(Self::phones_at_start()),
            subscribers: Mutex::new(Vec::new()),
            subscriptions: AtomicUsize::new(0),
            seq: AtomicU64::new(7),
        })
    }

    /// The kernel's `phones`, as it answers it at the start of each test.
    fn phones_at_start() -> Vec<Value> {
        vec![
            json!({ "name": "pixel", "paired_at": T0 - 3 * MINUTE, "claimed": true,
                    "removed": false, "session_hash": sha256_hex(PIXEL_TOKEN) }),
            json!({ "name": "tablet", "paired_at": T0 - 2 * MINUTE, "claimed": false,
                    "removed": false }),
            json!({ "name": "old", "paired_at": T0 - 9 * MINUTE, "claimed": true,
                    "removed": true }),
        ]
    }

    fn sent(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn subscriptions(&self) -> usize {
        self.subscriptions.load(Ordering::SeqCst)
    }

    /// Stream an event to every server subscribed.
    fn push(&self, event_type: &str, payload: Value) -> Value {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let event = json!({
            "seq": seq, "id": format!("e{seq}"), "event_type": event_type,
            "goal": null, "payload": payload,
        });
        self.subscribers
            .lock()
            .unwrap()
            .retain(|s| s.send(event.clone()).is_ok());
        event
    }

    fn status(&self) -> Value {
        json!({
            "goals": [],
            "escalations": [],
            "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                        "budget_model_calls": 1, "budget_actions": 1 },
            "kill_switch": null,
            "last_seq": 7,
            "phone_idle_days": 30,
        })
    }
}

impl Kernel for Desk {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::Phones => ok(Value::Array(self.phones.lock().unwrap().clone())),
            HumanRequest::UnpairPhone { name, reason } => {
                {
                    let mut phones = self.phones.lock().unwrap();
                    let Some(p) = phones
                        .iter_mut()
                        .find(|p| p["name"] == json!(name) && p["removed"] == json!(false))
                    else {
                        return Ok(HumanResponse::Error {
                            message: format!("no phone named `{name}` is paired"),
                        });
                    };
                    p["removed"] = json!(true);
                    p.as_object_mut().unwrap().remove("session_hash");
                }
                self.push("phone.unpaired", json!({ "name": name, "reason": reason }));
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
        let (tx, rx) = channel();
        self.subscribers.lock().unwrap().push(tx);
        self.subscriptions.fetch_add(1, Ordering::SeqCst);
        for e in rx {
            if !on_event(e) {
                break;
            }
        }
        Ok(())
    }
}

// -- the servers ----------------------------------------------------------------

/// A desktop server, its stand-in `byleave`, its data folder and its clock,
/// with the page's session.
struct Desktop {
    kernel: Arc<Desk>,
    byleave: Arc<Recorder>,
    clock: Arc<TestClock>,
    data: tempfile::TempDir,
    d: Dashboard,
    token: String,
}

impl Desktop {
    /// The desktop server with the network dashboard running: its link in
    /// the data folder.
    fn start() -> Self {
        let s = Self::without_network_dashboard();
        write_link(s.data.path());
        s
    }

    /// The desktop server with no `dashboard-network.json` in its data
    /// folder.
    fn without_network_dashboard() -> Self {
        Self::on(Desk::new())
    }

    fn on(kernel: Arc<Desk>) -> Self {
        let byleave = Arc::new(Recorder::default());
        let clock = TestClock::new();
        let data = tempfile::tempdir().unwrap();
        let before = kernel.subscriptions();
        let d = Dashboard::start(
            kernel.clone(),
            Options {
                launcher: Some(byleave.clone() as Arc<dyn Launcher>),
                data: Some(data.path().to_owned()),
                clock: Some(clock.clone() as Arc<dyn Clock>),
                ..Options::default()
            },
        )
        .unwrap();
        wait_for("the server to subscribe", || {
            kernel.subscriptions() > before
        });
        let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
        let r = get(d.addr, &path, &[]);
        assert_eq!(r.status, 303, "{}", r.body);
        let token = r
            .header("Location")
            .unwrap()
            .strip_prefix("/#session=")
            .unwrap()
            .to_owned();
        Self {
            kernel,
            byleave,
            clock,
            data,
            d,
            token,
        }
    }

    fn get(&self, path: &str) -> Reply {
        get(self.d.addr, path, &[bearer(&self.token)])
    }

    fn post(&self, path: &str, body: &str) -> Reply {
        send_body(
            self.d.addr,
            "POST",
            path,
            &[
                bearer(&self.token),
                ("Content-Type", "application/json".into()),
            ],
            body,
        )
    }

    /// "Add a phone" for `name`: the code the server answers with.
    fn add(&self, name: &str) -> String {
        let r = self.post("/api/phones/add", &json!({ "name": name }).to_string());
        assert_eq!(r.status, 202, "{}", r.body);
        let answer: Value = serde_json::from_str(&r.body).unwrap();
        answer["code"]
            .as_str()
            .unwrap_or_else(|| panic!("no code in {answer}"))
            .to_owned()
    }

    fn qr(&self, code: &str) -> Reply {
        self.get(&format!("/api/phones/qr?code={code}"))
    }
}

/// What the network dashboard writes when it starts listening (part 2).
fn write_link(data: &Path) {
    std::fs::write(
        data.join("dashboard-network.json"),
        json!({ "link": LINK }).to_string(),
    )
    .unwrap();
}

/// The network server on `kernel`, as part 2 builds it.
fn network(kernel: &Arc<Desk>) -> Dashboard {
    let before = kernel.subscriptions();
    let d = Dashboard::start(
        kernel.clone(),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".into()],
                clock: TestClock::new() as Arc<dyn Clock>,
            }),
            ..Options::default()
        },
    )
    .unwrap();
    wait_for("the network server to subscribe", || {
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

/// What a page's request is refused with.
fn error_of(r: &Reply) -> String {
    serde_json::from_str::<Value>(&r.body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Every request the kernel received, as text, to look for a secret in.
fn as_text(requests: &[HumanRequest]) -> String {
    format!("{requests:?}")
}

// -- the list ---------------------------------------------------------------------

/// Done when: "`GET /api/phones` on the desktop server returns the kernel's
/// `phones` without `session_hash`."
#[test]
fn api_phones_returns_the_kernel_s_phones_without_session_hash() {
    let s = Desktop::start();
    let r = s.get("/api/phones");
    assert_eq!(r.status, 200, "{}", r.body);
    let mut listed: Value = serde_json::from_str(&r.body).unwrap();
    // #142 adds each phone's `offer` and `enrolled`: what this line pins is
    // the kernel's phones, without the session's hash.
    for p in listed.as_array_mut().unwrap() {
        let p = p.as_object_mut().unwrap();
        p.remove("offer");
        p.remove("enrolled");
    }
    assert_eq!(
        listed,
        json!([
            { "name": "pixel", "paired_at": T0 - 3 * MINUTE, "claimed": true, "removed": false },
            { "name": "tablet", "paired_at": T0 - 2 * MINUTE, "claimed": false, "removed": false },
            { "name": "old", "paired_at": T0 - 9 * MINUTE, "claimed": true, "removed": true },
        ])
    );
    assert!(
        s.kernel.sent().contains(&HumanRequest::Phones),
        "the list is the kernel's `phones`"
    );
    assert!(
        !r.body.contains(&sha256_hex(PIXEL_TOKEN)),
        "a session's hash reached the page"
    );
}

// -- adding a phone -------------------------------------------------------------------

/// Done when: "`POST /api/phones/add { "name": N }` makes a code C, starts
/// the launcher with a hand-over for `byleave pair-phone N --code-hash
/// sha256(C) --window`, and answers `202 { "code": C, "link":
/// "<link>/?pair=C" }`, `<link>` read from `dashboard-network.json` in the
/// data folder."
#[test]
fn adding_a_phone_hands_its_code_s_hash_to_byleave_and_answers_the_code_and_the_link() {
    let s = Desktop::start();
    let r = s.post("/api/phones/add", r#"{"name":"pixel 9"}"#);
    assert_eq!(r.status, 202, "{}", r.body);
    let answer: Value = serde_json::from_str(&r.body).unwrap();
    let code = answer["code"].as_str().expect("a code").to_owned();
    assert!(!code.is_empty());
    assert_eq!(
        answer,
        json!({ "code": code, "link": format!("{LINK}/?pair={code}") })
    );
    assert_eq!(
        s.byleave.started(),
        vec![Handover::PairPhone {
            name: "pixel 9".into(),
            code_hash: sha256_hex(&code),
        }]
    );
}

/// Done when: "... `<link>` read from `dashboard-network.json` in the data
/// folder": the link the network dashboard wrote, whatever it is.
#[test]
fn the_phone_s_link_is_the_one_the_network_dashboard_wrote() {
    let s = Desktop::without_network_dashboard();
    std::fs::write(
        s.data.path().join("dashboard-network.json"),
        json!({ "link": "http://phone-gate:9000" }).to_string(),
    )
    .unwrap();
    let r = s.post("/api/phones/add", r#"{"name":"pixel 9"}"#);
    assert_eq!(r.status, 202, "{}", r.body);
    let answer: Value = serde_json::from_str(&r.body).unwrap();
    let code = answer["code"].as_str().expect("a code");
    assert_eq!(
        answer["link"],
        json!(format!("http://phone-gate:9000/?pair={code}"))
    );
}

/// Done when: "With no `dashboard-network.json`, `POST /api/phones/add` →
/// refused ("the network dashboard is not running"), nothing launched."
#[test]
fn without_the_network_dashboard_adding_a_phone_is_refused_and_launches_nothing() {
    let s = Desktop::without_network_dashboard();
    let r = s.post("/api/phones/add", r#"{"name":"pixel 9"}"#);
    assert!(
        r.status >= 400 && r.status != 404,
        "not refused by a route that exists: {} {}",
        r.status,
        r.body
    );
    assert!(
        error_of(&r).contains("the network dashboard is not running"),
        "{}",
        r.body
    );
    assert_eq!(s.byleave.started(), vec![]);
}

/// Behavior: "The code is made by the server, never by the page": each
/// phone added gets a code of its own.
#[test]
fn each_phone_added_gets_a_new_code() {
    let s = Desktop::start();
    let first = s.add("pixel 9");
    let second = s.add("work phone");
    assert_ne!(first, second);
    assert_eq!(
        s.byleave.started(),
        vec![
            Handover::PairPhone {
                name: "pixel 9".into(),
                code_hash: sha256_hex(&first),
            },
            Handover::PairPhone {
                name: "work phone".into(),
                code_hash: sha256_hex(&second),
            },
        ]
    );
}

/// Behavior: "The code is made by the server, never by the page": a code
/// the page sends is refused, as any field a request does not have, and
/// nothing is launched.
#[test]
fn a_code_sent_by_the_page_is_refused() {
    let s = Desktop::start();
    let r = s.post(
        "/api/phones/add",
        r#"{"name":"pixel 9","code":"the-page-s-code"}"#,
    );
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(s.byleave.started(), vec![]);
    // And the route exists: without that field, the same name is added.
    s.add("pixel 9");
}

/// Behavior: "... the page gets it only in the `202` answer to its own
/// request": not in the list, the status, or the stream that brings
/// `phone.paired`.
#[test]
fn the_code_reaches_the_page_only_in_the_answer_to_its_request() {
    let s = Desktop::start();
    let mut stream = Stream::open(s.d.addr, &s.token);
    stream.until("event: connected");
    let code = s.add("pixel 9");
    // `byleave` signs, and the kernel logs the pairing.
    let paired = s.kernel.push(
        "phone.paired",
        json!({ "name": "pixel 9", "code_hash": sha256_hex(&code),
                "claim_by_ms": T0 + 10 * MINUTE }),
    );
    let seen = stream.until(paired["id"].as_str().unwrap());
    assert!(!seen.contains(&code), "the code was on the stream");
    for path in ["/api/phones", "/api/status"] {
        let r = s.get(path);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(!r.body.contains(&code), "the code was in {path}");
    }
}

/// Behavior: "The server keeps the codes it made ... it never sends one to
/// the kernel (only its hash goes, through `byleave`)." Non-goal: "do not
/// send `pair_phone` from it".
#[test]
fn the_code_never_reaches_the_kernel_and_the_server_sends_no_pairing() {
    let s = Desktop::start();
    let code = s.add("pixel 9");
    assert_eq!(s.qr(&code).status, 200);
    assert_eq!(s.get("/api/phones").status, 200);
    let sent = s.kernel.sent();
    assert!(
        !as_text(&sent).contains(&code),
        "the code reached the kernel: {sent:?}"
    );
    assert!(
        !sent.iter().any(|r| matches!(
            r,
            HumanRequest::PairPhone { .. }
                | HumanRequest::Prepare { .. }
                | HumanRequest::Signed { .. }
        )),
        "the server paired or signed: {sent:?}"
    );
}

/// Behavior: "The name is checked as part 1 checks it before anything is
/// launched." Part 1 takes a name of 1 to 40 characters, not blank.
#[test]
fn a_name_part_1_refuses_is_refused_before_anything_is_launched() {
    let s = Desktop::start();
    for name in [String::new(), "   ".into(), "x".repeat(41)] {
        let r = s.post("/api/phones/add", &json!({ "name": name }).to_string());
        assert_eq!(r.status, 400, "{name:?}: {}", r.body);
    }
    assert_eq!(s.byleave.started(), vec![]);
    // Forty characters is a name.
    s.add(&"é".repeat(40));
    assert_eq!(s.byleave.started().len(), 1);
}

/// Behavior: "The name is checked as part 1 checks it before anything is
/// launched." Part 1 also refuses the name of a phone paired and not
/// removed `[default]`: the server reads `phones` for it. A removed phone's
/// name can be paired again.
#[test]
fn the_name_of_a_phone_paired_and_not_removed_is_refused_before_anything_is_launched() {
    let s = Desktop::start();
    for name in ["pixel", "tablet"] {
        let r = s.post("/api/phones/add", &json!({ "name": name }).to_string());
        assert!(
            (400..500).contains(&r.status) && r.status != 404,
            "{name}: {} {}",
            r.status,
            r.body
        );
    }
    assert_eq!(s.byleave.started(), vec![]);
    s.add("old");
    assert_eq!(s.byleave.started().len(), 1);
}

/// Done when: "`ByleaveLauncher::args` for the new hand-over is exactly
/// `pair-phone --data DIR NAME --code-hash HEX --window`, each its own
/// argument, as for `answer`."
#[test]
fn byleave_launcher_args_for_pair_phone_are_each_their_own() {
    let launcher = ByleaveLauncher {
        exe: PathBuf::from("byleave"),
        data: PathBuf::from("C:/the data folder"),
    };
    let hash = sha256_hex("a code");
    let args = launcher.args(&Handover::PairPhone {
        name: "pixel 9; del *".into(),
        code_hash: hash.clone(),
    });
    let want: Vec<OsString> = [
        "pair-phone",
        "--data",
        "C:/the data folder",
        "pixel 9; del *",
        "--code-hash",
        &hash,
        "--window",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    assert_eq!(args, want);
}

// -- the QR code -------------------------------------------------------------------

/// Done when: "`GET /api/phones/qr?code=C` returns an SVG QR code of that
/// link, for a code this server made in the last 10 minutes." The code is
/// read back as a phone's camera reads it.
#[test]
fn the_qr_route_gives_an_svg_qr_code_of_the_phone_s_link() {
    let s = Desktop::start();
    let code = s.add("pixel 9");
    let r = s.qr(&code);
    assert_eq!(r.status, 200, "{}", r.body);
    let kind = r.header("Content-Type").unwrap_or_default();
    assert!(kind.starts_with("image/svg+xml"), "Content-Type {kind}");
    assert_eq!(
        read_qr(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)),
        format!("{LINK}/?pair={code}")
    );
}

/// Done when: "... for any other code, `404`." A code never made, a code's
/// hash, a code cut short, none at all; the code made is served.
#[test]
fn the_qr_route_is_404_for_a_code_this_server_did_not_make() {
    let s = Desktop::start();
    let code = s.add("pixel 9");
    assert_eq!(s.qr(&code).status, 200, "the code made is served");
    for other in [
        "never-made".to_owned(),
        sha256_hex(&code),
        code[..code.len() - 1].to_owned(),
        String::new(),
    ] {
        let r = s.qr(&other);
        assert_eq!(r.status, 404, "{other:?}: {}", r.body);
    }
    let r = s.get("/api/phones/qr");
    assert_eq!(r.status, 404, "no code: {}", r.body);
}

/// Done when: "... for a code this server made in the last 10 minutes".
/// Behavior: "The server keeps the codes it made for 10 minutes", and an
/// unsigned pairing's "code expires unused".
#[test]
fn a_code_made_more_than_10_minutes_ago_has_no_qr_code() {
    let s = Desktop::start();
    let code = s.add("pixel 9");
    s.clock.set(T0 + 10 * MINUTE - 1);
    assert_eq!(s.qr(&code).status, 200, "within the ten minutes");
    s.clock.set(T0 + 10 * MINUTE + 1);
    assert_eq!(s.qr(&code).status, 404, "after the ten minutes");
}

/// Done when: "... for a code *this server* made": another desktop server's
/// code is not this one's.
#[test]
fn another_server_s_code_has_no_qr_code_here() {
    let first = Desktop::start();
    let second = Desktop::start();
    let code = first.add("pixel 9");
    assert_eq!(first.qr(&code).status, 200);
    assert_eq!(second.qr(&code).status, 404);
}

// -- removing a phone -------------------------------------------------------------

/// Done when: "`POST /api/phones/remove { "name": N }` sends `unpair_phone
/// { name: N, reason: "removed from the dashboard" }`."
#[test]
fn removing_a_phone_sends_unpair_phone_removed_from_the_dashboard() {
    let s = Desktop::start();
    let r = s.post("/api/phones/remove", r#"{"name":"pixel"}"#);
    assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    let unpairs: Vec<HumanRequest> = s
        .kernel
        .sent()
        .into_iter()
        .filter(|r| matches!(r, HumanRequest::UnpairPhone { .. }))
        .collect();
    assert_eq!(
        unpairs,
        vec![HumanRequest::UnpairPhone {
            name: "pixel".into(),
            reason: "removed from the dashboard".into(),
        }]
    );
    assert_eq!(s.byleave.started(), vec![], "a removal is not signed");
}

/// Done when: "... the phone's next request to the network server is `401`
/// (part 2)." The desktop server and the network server on one kernel.
#[test]
fn a_phone_removed_from_the_desktop_is_refused_by_the_network_server() {
    let kernel = Desk::new();
    let phone_side = network(&kernel);
    let phone_status = || get(phone_side.addr, "/api/status", &[bearer(PIXEL_TOKEN)]).status;
    assert_eq!(phone_status(), 200, "the phone is served before");
    let s = Desktop::on(kernel.clone());
    write_link(s.data.path());
    let r = s.post("/api/phones/remove", r#"{"name":"pixel"}"#);
    assert!((200..300).contains(&r.status), "{} {}", r.status, r.body);
    wait_for("the removed phone to be refused", || phone_status() == 401);
}

// -- loopback only ------------------------------------------------------------------

/// Done when: "These routes exist only in loopback mode; in network mode
/// they are `404`." Asked by a phone the network server serves; nothing
/// reaches the kernel for them.
#[test]
fn the_phone_routes_are_404_in_network_mode() {
    let kernel = Desk::new();
    let d = network(&kernel);
    assert_eq!(
        get(d.addr, "/api/status", &[bearer(PIXEL_TOKEN)]).status,
        200,
        "the phone is served"
    );
    let before = kernel.sent().len();
    for (method, path, body) in [
        ("GET", "/api/phones", ""),
        ("POST", "/api/phones/add", r#"{"name":"pixel 9"}"#),
        ("GET", "/api/phones/qr?code=anything", ""),
        ("POST", "/api/phones/remove", r#"{"name":"pixel"}"#),
    ] {
        let r = send_body(
            d.addr,
            method,
            path,
            &[
                bearer(PIXEL_TOKEN),
                ("Content-Type", "application/json".into()),
            ],
            body,
        );
        assert_eq!(r.status, 404, "{method} {path}: {}", r.body);
    }
    let sent = kernel.sent()[before..].to_vec();
    assert!(
        !sent.iter().any(|r| matches!(
            r,
            HumanRequest::Phones
                | HumanRequest::UnpairPhone { .. }
                | HumanRequest::PairPhone { .. }
        )),
        "a phone route reached the kernel: {sent:?}"
    );
}

// -- the pages ------------------------------------------------------------------------
//
// What the Phones view draws, and how it feels, is `verify-feature`'s to see
// in a browser; these check the pages ask the routes and carry the words, as
// `part4_command_and_pages.rs` does for part 2.

fn pages(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pages")
            .join(name),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

/// Whether `js` names `route` as a string of its own, in any of the
/// script's quotes.
fn names_route(js: &str, route: &str) -> bool {
    ['\'', '"', '`']
        .iter()
        .any(|q| js.contains(&format!("{route}{q}")))
}

/// What the user sees: ""Phones" in the desktop dashboard's navigation."
#[test]
fn the_navigation_has_phones() {
    let html = pages("index.html");
    let nav = html
        .split_once("<nav")
        .and_then(|(_, rest)| rest.split_once("</nav>"))
        .map(|(nav, _)| nav)
        .expect("a <nav>");
    assert!(nav.contains("Phones"), "no Phones in {nav}");
}

/// Done when: "The page's "Phones" view lists the phones".
#[test]
fn the_phones_view_reads_the_list() {
    let js = pages("app.js");
    assert!(
        names_route(&js, "/api/phones"),
        "the pages do not read /api/phones"
    );
}

/// Done when: ""Add a phone" asks a name, posts it, and shows the QR code
/// and the link once `phone.paired` for that name arrives on its stream".
/// What the user sees: "... the page shows a QR code and the link, "valid
/// for 10 minutes"."
#[test]
fn the_phones_view_adds_a_phone_and_shows_its_qr_code_once_paired() {
    let js = pages("app.js");
    assert!(js.contains("Add a phone"));
    assert!(
        names_route(&js, "/api/phones/add"),
        "the pages do not post /api/phones/add"
    );
    assert!(
        js.contains("/api/phones/qr?code="),
        "the pages do not show the QR code"
    );
    assert!(
        js.contains("phone.paired"),
        "the pages do not wait for phone.paired"
    );
    assert!(js.contains("valid for 10 minutes"));
}

/// Done when: ""Remove" removes one."
#[test]
fn the_phones_view_removes_a_phone() {
    let js = pages("app.js");
    assert!(
        names_route(&js, "/api/phones/remove"),
        "the pages do not post /api/phones/remove"
    );
}

// -- reading a QR code drawn as SVG ---------------------------------------------
//
// The test reads the QR code the way a phone's camera does: the SVG is drawn
// as a grey image and `rqrr` finds and decodes the code in it. The drawing
// knows what an SVG QR code is made of: `<rect>`s and `<path>`s of straight
// lines (`M`, `L`, `H`, `V`, `Z` and their relative forms), filled dark
// unless their `fill` is white or `none`.

/// What the QR code in `svg` reads as.
fn read_qr(svg: &str) -> Result<String, String> {
    let (min_x, min_y, width, height) = view_box(svg)?;
    // Enough pixels a module for the reader, and a white margin around the
    // drawing in case it has no quiet zone of its own.
    let scale = (800.0 / width.max(height)).max(1.0);
    let margin = 40usize;
    let w = (width * scale).ceil() as usize + 2 * margin;
    let h = (height * scale).ceil() as usize + 2 * margin;
    let mut pixels = vec![255u8; w * h];
    for tag in svg_tags(svg) {
        let fill = svg_fill(tag);
        if fill == Fill::None {
            continue;
        }
        let shade = if fill == Fill::Light { 255 } else { 0 };
        let polygons = if tag.starts_with("<rect") {
            let n = |name| svg_attr(tag, name).and_then(|v| v.parse::<f64>().ok());
            let (x, y) = (n("x").unwrap_or(0.0), n("y").unwrap_or(0.0));
            let (rw, rh) = (n("width").unwrap_or(0.0), n("height").unwrap_or(0.0));
            vec![vec![(x, y), (x + rw, y), (x + rw, y + rh), (x, y + rh)]]
        } else if tag.starts_with("<path") {
            path_polygons(svg_attr(tag, "d").unwrap_or_default())?
        } else {
            continue;
        };
        for polygon in polygons {
            let xs = polygon.iter().map(|p| p.0);
            let ys = polygon.iter().map(|p| p.1);
            let to_px = |u: f64, min: f64| ((u - min) * scale) + margin as f64;
            let x0 = to_px(xs.clone().fold(f64::INFINITY, f64::min), min_x)
                .floor()
                .max(0.0) as usize;
            let x1 = (to_px(xs.fold(f64::NEG_INFINITY, f64::max), min_x).ceil() as usize).min(w);
            let y0 = to_px(ys.clone().fold(f64::INFINITY, f64::min), min_y)
                .floor()
                .max(0.0) as usize;
            let y1 = (to_px(ys.fold(f64::NEG_INFINITY, f64::max), min_y).ceil() as usize).min(h);
            for py in y0..y1 {
                for px in x0..x1 {
                    let ux = (px as f64 + 0.5 - margin as f64) / scale + min_x;
                    let uy = (py as f64 + 0.5 - margin as f64) / scale + min_y;
                    if inside(&polygon, ux, uy) {
                        pixels[py * w + px] = shade;
                    }
                }
            }
        }
    }
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| pixels[y * w + x]);
    let grids = image.detect_grids();
    let grid = match grids.as_slice() {
        [one] => one,
        other => return Err(format!("{} QR codes in the drawing, not one", other.len())),
    };
    grid.decode()
        .map(|(_, text)| text)
        .map_err(|e| format!("the QR code does not read: {e:?}"))
}

#[derive(PartialEq)]
enum Fill {
    Dark,
    Light,
    None,
}

/// The `<svg>`'s drawing area: its `viewBox`, or its width and height.
fn view_box(svg: &str) -> Result<(f64, f64, f64, f64), String> {
    let tag = svg_tags(svg)
        .find(|t| t.starts_with("<svg"))
        .ok_or("no <svg> element")?;
    if let Some(vb) = svg_attr(tag, "viewBox") {
        let n: Vec<f64> = vb
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        if let [x, y, w, h] = n[..] {
            return Ok((x, y, w, h));
        }
    }
    let n = |name| svg_attr(tag, name).and_then(|v| v.trim_end_matches("px").parse::<f64>().ok());
    match (n("width"), n("height")) {
        (Some(w), Some(h)) => Ok((0.0, 0.0, w, h)),
        _ => Err(format!("no size in {tag}")),
    }
}

/// Every start tag in `svg`, from `<` to `>`.
fn svg_tags(svg: &str) -> impl Iterator<Item = &str> {
    svg.match_indices('<').filter_map(move |(at, _)| {
        let end = svg[at..].find('>')?;
        let tag = &svg[at..=at + end];
        let named = tag[1..].starts_with(|c: char| c.is_ascii_alphabetic());
        named.then_some(tag)
    })
}

fn svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['"', '\''] {
        for space in [' ', '\n', '\t', '\r'] {
            let key = format!("{space}{name}={quote}");
            if let Some(at) = tag.find(&key) {
                let rest = &tag[at + key.len()..];
                return rest.find(quote).map(|end| &rest[..end]);
            }
        }
    }
    None
}

fn svg_fill(tag: &str) -> Fill {
    let style_fill = svg_attr(tag, "style").and_then(|s| {
        s.split(';')
            .find_map(|d| d.trim().strip_prefix("fill:").map(str::trim))
    });
    let fill = style_fill
        .or_else(|| svg_attr(tag, "fill"))
        .unwrap_or("#000")
        .to_ascii_lowercase()
        .replace(' ', "");
    match fill.as_str() {
        "none" | "transparent" => Fill::None,
        "#fff" | "#ffffff" | "white" | "rgb(255,255,255)" | "#ffff" | "#ffffffff" => Fill::Light,
        _ => Fill::Dark,
    }
}

/// The closed shapes of a path of straight lines.
fn path_polygons(d: &str) -> Result<Vec<Vec<(f64, f64)>>, String> {
    // Commands and numbers, in order.
    enum Token {
        Command(char),
        Number(f64),
    }
    let mut tokens = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            tokens.push(Token::Command(c));
            i += 1;
        } else if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let start = i;
            i += 1;
            let mut dot = c == '.';
            while i < b.len() {
                let c = b[i] as char;
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !dot {
                    dot = true;
                    i += 1;
                } else if (c == 'e' || c == 'E')
                    && b.get(i + 1)
                        .is_some_and(|n| n.is_ascii_digit() || *n == b'-' || *n == b'+')
                {
                    i += 2;
                } else {
                    break;
                }
            }
            let n = d[start..i]
                .parse()
                .map_err(|_| format!("a path's number: {:?}", &d[start..i]))?;
            tokens.push(Token::Number(n));
        } else {
            i += 1;
        }
    }
    let mut polygons = Vec::new();
    let mut current: Vec<(f64, f64)> = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    let mut command = 'M';
    let mut numbers = tokens.into_iter().peekable();
    let close = |current: &mut Vec<(f64, f64)>, polygons: &mut Vec<Vec<(f64, f64)>>| {
        if current.len() >= 3 {
            polygons.push(std::mem::take(current));
        } else {
            current.clear();
        }
    };
    while let Some(token) = numbers.next() {
        let first = match token {
            Token::Command(c) => {
                command = c;
                if c == 'z' || c == 'Z' {
                    close(&mut current, &mut polygons);
                    (x, y) = start;
                    continue;
                }
                match numbers.next() {
                    Some(Token::Number(n)) => n,
                    _ => return Err(format!("a path's `{c}` without its numbers")),
                }
            }
            Token::Number(n) => n,
        };
        let mut second = || match numbers.next() {
            Some(Token::Number(n)) => Ok(n),
            _ => Err(format!("a path's `{command}` without its second number")),
        };
        match command {
            'M' | 'm' => {
                let n2 = second()?;
                close(&mut current, &mut polygons);
                if command == 'M' {
                    (x, y) = (first, n2);
                    command = 'L';
                } else {
                    (x, y) = (x + first, y + n2);
                    command = 'l';
                }
                start = (x, y);
                current.push((x, y));
                continue;
            }
            'L' => (x, y) = (first, second()?),
            'l' => (x, y) = (x + first, y + second()?),
            'H' => x = first,
            'h' => x += first,
            'V' => y = first,
            'v' => y += first,
            other => return Err(format!("a path's `{other}`: not a straight line")),
        }
        current.push((x, y));
    }
    close(&mut current, &mut polygons);
    Ok(polygons)
}

/// Whether `(x, y)` is inside `polygon` (even-odd).
fn inside(polygon: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut odd = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            odd = !odd;
        }
        j = i;
    }
    odd
}
