//! Functional tests for issue #143, part 4 of #139, against the real kernel
//! and the real network dashboard (`byleave-dashboard --listen`): a phone
//! whose key is enrolled as a device prepares a decision through `POST
//! /api/sign/prepare`, signs the statement it gets back, and sends the
//! signature through `POST /api/sign/send`; the kernel checks it as it
//! checks the desktop's (D-124). Written from the brief alone, before the
//! build.
//!
//! Build notes: "**End-to-end test:** against a real kernel and dashboard,
//! with a software RSA key enrolled as the phone's device (part 3's test
//! helper) signing through the two routes." The phone's key is
//! `tests/keys/device_b.der`, as in `issue142_phone_enrolment.rs`; the
//! desktop's `device_a.der`; a third device's `device_c.der`.
//!
//! Each test makes its installation in process first, through
//! `handle_human_from`, the entry the human channel uses once it knows the
//! caller: the first device is enrolled only from an elevated caller with
//! User Account Control prompting (D-67), which a test run is not. There
//! the desktop is enrolled, the phone's key is enrolled under the phone's
//! name signed by the desktop, and the phone is paired, signed by the
//! desktop. Then the real kernel (`byleave run`) and the real network
//! dashboard start on that data folder, the phone claims its pairing
//! through the dashboard, and everything after goes through the two
//! programs, as on the owner's machine. `127.0.0.2` stands in for the
//! mesh's address, as in `chat_c4_network.rs`.
//!
//! The request is the human channel's wire form (`{"op": ...}`), settled as
//! `[default]` on the issue, as are the relays' answers: the kernel's
//! result with 200, its refusal with 400 `{ "error" }`. The server's own
//! refusals against a stand-in kernel are in `by-your-leave-dashboard`'s
//! `issue143_signing_relay.rs`. Windows only (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MESH: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const NAME: &str = "desk.mesh";

/// The phone's one-time pairing code.
const CODE: &str = "the-phone-s-one-time-code";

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

fn options() -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: None,
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// One pack, `notes`, whose role `writer` may use `t.publish`, class 2: it
/// escalates at the default threshold, so the owner approves it. A goal
/// whose description holds `PUBLISH` proposes it; once it has run, the role
/// hands in its work.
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
    let work = json!({ "work": { "summary": "done" } }).to_string();
    let act =
        json!({ "action": { "tool": "t.publish", "arguments": { "note": "n-1" } } }).to_string();
    let rules = json!([
        { "when_contains": "Outcome:", "text": work },
        { "when_contains": "PUBLISH", "text": act }
    ]);
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } }
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

// -- the keys -------------------------------------------------------------------

struct Device {
    name: &'static str,
    key: SigningKey<Sha256>,
    /// DER `SubjectPublicKeyInfo`, in hex, as `EnrolDevice` takes it.
    public: String,
}

fn key(name: &'static str, der: &[u8]) -> Device {
    let private = rsa::PrivateKey::from_pkcs8_der(der).unwrap();
    let public = rsa::PublicKey::from(&private).to_public_key_der().unwrap();
    Device {
        name,
        key: SigningKey::<Sha256>::new(private),
        public: hex(public.as_bytes()),
    }
}

fn desktop() -> Device {
    key("desktop", include_bytes!("keys/device_a.der"))
}

/// The phone's key, as the app makes it in the keystore: RSA-2048,
/// RSASSA-PKCS1-v1_5 over SHA-256. Its device is named for the phone's
/// pairing, `pixel`.
fn phone() -> Device {
    key("pixel", include_bytes!("keys/device_b.der"))
}

/// A third device, `laptop`, which the phone may revoke.
fn laptop() -> Device {
    key("laptop", include_bytes!("keys/device_c.der"))
}

impl Device {
    /// RSASSA-PKCS1-v1_5 over SHA-256 of `bytes`, in hex: what the phone's
    /// keystore key gives for `SHA256withRSA`.
    fn sign_bytes(&self, bytes: &[u8]) -> String {
        hex(&self.key.sign(bytes).to_bytes())
    }

