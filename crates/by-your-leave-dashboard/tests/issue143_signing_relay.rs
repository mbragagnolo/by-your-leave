//! Functional tests for issue #143, part 4 of #139: the dashboard's side of
//! approvals on the phone. The network dashboard relays two signed steps
//! for a phone whose name is an enrolled, unrevoked device (D-124):
//! `POST /api/sign/prepare { request }` passes `HumanRequest::Prepare
//! { request, device }` to the kernel and answers what the kernel answers:
//! the statement's exact bytes, its challenge, its expiry and the kernel's
//! `view`; `POST /api/sign/send { challenge, signature }` passes
//! `HumanRequest::Signed` and answers the kernel's result. It carries, and
//! never decides. Written from the brief alone, before the build.
//!
//! They run the network dashboard in this process on `127.0.0.2` (standing
//! in for the mesh's address) on a stand-in kernel, as
//! `issue142_enrolment.rs` does, and the desktop's dashboard beside it for
//! the desktop's refusals. The stand-in lists three claimed phones:
//! `pixel`, whose device is enrolled; `tablet`, which has none; and
//! `nexus`, whose device is revoked. It answers a `prepare` with a fixed
//! statement and a `signed` with what a test sets.
//!
//! The surface the brief leaves open, settled as `[default]` on the issue:
//! - `request` is a human-channel request as its line carries it, tagged by
//!   `op` (`{ "op": "answer", "escalation": ..., "answer": ... }`).
//! - The relays answer the kernel's result with 200, and the kernel's
//!   refusal with 400 `{ "error": <the kernel's message> }`, as the
//!   server's other routes pass the kernel's answers on. A body that is not
//!   one JSON object with the route's fields is refused with 400, and
//!   nothing reaches the kernel.
//!
//! The same two routes against the real kernel, with a software key
//! enrolled as the phone's device, are in
//! `crates/by-your-leave/tests/issue143_phone_approvals.rs`; the view the
//! phone draws, from the statement and the prepare's `view`, in
//! `crates/by-your-leave-approval/tests/issue143_statement_view.rs`; the
//! app's screens in `android/` (`Issue143ApprovalsTest`, on an emulator).

mod common;

use by_your_leave_dashboard::{Dashboard, Kernel, Network, Options, SystemClock, may_send};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse, RootBudgets};
use common::{Reply, bearer, get, send_body};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// -- the phones -----------------------------------------------------------------

/// `pixel`'s session: its device is enrolled and not revoked.
const PIXEL_TOKEN: &str = "pixel-session-token";
/// `tablet`'s session: a paired phone with no device enrolled.
const TABLET_TOKEN: &str = "tablet-session-token";
/// `nexus`'s session: a paired phone whose device was revoked.
const NEXUS_TOKEN: &str = "nexus-session-token";

/// The mesh's address, as `127.0.0.2` stands in for it.
const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

/// An escalation's id, as the kernel's are (a UUID).
const ESCALATION: &str = "01937a4e-7c1d-7a2b-9c3d-4e5f60718293";

/// The statement the stand-in kernel prepares: its keys in the kernel's
/// order, not sorted; a JSON escape (`\u00e9`) beside the same letter
/// written raw (`é`); words outside ASCII. Anything that parses and writes
/// it again changes its bytes.
const STATEMENT: &str = r#"{"purpose":"prospero authority statement 1","operation":"answer","request":{"op":"answer","escalation":"01937a4e-7c1d-7a2b-9c3d-4e5f60718293","answer":"approve","note":null},"subject":{"event":"01937a4e-7c1d-7a2b-9c3d-4e5f60718293","hash":"9f2c","kind":"action","action":{"tool":"notes.publish","arguments":{"title":"Caf\u00e9 — “café”"},"class":2,"pack":"notes"}},"device":"pixel","key":"8bc61489","challenge":"chal-1","expires_ms":1796125776515,"log":{"seq":9,"hash":"h"}}"#;