    /// The signature over the statement's UTF-8 bytes, exactly as received.
    fn sign(&self, statement: &str) -> String {
        self.sign_bytes(statement.as_bytes())
    }
}

// -- the installation, made in process ---------------------------------------------

/// Prepare `request` for `signer` from `elevation`, sign it and send it, in
/// process.
fn signed_in_process(k: &mut Kernel, elevation: Elevation, request: HumanRequest, signer: &Device) {
    let p = ok(k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: signer.name.into(),
        },
    ));
    let statement = p["statement"].as_str().unwrap();
    ok(k.handle_human_from(
        elevation,
        HumanRequest::Signed {
            challenge: p["challenge"].as_str().unwrap().into(),
            signature: signer.sign(statement),
        },
    ));
}

fn enrol(name: &str, d: &Device) -> HumanRequest {
    HumanRequest::EnrolDevice {
        name: name.into(),
        public_key: d.public.clone(),
        recover: false,
    }
}

/// What a test needs before the programs start, besides the defaults.
#[derive(Default)]
struct Extra {
    /// A third device, `laptop`, enrolled by the desktop.
    laptop: bool,
    /// `signing.challenge_seconds`, set by the desktop.
    challenge_seconds: Option<u64>,
}

/// The desktop enrolled first (elevated, signed by its own key), the
/// phone's key enrolled as `pixel` signed by the desktop, and `pixel`
/// paired with [`CODE`], signed by the desktop.
fn installed(root: &Path, cfg: &Path, extra: Extra) {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    let mut k = Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
    let desk = desktop();
    signed_in_process(&mut k, Elevation::Prompted, enrol("desktop", &desk), &desk);
    signed_in_process(&mut k, Elevation::No, enrol("pixel", &phone()), &desk);
    if extra.laptop {
        signed_in_process(&mut k, Elevation::No, enrol("laptop", &laptop()), &desk);
    }
    signed_in_process(
        &mut k,
        Elevation::No,
        HumanRequest::PairPhone {
            name: "pixel".into(),
            code_hash: sha256_hex(CODE),
        },
        &desk,
    );
    if let Some(seconds) = extra.challenge_seconds {
        signed_in_process(
            &mut k,
            Elevation::No,
            HumanRequest::SetPolicy {
                key: "signing.challenge_seconds".into(),
                value: json!(seconds),
                pack: None,
                global: true,
            },
            &desk,
        );
    }
}

// -- the programs ---------------------------------------------------------------

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_kernel(data: &Path, cfg: &Path) -> Killed {
    let kernel = Killed(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(data)
            .arg("--config")
            .arg(cfg)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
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

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {} {}", self.status, self.body))
    }

    fn error(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

/// A request as the phone sends it: to the mesh's address, by the
/// dashboard's name.
fn http(port: u16, method: &str, path: &str, token: Option<&str>, body: &str) -> Reply {
    let addr = SocketAddr::from((MESH, port));
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let length = if method == "GET" {
        String::new()
    } else {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
    };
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
    Reply {
        status,
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

/// An installation running: the kernel, the network dashboard, and the
/// phone's session, claimed through the dashboard.
struct Running {
    _dir: tempfile::TempDir,
    data: PathBuf,
    port: u16,
    token: String,
    _kernel: Killed,
    _dashboard: Killed,
}

impl Running {
    fn start(extra: Extra) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cfg = setup(dir.path());
        let data = dir.path().join("data");
        bin("byleave-agent");
        installed(dir.path(), &cfg, extra);
        let kernel = start_kernel(&data, &cfg);
        let port = free_port();
        let dashboard = start_network(&data, port);
        let r = http(port, "GET", &format!("/?pair={CODE}"), None, "");
        assert_eq!(
            r.status, 303,
            "setup: the phone's claim: {}\n{}",
            r.head, r.body
        );
        let token = r
            .head
            .lines()
            .find_map(|l| l.strip_prefix("Location: /#session="))
            .unwrap_or_else(|| panic!("{}", r.head))
            .trim()
            .to_owned();
        Self {
            _dir: dir,
            data,
            port,
            token,
            _kernel: kernel,
            _dashboard: dashboard,
        }
    }

    fn ask(&self, request: HumanRequest) -> Value {
        match human::request(&self.data, request).unwrap() {
            HumanResponse::Ok { result } => result,
            other => panic!("{other:?}"),
        }
    }

    /// The phone's `POST /api/sign/prepare { request }`.
    fn prepare(&self, request: Value) -> Reply {
        http(
            self.port,
            "POST",
            "/api/sign/prepare",
            Some(&self.token),
            &json!({ "request": request }).to_string(),
        )
    }

    /// The phone's `POST /api/sign/send { challenge, signature }`.
    fn send(&self, challenge: &str, signature: &str) -> Reply {
        http(
            self.port,
            "POST",
            "/api/sign/send",
            Some(&self.token),
            &json!({ "challenge": challenge, "signature": signature }).to_string(),
        )
    }

    /// Prepared through the phone's route: the statement and its challenge.
    fn prepared(&self, request: Value) -> (String, String) {
        let r = self.prepare(request);
        assert_eq!(r.status, 200, "prepare: {}", r.body);
        let v = r.json();
        (
            v["statement"]
                .as_str()
                .unwrap_or_else(|| panic!("no statement: {v}"))
                .to_owned(),
            v["challenge"]
                .as_str()
                .unwrap_or_else(|| panic!("no challenge: {v}"))
                .to_owned(),
        )
    }

    /// A goal that proposes `t.publish`, and its escalation once it waits.
    fn waiting_action(&self) -> (String, String) {
        let goal = self.ask(HumanRequest::SubmitGoal {
            description: "PUBLISH: a note".into(),
            project: None,
            simulate: false,
            pack: Some("notes".into()),
        })["goal"]
            .as_str()
            .unwrap()
            .to_owned();
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if let Some(e) = self.waiting(&goal) {
                return (goal, e);
            }
            assert!(
                Instant::now() < deadline,
                "setup: the action never waited for approval: {:?}",
                self.types(&goal)
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The escalation waiting for `goal`, if one does.
    fn waiting(&self, goal: &str) -> Option<String> {
        self.ask(HumanRequest::Escalations)
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["goal"] == goal)
            .map(|e| e["id"].as_str().unwrap().to_owned())
    }

    fn events(&self, goal: &str) -> Vec<Value> {
        self.ask(HumanRequest::GoalEvents { goal: goal.into() })
            .as_array()
            .unwrap()
            .clone()
    }

    fn types(&self, goal: &str) -> Vec<String> {
        self.events(goal)
            .iter()
            .map(|e| e["event_type"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn of_type(&self, goal: &str, event_type: &str) -> Vec<Value> {
        self.events(goal)
            .into_iter()
            .filter(|e| e["event_type"] == event_type)
            .collect()
    }

    fn search(&self, event_type: &str) -> Vec<Value> {
        self.ask(HumanRequest::SearchLog {
            event_type: Some(event_type.into()),
            goal: None,
            text: None,
            after_seq: None,
            before_seq: None,
            limit: None,
        })["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn wait_until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !done() {
            assert!(Instant::now() < deadline, "waited for {what}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn answer(escalation: &str, answer: &str) -> Value {
    json!({ "op": "answer", "escalation": escalation, "answer": answer })
}

// ---------------------------------------------------------------------------
// Done when, "Approving end to end": "on an action waiting for approval,
// "Approve" on the phone's approval screen, after the biometric prompt,
// makes the kernel log `action.approved` signed by the phone's device. The
// action then runs." Here the phone's part is the two routes and a
// software key; the screen and the prompt are the app's
// (`Issue143ApprovalsTest`, on an emulator).
// ---------------------------------------------------------------------------

#[test]
fn approving_on_the_phone_logs_the_approval_signed_by_the_phones_device_and_the_action_runs() {
    let run = Running::start(Extra::default());
    let (goal, escalation) = run.waiting_action();
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));
    let said: Value = serde_json::from_str(&statement).unwrap();
    assert_eq!(
        said["device"], "pixel",
        "prepared for the phone's device: {said}"
    );
    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 200, "send: {}", r.body);

    run.wait_until("the action to run", || {
        !run.of_type(&goal, "action.executed").is_empty()
    });
    let answered = run.of_type(&goal, "escalation.answered");
    assert_eq!(answered.len(), 1, "{:?}", run.types(&goal));
    let signed = &answered[0]["payload"]["signed"];
    assert_eq!(
        signed["device"], "pixel",
        "signed by the phone's device: {signed}"
    );
    assert_eq!(
        signed["statement"],
        json!(statement),
        "under the statement it was sent"
    );
    let approved = run.of_type(&goal, "action.approved");
    assert_eq!(approved.len(), 1, "{:?}", run.types(&goal));
    assert_eq!(
        approved[0]["caused_by"], answered[0]["id"],
        "the approval is the phone's signed answer's"
    );
}

/// Behavior, "What is signed": "the app signs the statement's bytes exactly
/// as received (UTF-8), never a re-serialisation." And "The kernel checks
/// the signature, as for the desktop": a signature over anything but those
/// bytes, or by another key, decides nothing.
#[test]
fn only_a_signature_by_the_phones_key_over_the_statements_exact_bytes_is_taken() {
    let run = Running::start(Extra::default());
    let (goal, escalation) = run.waiting_action();

    // The same statement written again: the same JSON, other bytes.
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));
    let again =
        serde_json::to_string_pretty(&serde_json::from_str::<Value>(&statement).unwrap()).unwrap();
    assert_ne!(again, statement, "setup: written again, the bytes differ");
    let r = run.send(&challenge, &phone().sign(&again));
    assert_eq!(
        r.status, 400,
        "a re-serialised statement's signature: {}",
        r.body
    );
    assert!(r.error().contains("signature"), "{}", r.body);

    // The statement's bytes, signed by another device's key.
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));
    let r = run.send(&challenge, &desktop().sign(&statement));
    assert_eq!(r.status, 400, "another key's signature: {}", r.body);

    assert!(
        run.of_type(&goal, "escalation.answered").is_empty(),
        "a refused signature answered the escalation: {:?}",
        run.types(&goal)
    );
    assert_eq!(
        run.waiting(&goal),
        Some(escalation.clone()),
        "it still waits"
    );

    // The phone's key over the exact bytes is taken.
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));
    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 200, "send: {}", r.body);
}