/// The challenge the stand-in kernel gives with [`STATEMENT`].
const CHALLENGE: &str = "chal-1";

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What the stand-in kernel answers a `prepare` with: the statement, its
/// challenge, its expiry and the kernel's view, as `prepare` answers.
fn prepared() -> Value {
    json!({
        "statement": STATEMENT,
        "challenge": CHALLENGE,
        "expires_ms": 1_796_125_776_515_i64,
        "view": { "id": ESCALATION, "kind": "action", "tool": "notes.publish",
                  "arguments": { "title": "Café — “café”" }, "class": 2, "pack": "notes",
                  "options": ["approve", "reject"], "events": [] },
    })
}

// -- a stand-in kernel ------------------------------------------------------------

/// A kernel with three phones claimed, as `phones` gives them (D-104), and
/// the devices `devices` gives (D-64): `desktop` and `pixel` enrolled,
/// `nexus` revoked. It answers `prepare` with [`prepared`] and `signed`
/// with [`Signer::signed`], and records every request.
struct Signer {
    requests: Mutex<Vec<HumanRequest>>,
    phones: Vec<Value>,
    devices: Mutex<Vec<Value>>,
    signed: Mutex<HumanResponse>,
    subscribers: Mutex<Vec<Sender<Value>>>,
    subscriptions: AtomicUsize,
}