// ---------------------------------------------------------------------------
// Behavior, "Refusals", from the kernel, through the dashboard.
// ---------------------------------------------------------------------------

/// "An expired challenge → the kernel's refusal, shown; "Prepare again"."
#[test]
fn an_expired_challenge_is_refused_and_the_escalation_can_be_prepared_again() {
    let run = Running::start(Extra {
        challenge_seconds: Some(1),
        ..Extra::default()
    });
    let (goal, escalation) = run.waiting_action();
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));
    std::thread::sleep(Duration::from_millis(1500));
    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        r.error().contains("expired"),
        "the kernel's refusal: {}",
        r.body
    );
    assert!(run.of_type(&goal, "escalation.answered").is_empty());
    // Nothing was assumed: it still waits, and is prepared again.
    assert_eq!(run.waiting(&goal), Some(escalation.clone()));
    let (_, again) = run.prepared(answer(&escalation, "approve"));
    assert_ne!(again, challenge, "a new challenge");
}

/// "An already answered escalation → refused, shown; the screen closes."
#[test]
fn an_escalation_answered_on_the_desktop_meanwhile_is_refused_when_the_phone_sends() {
    let run = Running::start(Extra::default());
    let (goal, escalation) = run.waiting_action();
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));

    // The desktop answers it first, signed by its own device.
    let desk = desktop();
    let p = run.ask(HumanRequest::Prepare {
        request: Box::new(HumanRequest::Answer {
            escalation: escalation.clone(),
            answer: "reject".into(),
            note: None,
        }),
        device: "desktop".into(),
    });
    run.ask(HumanRequest::Signed {
        challenge: p["challenge"].as_str().unwrap().into(),
        signature: desk.sign(p["statement"].as_str().unwrap()),
    });

    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(!r.error().is_empty(), "the kernel's refusal: {}", r.body);
    let answered = run.of_type(&goal, "escalation.answered");
    assert_eq!(answered.len(), 1, "answered once: {:?}", run.types(&goal));
    assert_eq!(answered[0]["payload"]["signed"]["device"], "desktop");
    assert!(run.of_type(&goal, "action.approved").is_empty());
}