impl Signer {
    fn new() -> Arc<Self> {
        let phone = |name: &str, token: &str| {
            json!({ "name": name, "paired_at": 0, "claimed": true, "removed": false,
                    "session_hash": sha256_hex(token.as_bytes()) })
        };
        let device = |name: &str, revoked: Value| {
            json!({ "name": name, "key": sha256_hex(name.as_bytes()),
                    "enrolled": format!("e-{name}"), "revoked": revoked })
        };
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            phones: vec![
                phone("pixel", PIXEL_TOKEN),
                phone("tablet", TABLET_TOKEN),
                phone("nexus", NEXUS_TOKEN),
            ],
            devices: Mutex::new(vec![
                device("desktop", Value::Null),
                device("pixel", Value::Null),
                device("nexus", json!("e-nexus-revoked")),
            ]),
            signed: Mutex::new(HumanResponse::Ok {
                result: json!({ "answered": ESCALATION }),
            }),
            subscribers: Mutex::new(Vec::new()),
            subscriptions: AtomicUsize::new(0),
        })
    }

    fn sent(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// Every `prepare` and `signed` the kernel received.
    fn relayed(&self) -> Vec<HumanRequest> {
        self.sent()
            .into_iter()
            .filter(|r| {
                matches!(
                    r,
                    HumanRequest::Prepare { .. } | HumanRequest::Signed { .. }
                )
            })
            .collect()
    }

    fn subscriptions(&self) -> usize {
        self.subscriptions.load(Ordering::SeqCst)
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

impl Kernel for Signer {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::Phones => ok(Value::Array(self.phones.clone())),
            HumanRequest::Devices => ok(Value::Array(self.devices.lock().unwrap().clone())),
            HumanRequest::Prepare { .. } => ok(prepared()),
            HumanRequest::Signed { .. } => Ok(self.signed.lock().unwrap().clone()),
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

/// The network dashboard on the stand-in, and the desktop's beside it.
struct Servers {
    kernel: Arc<Signer>,
    _data: tempfile::TempDir,
    net: Dashboard,
    desk: Dashboard,
    desk_token: String,
}

impl Servers {
    fn start() -> Self {
        Self::on(Signer::new())
    }

    fn on(kernel: Arc<Signer>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let before = kernel.subscriptions();
        let net = network_server(&kernel, data.path());
        let desk = Dashboard::start(
            kernel.clone(),
            Options {
                data: Some(data.path().to_owned()),
                ..Options::default()
            },
        )
        .unwrap();
        wait_for("both servers to subscribe", || {
            kernel.subscriptions() >= before + 2
        });
        let desk_token = desktop_session(&desk);
        Self {
            kernel,
            _data: data,
            net,
            desk,
            desk_token,
        }
    }

    /// A phone's request to the network server, with its session.
    fn phone(&self, token: &str, path: &str, body: &str) -> Reply {
        send_body(
            self.net.addr,
            "POST",
            path,
            &[bearer(token), ("Content-Type", "application/json".into())],
            body,
        )
    }

    /// `token`'s phone asks to prepare `request`, given as its wire form.
    fn prepare(&self, token: &str, request: Value) -> Reply {
        self.phone(
            token,
            "/api/sign/prepare",
            &json!({ "request": request }).to_string(),
        )
    }

    /// `token`'s phone sends a signature for `challenge`.
    fn send(&self, token: &str, challenge: &str, signature: &str) -> Reply {
        self.phone(
            token,
            "/api/sign/send",
            &json!({ "challenge": challenge, "signature": signature }).to_string(),
        )
    }

    /// The desktop page's request to the desktop's server.
    fn desk_post(&self, path: &str, body: &str) -> Reply {
        send_body(
            self.desk.addr,
            "POST",
            path,
            &[
                bearer(&self.desk_token),
                ("Content-Type", "application/json".into()),
            ],
            body,
        )
    }
}

/// The network dashboard on the mesh's stand-in address.
fn network_server(kernel: &Arc<Signer>, data: &Path) -> Dashboard {
    Dashboard::start(
        kernel.clone(),
        Options {
            network: Some(Network {
                listen: SocketAddr::new(IpAddr::V4(MESH), 0),
                hosts: vec!["desk.mesh".into()],
                clock: Arc::new(SystemClock),
            }),
            data: Some(data.to_owned()),
            ..Options::default()
        },
    )
    .unwrap()
}

/// The desktop page's session, from the desktop server's link.
fn desktop_session(desk: &Dashboard) -> String {
    let path = desk
        .link
        .split_once(&desk.addr.to_string())
        .unwrap()
        .1
        .to_owned();
    let r = get(desk.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    r.header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn body_of(r: &Reply) -> Value {
    serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", r.status, r.body))
}

/// What a request is refused with.
fn error_of(r: &Reply) -> String {
    serde_json::from_str::<Value>(&r.body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The wire form of approving [`ESCALATION`].
fn approve() -> Value {
    json!({ "op": "answer", "escalation": ESCALATION, "answer": "approve" })
}

fn prepare_of(request: HumanRequest, device: &str) -> HumanRequest {
    HumanRequest::Prepare {
        request: Box::new(request),
        device: device.into(),
    }
}

// ---------------------------------------------------------------------------
// Done when, "Prepare": "`POST /api/sign/prepare { request }` from a phone
// whose name is an enrolled, unrevoked device answers what `HumanRequest::
// Prepare { request, device }` answers: the statement's exact bytes (as a
// string), its challenge, its expiry and the kernel's `view`."
// ---------------------------------------------------------------------------

#[test]
fn prepare_from_an_enrolled_phone_relays_prepare_for_its_device() {
    let s = Servers::start();
    let r = s.prepare(PIXEL_TOKEN, approve());
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        s.kernel.relayed(),
        vec![prepare_of(
            HumanRequest::Answer {
                escalation: ESCALATION.into(),
                answer: "approve".into(),
                note: None,
            },
            "pixel",
        )],
        "the kernel is asked to prepare the phone's request, for the phone's device"
    );
    assert_eq!(
        body_of(&r),
        prepared(),
        "the kernel's answer, as it gave it"
    );
}

#[test]
fn the_statement_is_answered_as_the_exact_string_the_kernel_prepared() {
    let s = Servers::start();
    let r = s.prepare(PIXEL_TOKEN, approve());
    assert_eq!(r.status, 200, "{}", r.body);
    let answer = body_of(&r);
    assert_eq!(
        answer["statement"].as_str(),
        Some(STATEMENT),
        "the statement is passed on as the kernel's string, byte for byte, never written again"
    );
    assert_eq!(answer["challenge"].as_str(), Some(CHALLENGE));
}

/// The phone draws the parts that decide nothing from the `view` the
/// prepare answered, and shows when the challenge expires: both are passed
/// on as the kernel gave them.
#[test]
fn the_expiry_and_the_kernels_view_are_answered_as_the_kernel_gave_them() {
    let s = Servers::start();
    let r = s.prepare(PIXEL_TOKEN, approve());
    assert_eq!(r.status, 200, "{}", r.body);
    let answer = body_of(&r);
    let kernel = prepared();
    assert_eq!(
        answer["expires_ms"], kernel["expires_ms"],
        "the expiry: {answer}"
    );
    assert_eq!(
        answer["view"], kernel["view"],
        "the kernel's view: {answer}"
    );
}

// ---------------------------------------------------------------------------
// Done when, "What may be prepared": "answering an escalation with any of its
// options, releasing the kill switch, revoking a device." Behavior, "What
// the server checks": "only that the caller is the phone, the phone is an
// enrolled device, and the request's kind is allowed."
// ---------------------------------------------------------------------------

#[test]
fn an_answer_with_any_option_is_relayed_as_the_phone_chose_it() {
    let s = Servers::start();
    // The server does not judge the option: the kernel does.
    for answer in ["reject", "stop", "continue", "an answer the role is given"] {
        let r = s.prepare(
            PIXEL_TOKEN,
            json!({ "op": "answer", "escalation": ESCALATION, "answer": answer }),
        );
        assert_eq!(r.status, 200, "{answer}: {}", r.body);
        assert_eq!(
            s.kernel.relayed().last(),
            Some(&prepare_of(
                HumanRequest::Answer {
                    escalation: ESCALATION.into(),
                    answer: answer.into(),
                    note: None,
                },
                "pixel",
            )),
            "{answer}"
        );
    }
}

#[test]
fn releasing_the_kill_switch_is_relayed() {
    let s = Servers::start();
    let r = s.prepare(
        PIXEL_TOKEN,
        json!({ "op": "release_kill_switch", "reason": "released from the phone" }),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        s.kernel.relayed(),
        vec![prepare_of(
            HumanRequest::ReleaseKillSwitch {
                reason: "released from the phone".into(),
            },
            "pixel",
        )]
    );
}

#[test]
fn revoking_a_device_is_relayed() {
    let s = Servers::start();
    let r = s.prepare(
        PIXEL_TOKEN,
        json!({ "op": "revoke_device", "name": "desktop", "reason": "lost" }),
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        s.kernel.relayed(),
        vec![prepare_of(
            HumanRequest::RevokeDevice {
                name: "desktop".into(),
                reason: "lost".into(),
            },
            "pixel",
        )]
    );
}

/// What the user sees, "Also there": ""Revoke a device" (a list from the
/// devices read)". The phone reads `GET /api/devices`, as the desktop does
/// ([default] on the issue): the kernel's `devices`, as it gives them.
#[test]
fn a_phone_reads_the_devices_it_may_revoke() {
    let s = Servers::start();
    let r = get(s.net.addr, "/api/devices", &[bearer(PIXEL_TOKEN)]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        body_of(&r),
        Value::Array(s.kernel.devices.lock().unwrap().clone())
    );
}

/// Done when: "Any other request → 403." Non-goals: "No policy, pack,
/// knowledge, undo or pairing operations from the phone."
#[test]
fn any_other_request_is_refused_403_and_nothing_is_prepared() {
    let s = Servers::start();
    let budgets = serde_json::to_value(RootBudgets {
        spend_micros: Some(1),
        ..RootBudgets::default()
    })
    .unwrap();
    for request in [
        json!({ "op": "set_policy", "key": "threshold", "value": 9 }),
        json!({ "op": "undo", "action": ESCALATION }),
        json!({ "op": "load_pack", "name": "notes" }),
        json!({ "op": "remove_pack", "name": "notes" }),
        json!({ "op": "accept_knowledge", "proposal": ESCALATION, "note": null }),
        json!({ "op": "reject_knowledge", "proposal": ESCALATION, "reason": "no" }),
        json!({ "op": "revert_knowledge", "skill": "s", "reason": "no" }),
        json!({ "op": "enrol_device", "name": "evil", "public_key": "00" }),
        json!({ "op": "pair_phone", "name": "evil", "code_hash": sha256_hex(b"c") }),
        json!({ "op": "open_root", "description": "r", "budgets": budgets }),
        json!({ "op": "reopen_root", "goal": "r", "budgets": budgets }),
        json!({ "op": "set_root_budget", "goal": "r", "key": "budget.actions", "value": 1 }),
        json!({ "op": "withdraw_approval", "action": ESCALATION, "reason": "no" }),
        json!({ "op": "engage_kill_switch", "reason": "r" }),
        json!({ "op": "submit_goal", "description": "x" }),
        json!({ "op": "status" }),
        json!({ "op": "prepare", "request": approve(), "device": "pixel" }),
        json!({ "op": "signed", "challenge": CHALLENGE, "signature": "00" }),
    ] {
        let r = s.prepare(PIXEL_TOKEN, request.clone());
        assert_eq!(r.status, 403, "{request}: {}", r.body);
    }
    assert_eq!(
        s.kernel.relayed(),
        vec![],
        "a refused request reaches the kernel neither prepared nor signed"
    );
}

/// Done when: "A phone with no enrolled device → 403."
#[test]
fn a_phone_with_no_enrolled_device_gets_403_on_prepare() {
    let s = Servers::start();
    let r = s.prepare(TABLET_TOKEN, approve());
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(s.kernel.relayed(), vec![]);
}

/// "only for a phone whose name is an enrolled, unrevoked device" (#139,
/// "Signing relay"): a phone whose device is revoked is one with none.
#[test]
fn a_phone_whose_device_is_revoked_gets_403_on_prepare() {
    let s = Servers::start();
    let r = s.prepare(NEXUS_TOKEN, approve());
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(s.kernel.relayed(), vec![]);
}

/// A device revoked after the phone's last request: the next prepare is
/// refused, from the kernel's devices as they are now.
#[test]
fn a_phone_whose_device_is_revoked_since_gets_403_on_its_next_prepare() {
    let s = Servers::start();
    assert_eq!(s.prepare(PIXEL_TOKEN, approve()).status, 200, "setup");
    for d in s.kernel.devices.lock().unwrap().iter_mut() {
        if d["name"] == json!("pixel") {
            d["revoked"] = json!("e-pixel-revoked");
        }
    }
    let r = s.prepare(PIXEL_TOKEN, approve());
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(s.kernel.relayed().len(), 1, "only the first was prepared");
}

/// Done when: "A desktop caller → 403." The desktop decides through
/// `byleave` (D-94), which prepares and signs itself.
#[test]
fn a_desktop_caller_gets_403_on_prepare_and_on_send() {
    let s = Servers::start();
    let r = s.desk_post(
        "/api/sign/prepare",
        &json!({ "request": approve() }).to_string(),
    );
    assert_eq!(r.status, 403, "prepare: {}", r.body);
    let r = s.desk_post(
        "/api/sign/send",
        &json!({ "challenge": CHALLENGE, "signature": "00" }).to_string(),
    );
    assert_eq!(r.status, 403, "send: {}", r.body);
    assert_eq!(s.kernel.relayed(), vec![]);
}

// ---------------------------------------------------------------------------
// Done when, "Send": "`POST /api/sign/send { challenge, signature }` relays
// `HumanRequest::Signed` and answers the kernel's result."
// ---------------------------------------------------------------------------

#[test]
fn send_relays_signed_and_answers_the_kernels_result() {
    let s = Servers::start();
    let signature = "0a1b2c3d".repeat(64);
    let r = s.send(PIXEL_TOKEN, CHALLENGE, &signature);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        s.kernel.relayed(),
        vec![HumanRequest::Signed {
            challenge: CHALLENGE.into(),
            signature: signature.clone(),
        }],
        "the signature is passed on as the phone sent it"
    );
    assert_eq!(body_of(&r), json!({ "answered": ESCALATION }));
}

/// Behavior, "Refusals": "An expired challenge → the kernel's refusal,
/// shown", and so for each refusal: the app shows what the kernel said.
#[test]
fn send_passes_the_kernels_refusal_on() {
    let s = Servers::start();
    for message in [
        "the challenge expired: prepare the operation again",
        "what was signed has changed since it was prepared: no escalation with that id is waiting",
        "device `pixel` was revoked",
    ] {
        *s.kernel.signed.lock().unwrap() = HumanResponse::Error {
            message: message.into(),
        };
        let r = s.send(PIXEL_TOKEN, CHALLENGE, "00");
        assert_eq!(r.status, 400, "{message}: {}", r.body);
        assert_eq!(error_of(&r), message, "the kernel's refusal, as it said it");
    }
}

/// "only for a phone whose name is an enrolled, unrevoked device" (#139,
/// "Signing relay"), for the second relay too.
#[test]
fn a_phone_with_no_enrolled_device_gets_403_on_send() {
    let s = Servers::start();
    for token in [TABLET_TOKEN, NEXUS_TOKEN] {
        let r = s.send(token, CHALLENGE, "00");
        assert_eq!(r.status, 403, "{token}: {}", r.body);
    }
    assert_eq!(s.kernel.relayed(), vec![]);
}

/// A phone that is not paired is refused before anything else, as on
/// every route of the network dashboard.
#[test]
fn a_caller_with_no_session_gets_401_on_both_relays() {
    let s = Servers::start();
    assert_eq!(s.prepare("not-a-session", approve()).status, 401);
    assert_eq!(s.send("not-a-session", CHALLENGE, "00").status, 401);
    assert_eq!(s.kernel.relayed(), vec![]);
}

// ---------------------------------------------------------------------------
// The bodies, at the boundary: what is not the route's object sends nothing.
// ---------------------------------------------------------------------------

#[test]
fn a_prepare_body_that_is_not_a_request_is_refused_400_and_sends_nothing() {
    let s = Servers::start();
    for body in [
        "not json".to_owned(),
        json!({}).to_string(),
        json!({ "request": "answer" }).to_string(),
        json!({ "request": { "escalation": ESCALATION, "answer": "approve" } }).to_string(),
        json!({ "request": { "op": "answer", "answer": "approve" } }).to_string(),
        json!({ "request": approve(), "device": "desktop" }).to_string(),
    ] {
        let r = s.phone(PIXEL_TOKEN, "/api/sign/prepare", &body);
        assert_eq!(r.status, 400, "{body}: {}", r.body);
    }
    assert_eq!(s.kernel.relayed(), vec![]);
}

#[test]
fn a_send_body_without_its_challenge_and_signature_is_refused_400_and_sends_nothing() {
    let s = Servers::start();
    for body in [
        "not json".to_owned(),
        json!({}).to_string(),
        json!({ "challenge": CHALLENGE }).to_string(),
        json!({ "signature": "00" }).to_string(),
        json!({ "challenge": CHALLENGE, "signature": 7 }).to_string(),
        json!({ "challenge": CHALLENGE, "signature": "00", "request": approve() }).to_string(),
    ] {
        let r = s.phone(PIXEL_TOKEN, "/api/sign/send", &body);
        assert_eq!(r.status, 400, "{body}: {}", r.body);
    }
    assert_eq!(s.kernel.relayed(), vec![]);
}

#[test]
fn the_relays_take_only_post() {
    let s = Servers::start();
    for path in ["/api/sign/prepare", "/api/sign/send"] {
        let r = get(s.net.addr, path, &[bearer(PIXEL_TOKEN)]);
        assert_eq!(r.status, 405, "GET {path}: {}", r.body);
    }
}

// ---------------------------------------------------------------------------
// "The server carries but never decides (D-124 amends D-94(3) and D-95(4)
// for signed operations only)." Non-goals: "The server never builds a
// statement, chooses an answer or holds a key. Do not add any decision route
// beyond these two relays."
// ---------------------------------------------------------------------------

/// What the server may send on a phone's behalf: its reads and the changes
/// that decide nothing (`may_send`), and the two relays, carrying only the
/// three kinds D-124 allows, for the phone's own device.
fn carried(r: &HumanRequest) -> bool {
    match r {
        HumanRequest::Prepare { request, device } => {
            device == "pixel"
                && matches!(
                    **request,
                    HumanRequest::Answer { .. }
                        | HumanRequest::ReleaseKillSwitch { .. }
                        | HumanRequest::RevokeDevice { .. }
                )
        }
        HumanRequest::Signed { .. } => true,
        other => may_send(other),
    }
}

#[test]
fn the_server_carries_signed_operations_and_sends_no_decision_of_its_own() {
    let s = Servers::start();
    // Every route, every method, from each phone and from the desktop,
    // with bodies that ask for decisions.
    let bodies = [
        json!({ "request": approve() }).to_string(),
        json!({ "request": { "op": "release_kill_switch", "reason": "r" } }).to_string(),
        json!({ "request": { "op": "set_policy", "key": "threshold", "value": 9 } }).to_string(),
        json!({ "challenge": CHALLENGE, "signature": "00" }).to_string(),
        json!({ "escalation": ESCALATION, "answer": "approve" }).to_string(),
        json!({ "release": true }).to_string(),
    ];
    let paths = [
        "/api/sign/prepare",
        "/api/sign/send",
        "/api/handover",
        "/api/kill",
        "/api/phone/key",
        "/api/devices",
        "/api/status",
    ];
    for token in [PIXEL_TOKEN, TABLET_TOKEN, NEXUS_TOKEN] {
        for path in paths {
            for body in &bodies {
                s.phone(token, path, body);
            }
        }
    }
    for path in paths {
        for body in &bodies {
            s.desk_post(path, body);
        }
    }
    let sent = s.kernel.sent();
    assert!(
        sent.iter()
            .any(|r| matches!(r, HumanRequest::Prepare { .. })),
        "setup: the phone's prepare reached the kernel: {sent:?}"
    );
    for r in &sent {
        assert!(
            carried(r),
            "the server sent the kernel {r:?}, which it may not send"
        );
    }
}

// ---------------------------------------------------------------------------
// What the user sees, "Pages on the phone": "an escalation card shows "Open
// in the app" in place of today's read-only note. It calls
// `window.ByleaveApp.openWaiting(id)`, which only opens the native screen
// for that id. In a browser the card stays read-only (FR-OWN-6)." What the
// pages draw is `verify-feature`'s to see, the card staying read-only in a
// browser among it (headless Edge); these check they carry it, as
// `part4_pairing_exit_criteria.rs` checks the Phones view. The app's side,
// the bridge opening the native screen, is `Issue143ApprovalsTest`'s.
// ---------------------------------------------------------------------------

fn pages(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("pages")
            .join(name),
    )
    .unwrap()
    .replace("\r\n", "\n")
}

#[test]
fn an_escalation_card_on_the_phone_opens_it_in_the_app() {
    let js = pages("app.js");
    assert!(
        js.contains("Open in the app"),
        "the card has no \"Open in the app\""
    );
    assert!(
        js.contains("ByleaveApp.openWaiting("),
        "the card does not call window.ByleaveApp.openWaiting(id)"
    );
}