/// "A revoked device → refused, shown; the app turns approvals off." The
/// device revoked on the desktop between the phone's prepare and its send:
/// the send is refused, and the next prepare too.
#[test]
fn a_phone_whose_device_is_revoked_meanwhile_is_refused() {
    let run = Running::start(Extra::default());
    let (goal, escalation) = run.waiting_action();
    let (statement, challenge) = run.prepared(answer(&escalation, "approve"));

    let desk = desktop();
    let p = run.ask(HumanRequest::Prepare {
        request: Box::new(HumanRequest::RevokeDevice {
            name: "pixel".into(),
            reason: "lost".into(),
        }),
        device: "desktop".into(),
    });
    run.ask(HumanRequest::Signed {
        challenge: p["challenge"].as_str().unwrap().into(),
        signature: desk.sign(p["statement"].as_str().unwrap()),
    });

    let r = run.send(&challenge, &phone().sign(&statement));
    assert!(
        matches!(r.status, 400 | 403),
        "a revoked device's signature is refused: {} {}",
        r.status,
        r.body
    );
    assert!(run.of_type(&goal, "escalation.answered").is_empty());
    assert_eq!(run.waiting(&goal), Some(escalation.clone()));
    let r = run.prepare(answer(&escalation, "approve"));
    assert_eq!(r.status, 403, "no longer an enrolled device: {}", r.body);
}

// ---------------------------------------------------------------------------
// What the user sees, "Also there": ""Release the kill switch" (when
// engaged) and "Revoke a device" (a list from the devices read), through the
// same prepare, sign and send."
// ---------------------------------------------------------------------------

#[test]
fn the_phone_releases_the_kill_switch_signed_by_its_device() {
    let run = Running::start(Extra::default());
    run.ask(HumanRequest::EngageKillSwitch {
        reason: "stop everything".into(),
    });
    assert!(
        !run.ask(HumanRequest::Status)["kill_switch"].is_null(),
        "setup: engaged"
    );
    let (statement, challenge) = run.prepared(json!({
        "op": "release_kill_switch", "reason": "released from the phone"
    }));
    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 200, "send: {}", r.body);
    assert!(
        run.ask(HumanRequest::Status)["kill_switch"].is_null(),
        "the kill switch is released"
    );
    let released = run.search("killswitch.released");
    assert_eq!(released.len(), 1, "{released:?}");
    assert_eq!(released[0]["payload"]["signed"]["device"], "pixel");
}

#[test]
fn the_phone_revokes_a_device_signed_by_its_own() {
    let run = Running::start(Extra {
        laptop: true,
        ..Extra::default()
    });
    let (statement, challenge) = run.prepared(json!({
        "op": "revoke_device", "name": "laptop", "reason": "lost"
    }));
    let r = run.send(&challenge, &phone().sign(&statement));
    assert_eq!(r.status, 200, "send: {}", r.body);
    let devices = run.ask(HumanRequest::Devices);
    let laptop = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "laptop")
        .cloned()
        .unwrap_or_else(|| panic!("no laptop in {devices}"));
    assert!(!laptop["revoked"].is_null(), "revoked: {laptop}");
    let revoked = run.search("device.revoked");
    assert_eq!(revoked.len(), 1, "{revoked:?}");
    assert_eq!(revoked[0]["payload"]["signed"]["device"], "pixel");
}
