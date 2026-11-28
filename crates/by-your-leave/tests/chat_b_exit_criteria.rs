//! Chat stage B exit criteria (`docs/ROADMAP.md`, chat track): owner
//! devices, signed approvals and the class 3 delay (D-64 to D-69). They run
//! the real binaries, with scripted models. Windows only until the Linux
//! sandbox exists (D-26).
//!
//! A device's key here is a software RSA key from `tests/keys`, made for
//! these tests and enrolled nowhere else. The kernel checks a signature the
//! same way whatever made it (D-64); that Windows Hello makes the real ones,
//! with the owner present, is the manual check's (`milestones/CHAT_B.md`).
//! Most tests drive the kernel in process through `handle_human_from`, the
//! entry the human channel uses once it knows the caller's elevation; one
//! sends through the real channel.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, GoalId};
use by_your_leave::protocol::human::{EscalationView, HumanRequest, HumanResponse};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = // Beside the workspace's other programs: `target/tmp`'s sibling for
    // this profile.
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) { "debug" } else { "release" });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-scripted",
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

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": { "note": "n-1" } } }).to_string()
}

const NOTES: &str = "NOTES-WRITER";

/// One pack, `notes`, whose role `writer` may use `t.publish` (class 2: it
/// escalates at the default threshold) and `t.destroy` (class 3). A goal
/// whose description holds `PUBLISH` or `DESTROY` proposes that action; once
/// it has run, the role hands in its work.
fn setup(root: &Path) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": NOTES,
                "output_schema": { "type": "object", "required": ["summary"] },
                "tools": ["t.publish", "t.destroy"]
            }]
        })
        .to_string(),
    );
    let tool = |name: &str, class: u8| {
        json!({
            "name": name, "description": "a test tool",
            "input_schema": { "type": "object" }, "class": class,
            "class_from_arguments": false, "undo": null, "undo_window_s": null,
            "cost_estimate_micros": 0, "simulator": false
        })
    };
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [tool("t.publish", 2), tool("t.destroy", 3)]
        })
        .to_string(),
    );
    let rules = json!([
        { "when_contains": "Outcome:", "text": work(json!({ "summary": "done" })) },
        { "when_contains": "PUBLISH", "text": act("t.publish") },
        { "when_contains": "DESTROY", "text": act("t.destroy") }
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
        } },
        "clients": [{ "name": "chat", "account": human::current_user_sid().unwrap() }]
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn open(root: &Path, cfg: &Path) -> Kernel {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

fn submit(k: &mut Kernel, description: &str) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], event_type: &str) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type)
        .collect()
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn escalations(k: &mut Kernel) -> Vec<EscalationView> {
    serde_json::from_value(ok(k.handle_human(HumanRequest::Escalations))).unwrap()
}

/// The escalation waiting for `goal`.
fn escalation_of(k: &mut Kernel, goal: GoalId) -> EscalationView {
    escalations(k)
        .into_iter()
        .find(|e| e.goal.as_deref() == Some(goal.to_string().as_str()))
        .unwrap_or_else(|| panic!("goal {goal} has no escalation waiting"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A device: its name and a software key standing in for its Windows Hello
/// key.
struct Device {
    name: &'static str,
    key: SigningKey<Sha256>,
    public: String,
}

fn device(name: &'static str, which: &str) -> Device {
    let der: &[u8] = match which {
        "a" => include_bytes!("keys/device_a.der"),
        _ => include_bytes!("keys/device_b.der"),
    };
    let private = rsa::PrivateKey::from_pkcs8_der(der).unwrap();
    let public = rsa::PublicKey::from(&private).to_public_key_der().unwrap();
    Device {
        name,
        key: SigningKey::<Sha256>::new(private),
        public: hex(public.as_bytes()),
    }
}

impl Device {
    fn sign(&self, statement: &str) -> String {
        hex(&self.key.sign(statement.as_bytes()).to_bytes())
    }
}

/// What the kernel prepared for signing.
struct Prepared {
    challenge: String,
    statement: String,
    view: Value,
}

fn prepare_as(
    k: &mut Kernel,
    elevation: Elevation,
    request: HumanRequest,
    device: &str,
) -> Result<Prepared, String> {
    match k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: device.into(),
        },
    ) {
        HumanResponse::Ok { result } => Ok(Prepared {
            challenge: result["challenge"].as_str().unwrap().into(),
            statement: result["statement"].as_str().unwrap().into(),
            view: result["view"].clone(),
        }),
        HumanResponse::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

fn prepare(k: &mut Kernel, request: HumanRequest, device: &Device) -> Prepared {
    prepare_as(k, Elevation::No, request, device.name)
        .unwrap_or_else(|e| panic!("could not prepare: {e}"))
}

fn send_signed(k: &mut Kernel, challenge: &str, signature: String) -> HumanResponse {
    send_signed_as(k, Elevation::No, challenge, signature)
}

fn send_signed_as(
    k: &mut Kernel,
    elevation: Elevation,
    challenge: &str,
    signature: String,
) -> HumanResponse {
    k.handle_human_from(
        elevation,
        HumanRequest::Signed {
            challenge: challenge.into(),
            signature,
        },
    )
}

/// Prepare `request`, have `device` sign it, and send the signature.
fn signed(k: &mut Kernel, request: HumanRequest, device: &Device) -> HumanResponse {
    let p = prepare(k, request, device);
    send_signed(k, &p.challenge, device.sign(&p.statement))
}

fn enrol(name: &str, d: &Device, recover: bool) -> HumanRequest {
    HumanRequest::EnrolDevice {
        name: name.into(),
        public_key: d.public.clone(),
        recover,
    }
}

/// Enrol the first device, from an elevated caller with User Account
/// Control prompting, signed by its own key.
fn enrol_first(k: &mut Kernel, d: &Device) {
    let p = prepare_as(k, Elevation::Prompted, enrol(d.name, d, false), d.name)
        .unwrap_or_else(|e| panic!("could not prepare the enrolment: {e}"));
    ok(send_signed_as(
        k,
        Elevation::Prompted,
        &p.challenge,
        d.sign(&p.statement),
    ));
}

fn set_policy(key: &str, value: Value) -> HumanRequest {
    HumanRequest::SetPolicy {
        key: key.into(),
        value,
        pack: Some("notes".into()),
        global: false,
    }
}

fn approve(escalation: &str) -> HumanRequest {
    HumanRequest::Answer {
        escalation: escalation.into(),
        answer: "approve".into(),
        note: None,
    }
}

fn refusals(k: &Kernel) -> Vec<Value> {
    of_type(&events(k), "authority.refused")
        .into_iter()
        .map(|e| e.payload.clone())
        .collect()
}

fn executed(k: &Kernel, goal: GoalId) -> bool {
    goal_events(k, goal)
        .iter()
        .any(|e| e.event_type == "action.executed")
}

// ---------------------------------------------------------------------------
// The first device is enrolled only from an elevated caller, with User
// Account Control prompting, and signs its own enrolment. [FR-DEV-2, D-67]
// ---------------------------------------------------------------------------

#[test]
fn the_first_device_is_enrolled_only_from_an_elevated_caller_and_signs_its_own_enrolment() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    let b = device("other", "b");

    // Not elevated, or elevated without Windows asking first: refused.
    let why = prepare_as(
        &mut k,
        Elevation::No,
        enrol("desktop", &a, false),
        "desktop",
    )
    .err()
    .expect("refused when not elevated");
    assert!(why.contains("elevated"), "{why}");
    let why = prepare_as(
        &mut k,
        Elevation::Silent,
        enrol("desktop", &a, false),
        "desktop",
    )
    .err()
    .expect("refused when elevation does not ask");
    assert!(why.contains("User Account Control"), "{why}");

    // Elevated: the statement must be signed by the key being enrolled.
    let p = prepare_as(
        &mut k,
        Elevation::Prompted,
        enrol("desktop", &a, false),
        "desktop",
    )
    .unwrap();
    let why = refused(send_signed_as(
        &mut k,
        Elevation::Prompted,
        &p.challenge,
        b.sign(&p.statement),
    ));
    assert!(why.contains("signature"), "{why}");
    // Signed by its own key, but sent from a caller no longer elevated.
    let p = prepare_as(
        &mut k,
        Elevation::Prompted,
        enrol("desktop", &a, false),
        "desktop",
    )
    .unwrap();
    let why = refused(send_signed_as(
        &mut k,
        Elevation::No,
        &p.challenge,
        a.sign(&p.statement),
    ));
    assert!(why.contains("elevated"), "{why}");
    assert_eq!(refusals(&k).len(), 4, "{:?}", refusals(&k));

    enrol_first(&mut k, &a);
    let ev = events(&k);
    let enrolled = of_type(&ev, "device.enrolled");
    assert_eq!(enrolled.len(), 1);
    assert_eq!(enrolled[0].actor, Actor::Human);
    assert_eq!(enrolled[0].payload["name"], "desktop");
    assert_eq!(enrolled[0].payload["how"], "first");
    assert_eq!(enrolled[0].payload["public_key"], a.public);
    assert_eq!(enrolled[0].payload["signed"]["device"], "desktop");
    let devices = ok(k.handle_human(HumanRequest::Devices));
    assert_eq!(devices[0]["name"], "desktop");
    assert_eq!(devices[0]["revoked"], Value::Null);

    // A second "first" enrolment is not one: devices are enrolled.
    let why = prepare_as(
        &mut k,
        Elevation::Prompted,
        enrol("other", &b, false),
        "other",
    )
    .err()
    .expect("only an enrolled device signs for another");
    assert!(why.contains("not enrolled"), "{why}");
}

/// The channel tells the kernel how the caller is elevated: this test's
/// process, through the real pipe, gets what its own token says.
#[test]
fn the_channel_passes_on_the_callers_elevation() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    let data = dir.path().join("data");
    let request = enrol("desktop", &a, false);
    let tx = k.commands();
    let sender = std::thread::spawn(move || {
        let response = human::request(
            &data,
            HumanRequest::Prepare {
                request: Box::new(request),
                device: "desktop".into(),
            },
        )
        .unwrap();
        tx.send(by_your_leave::kernel::Command::Shutdown).unwrap();
        response
    });
    k.serve(|_| false).unwrap();
    let response = sender.join().unwrap();
    match human::current_elevation().unwrap() {
        Elevation::Prompted => {
            ok(response);
        }
        Elevation::Silent => assert!(refused(response).contains("User Account Control")),
        Elevation::No => assert!(refused(response).contains("elevated")),
    }
}

// ---------------------------------------------------------------------------
// Once a device is enrolled, an authority operation unsigned, wrongly
// signed, or signed by an unknown device is refused and logged. Before, the
// channel works as in stage A. [FR-AUTH-2, D-65]
// ---------------------------------------------------------------------------

#[test]
fn once_a_device_is_enrolled_authority_needs_its_signature_and_refusals_are_logged() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    let b = device("laptop", "b");

    // Before: as in stage A.
    ok(k.handle_human(set_policy("threshold", json!(1))));
    assert!(
        ok(k.handle_human(HumanRequest::Devices))
            .as_array()
            .unwrap()
            .is_empty()
    );
    let why = prepare_as(
        &mut k,
        Elevation::No,
        set_policy("threshold", json!(2)),
        "desktop",
    )
    .err()
    .unwrap();
    assert!(why.contains("no device is enrolled"), "{why}");

    enrol_first(&mut k, &a);
    let before = refusals(&k).len();

    // Unsigned.
    let why = refused(k.handle_human(set_policy("threshold", json!(2))));
    assert!(why.contains("signed"), "{why}");
    let why = refused(k.handle_human(HumanRequest::ReleaseKillSwitch {
        reason: "go on".into(),
    }));
    assert!(why.contains("signed"), "{why}");
    // By a device that is not enrolled.
    let why = prepare_as(
        &mut k,
        Elevation::No,
        set_policy("threshold", json!(2)),
        "laptop",
    )
    .err()
    .unwrap();
    assert!(why.contains("not enrolled"), "{why}");
    // Wrongly signed: by another key, and garbage.
    let p = prepare(&mut k, set_policy("threshold", json!(2)), &a);
    let why = refused(send_signed(&mut k, &p.challenge, b.sign(&p.statement)));
    assert!(why.contains("signature"), "{why}");
    let p = prepare(&mut k, set_policy("threshold", json!(2)), &a);
    let why = refused(send_signed(&mut k, &p.challenge, "00ff".into()));
    assert!(why.contains("signature"), "{why}");
    let logged = refusals(&k);
    assert_eq!(logged.len() - before, 5, "{logged:?}");
    assert!(logged.iter().any(|r| r["operation"] == "set_policy"));
    assert!(
        logged
            .iter()
            .any(|r| r["operation"] == "release_kill_switch")
    );
    assert!(logged.iter().any(|r| r["device"] == "laptop"));
    assert_eq!(k.state().policy_value("notes", "threshold"), Some(json!(1)));

    // Signed by the enrolled device: done.
    ok(signed(&mut k, set_policy("threshold", json!(2)), &a));
    assert_eq!(k.state().policy_value("notes", "threshold"), Some(json!(2)));

    // What decides nothing, or only stops something, stays unsigned.
    ok(k.handle_human(HumanRequest::Status));
    let goal = submit(&mut k, "Write a note");
    ok(k.handle_human(HumanRequest::CancelGoal {
        goal: goal.to_string(),
        reason: "not needed".into(),
    }));
    ok(k.handle_human(HumanRequest::EngageKillSwitch {
        reason: "stop".into(),
    }));
    ok(signed(
        &mut k,
        HumanRequest::ReleaseKillSwitch {
            reason: "go on".into(),
        },
        &a,
    ));

    // A model client may neither prepare nor sign.
    for request in [
        HumanRequest::Prepare {
            request: Box::new(set_policy("threshold", json!(3))),
            device: "desktop".into(),
        },
        HumanRequest::Signed {
            challenge: "00".into(),
            signature: "00".into(),
        },
        HumanRequest::Devices,
    ] {
        refused(k.handle_client("chat", request));
    }
}

// ---------------------------------------------------------------------------
// A signature is spent by its first use, belongs to its challenge, and
// expires. One made for one action cannot approve another. The decision's
// event holds it, and `verify` checks it from the log. [FR-AUTH-3,
// FR-AUTH-5, FR-AUTH-7, D-66]
// ---------------------------------------------------------------------------

#[test]
fn a_signature_is_spent_once_belongs_to_its_challenge_and_expires() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    enrol_first(&mut k, &a);

    let p1 = prepare(&mut k, set_policy("threshold", json!(1)), &a);
    let p2 = prepare(&mut k, set_policy("threshold", json!(3)), &a);
    // Attached to another challenge: refused, and that challenge is spent.
    let why = refused(send_signed(&mut k, &p2.challenge, a.sign(&p1.statement)));
    assert!(why.contains("signature"), "{why}");
    let why = refused(send_signed(&mut k, &p2.challenge, a.sign(&p2.statement)));
    assert!(why.contains("challenge"), "{why}");
    // Its own: done, once.
    ok(send_signed(&mut k, &p1.challenge, a.sign(&p1.statement)));
    let why = refused(send_signed(&mut k, &p1.challenge, a.sign(&p1.statement)));
    assert!(why.contains("challenge"), "{why}");
    assert_eq!(k.state().policy_value("notes", "threshold"), Some(json!(1)));

    // Expired.
    ok(signed(
        &mut k,
        HumanRequest::SetPolicy {
            key: "signing.challenge_seconds".into(),
            value: json!(1),
            pack: None,
            global: true,
        },
        &a,
    ));
    let p = prepare(&mut k, set_policy("threshold", json!(0)), &a);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let why = refused(send_signed(&mut k, &p.challenge, a.sign(&p.statement)));
    assert!(why.contains("expired"), "{why}");
    assert_eq!(k.state().policy_value("notes", "threshold"), Some(json!(1)));
}

#[test]
fn a_signed_approval_belongs_to_its_action_and_its_event_holds_the_signature() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    enrol_first(&mut k, &a);
    // Two goals, each with an action waiting. Their descriptions are what
    // a chatbot wrote; neither reaches what is signed.
    let g1 = submit(&mut k, "PUBLISH: the chatbot says this one is harmless");
    let g2 = submit(&mut k, "PUBLISH: the chatbot says something else");
    k.run_until_idle().unwrap();
    let e1 = escalation_of(&mut k, g1).id;
    let e2 = escalation_of(&mut k, g2).id;

    let p1 = prepare(&mut k, approve(&e1), &a);
    let p2 = prepare(&mut k, approve(&e2), &a);
    // The view is the kernel's: the tool, its arguments, the class, the
    // pack and the raw events.
    assert_eq!(p1.view["tool"], "t.publish");
    assert_eq!(p1.view["arguments"], json!({ "note": "n-1" }));
    assert_eq!(p1.view["class"], 2);
    assert_eq!(p1.view["pack"], "notes");
    assert!(!p1.view["events"].as_array().unwrap().is_empty());
    // So is the statement. What differs between the two is which
    // escalation it decides, and nothing a model wrote.
    let s1: Value = serde_json::from_str(&p1.statement).unwrap();
    let s2: Value = serde_json::from_str(&p2.statement).unwrap();
    assert_eq!(s1["subject"]["action"], s2["subject"]["action"]);
    assert_eq!(
        s1["subject"]["action"],
        json!({ "tool": "t.publish", "arguments": { "note": "n-1" }, "class": 2, "pack": "notes" })
    );
    assert_ne!(s1["subject"]["event"], s2["subject"]["event"]);
    assert!(!p1.statement.contains("chatbot"));
    assert_eq!(s1["device"], "desktop");
    assert!(s1["expires_ms"].as_i64().unwrap() > 0);

    // The signature for one action cannot approve the other.
    let why = refused(send_signed(&mut k, &p2.challenge, a.sign(&p1.statement)));
    assert!(why.contains("signature"), "{why}");
    ok(send_signed(&mut k, &p1.challenge, a.sign(&p1.statement)));
    k.run_until_idle().unwrap();
    assert!(executed(&k, g1));
    assert!(!executed(&k, g2));

    // The decision's event holds the device and the signature.
    let ev = goal_events(&k, g1);
    let answered = of_type(&ev, "escalation.answered")[0];
    let signed = &answered.payload["signed"];
    assert_eq!(signed["device"], "desktop");
    assert_eq!(signed["statement"], p1.statement);
    assert_eq!(signed["signature"], a.sign(&p1.statement));
    assert_eq!(s1["subject"]["event"], e1);
    assert_eq!(
        s1["subject"]["hash"],
        k.log()
            .get(e1.parse().unwrap())
            .unwrap()
            .unwrap()
            .hash
            .unwrap()
    );
    // `verify` checks every signature from the log and the keys enrolled
    // in it: the enrolment's and the approval's.
    let report = ok(k.handle_human(HumanRequest::Verify));
    assert_eq!(report["signatures"], 2, "{report}");
}

// ---------------------------------------------------------------------------
// A signed policy change holds the old and new value; a value changed
// since the statement was made refuses it. [FR-AUTH-4, D-66]
// ---------------------------------------------------------------------------

#[test]
fn a_signed_policy_change_holds_old_and_new_and_fails_if_the_value_moved() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    enrol_first(&mut k, &a);

    let stale = prepare(&mut k, set_policy("threshold", json!(1)), &a);
    let s: Value = serde_json::from_str(&stale.statement).unwrap();
    assert_eq!(
        s["subject"],
        json!({ "scope": "notes", "key": "threshold", "old": 2, "new": 1 })
    );
    // Meanwhile the value moves.
    ok(signed(&mut k, set_policy("threshold", json!(3)), &a));
    let why = refused(send_signed(
        &mut k,
        &stale.challenge,
        a.sign(&stale.statement),
    ));
    assert!(why.contains("changed"), "{why}");
    assert_eq!(k.state().policy_value("notes", "threshold"), Some(json!(3)));

    let p = prepare(&mut k, set_policy("threshold", json!(1)), &a);
    ok(send_signed(&mut k, &p.challenge, a.sign(&p.statement)));
    let ev = events(&k);
    let changed = of_type(&ev, "policy.changed")
        .last()
        .unwrap()
        .payload
        .clone();
    let s: Value = serde_json::from_str(&p.statement).unwrap();
    assert_eq!(changed["old"], s["subject"]["old"]);
    assert_eq!(changed["new"], s["subject"]["new"]);
    assert_eq!(changed["signed"]["statement"], p.statement);
}

// ---------------------------------------------------------------------------
// With a device enrolled, a class 3 action escalates, and its signed
// approval runs after the pack's delay; withdrawn meanwhile, it does not
// run. [FR-AUTH-8, FR-AUTH-11, D-58, D-68]
// ---------------------------------------------------------------------------

#[test]
fn with_a_device_class_3_escalates_and_its_approval_waits_the_packs_delay() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");

    // Before any device: rejected, as in stage A.
    let early = submit(&mut k, "DESTROY the old notes");
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, early);
    assert!(!of_type(&ev, "action.rejected").is_empty());
    assert!(of_type(&ev, "action.escalated").is_empty());

    enrol_first(&mut k, &a);
    // The default delay is ten minutes; this pack's is set to two seconds.
    let policy = ok(k.handle_human(HumanRequest::Policy));
    assert_eq!(policy["class3_delay_seconds"], 600, "{policy}");
    ok(signed(
        &mut k,
        set_policy("class3.delay_seconds", json!(2)),
        &a,
    ));

    let g = submit(&mut k, "DESTROY the old notes");
    k.run_until_idle().unwrap();
    let e = escalation_of(&mut k, g);
    assert_eq!(e.class, Some(3));
    ok(signed(&mut k, approve(&e.id), &a));
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, g);
    let approved = of_type(&ev, "action.approved")[0];
    assert_eq!(approved.payload["delay_seconds"], 2);
    assert!(!executed(&k, g), "it waits for the delay");
    let started = std::time::Instant::now();
    k.serve(|k| executed(k, g)).unwrap();
    assert!(started.elapsed() >= std::time::Duration::from_millis(1000));

    // Withdrawn during the delay: rejected, and it never runs.
    let w = submit(&mut k, "DESTROY the other notes");
    k.run_until_idle().unwrap();
    let e = escalation_of(&mut k, w);
    ok(signed(&mut k, approve(&e.id), &a));
    k.run_until_idle().unwrap();
    let action = of_type(&goal_events(&k, w), "action.proposed")[0]
        .id
        .to_string();
    ok(k.handle_human(HumanRequest::WithdrawApproval {
        action: action.clone(),
        reason: "on second thought".into(),
    }));
    // Wait for the one command still to come: the delay's timer.
    let mut rounds = 0;
    k.serve(|_| {
        rounds += 1;
        rounds > 1
    })
    .unwrap();
    assert!(of_type(&goal_events(&k, w), "timer.fired").len() == 1);
    let ev = goal_events(&k, w);
    assert!(!executed(&k, w));
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].payload["by"], "human");
    assert!(
        refused(k.handle_human(HumanRequest::WithdrawApproval {
            action,
            reason: "again".into(),
        }))
        .contains("not waiting")
    );

    // A pack whose delay is 0 runs it at once.
    ok(signed(
        &mut k,
        set_policy("class3.delay_seconds", json!(0)),
        &a,
    ));
    let now = submit(&mut k, "DESTROY these notes now");
    k.run_until_idle().unwrap();
    let e = escalation_of(&mut k, now);
    ok(signed(&mut k, approve(&e.id), &a));
    k.run_until_idle().unwrap();
    assert!(executed(&k, now));
}

// ---------------------------------------------------------------------------
// Later devices, revocation and recovery. Each is logged with the signing
// device. The last device cannot be revoked. [FR-DEV-5, FR-DEV-6, D-67]
// ---------------------------------------------------------------------------

#[test]
fn devices_are_enrolled_and_revoked_by_signature_and_recovered_at_the_machine() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    let b = device("laptop", "b");
    enrol_first(&mut k, &a);

    // A later device, signed by the enrolled one.
    ok(signed(&mut k, enrol("laptop", &b, false), &a));
    let ev = events(&k);
    let later = of_type(&ev, "device.enrolled")[1];
    assert_eq!(later.payload["how"], "device");
    assert_eq!(later.payload["signed"]["device"], "desktop");
    // Revoked by a signature from an enrolled device; its next one is
    // refused.
    ok(signed(
        &mut k,
        HumanRequest::RevokeDevice {
            name: "laptop".into(),
            reason: "lost".into(),
        },
        &a,
    ));
    let ev = events(&k);
    let revoked = of_type(&ev, "device.revoked");
    assert_eq!(revoked[0].payload["name"], "laptop");
    assert_eq!(revoked[0].payload["signed"]["device"], "desktop");
    let why = prepare_as(
        &mut k,
        Elevation::No,
        set_policy("threshold", json!(1)),
        "laptop",
    )
    .err()
    .unwrap();
    assert!(why.contains("revoked"), "{why}");
    // The last device cannot be revoked.
    let why = refused(signed(
        &mut k,
        HumanRequest::RevokeDevice {
            name: "desktop".into(),
            reason: "done".into(),
        },
        &a,
    ));
    assert!(why.contains("last"), "{why}");

    // Recovery: only elevated, signed by the new key; it revokes every
    // device.
    let c = device("desktop-2", "b");
    let why = prepare_as(
        &mut k,
        Elevation::No,
        enrol("desktop-2", &c, true),
        "desktop-2",
    )
    .err()
    .unwrap();
    assert!(why.contains("elevated"), "{why}");
    let p = prepare_as(
        &mut k,
        Elevation::Prompted,
        enrol("desktop-2", &c, true),
        "desktop-2",
    )
    .unwrap();
    ok(send_signed_as(
        &mut k,
        Elevation::Prompted,
        &p.challenge,
        c.sign(&p.statement),
    ));
    let ev = events(&k);
    let revoked = of_type(&ev, "device.revoked");
    assert_eq!(revoked.len(), 2);
    assert_eq!(revoked[1].payload["name"], "desktop");
    let recovered = of_type(&ev, "device.enrolled")
        .last()
        .unwrap()
        .payload
        .clone();
    assert_eq!(recovered["how"], "recovery");
    assert_eq!(recovered["signed"]["device"], "desktop-2");
    let why = prepare_as(
        &mut k,
        Elevation::No,
        set_policy("threshold", json!(1)),
        "desktop",
    )
    .err()
    .unwrap();
    assert!(why.contains("revoked"), "{why}");
    ok(signed(&mut k, set_policy("threshold", json!(1)), &c));

    let devices = ok(k.handle_human(HumanRequest::Devices));
    let active: Vec<&str> = devices
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["revoked"].is_null())
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(active, ["desktop-2"]);
}

// ---------------------------------------------------------------------------
// The kernel keeps public keys only: nothing in the data folder can sign.
// [FR-DEV-1, FR-DEV-7]
// ---------------------------------------------------------------------------

#[test]
fn no_private_key_is_kept_in_the_data_folder_or_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    enrol_first(&mut k, &a);
    ok(signed(&mut k, set_policy("threshold", json!(1)), &a));
    drop(k);
    let private: &[u8] = include_bytes!("keys/device_a.der");
    // 32 bytes from the private exponent, raw or as hex, would show a part
    // of it was kept. (The encoding begins with the modulus, which is
    // public, and kept.)
    let probe = &private[400..432];
    let probe_hex = hex(probe);
    let mut files = vec![dir.path().join("data")];
    let mut seen = 0;
    while let Some(p) = files.pop() {
        if p.is_dir() {
            files.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let bytes = std::fs::read(&p).unwrap();
        seen += 1;
        assert!(
            !bytes.windows(probe.len()).any(|w| w == probe),
            "{} holds the private key",
            p.display()
        );
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(&probe_hex),
            "{} holds the private key",
            p.display()
        );
        assert!(!text.contains("PRIVATE KEY"), "{}", p.display());
    }
    assert!(seen > 0);
    // The offline check of the log checks the signatures too.
    let report = by_your_leave::log::verify(dir.path().join("data").join("log.db")).unwrap();
    assert_eq!(report.signatures, 2, "{report:?}");
}

// ---------------------------------------------------------------------------
// Each signed decision names the head of the log, so a rewrite before it
// is caught even with every hash recomputed. [FR-LOG-6, B-90]
// ---------------------------------------------------------------------------

#[test]
fn a_rewrite_before_a_signed_decision_is_caught_even_with_the_chain_recomputed() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let a = device("desktop", "a");
    enrol_first(&mut k, &a);
    let target = submit(&mut k, "Write a note");
    let p = prepare(&mut k, set_policy("threshold", json!(1)), &a);
    let said: Value = serde_json::from_str(&p.statement).unwrap();
    let (seq, hash) = k.log().head().unwrap();
    assert_eq!(said["log"], json!({ "seq": seq, "hash": hash }));
    ok(send_signed(&mut k, &p.challenge, a.sign(&p.statement)));
    drop(k);

    // Rewrite the goal's description, then every hash from it on, as
    // someone who can write the file and knows the chain's rule would.
    let db = dir.path().join("data").join("log.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut triggers = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
        .unwrap();
    let names: Vec<String> = triggers
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    drop(triggers);
    for n in names {
        conn.execute_batch(&format!("DROP TRIGGER {n}")).unwrap();
    }
    let id = target.to_string();
    let payload: String = conn
        .query_row(
            "SELECT payload FROM events WHERE root_goal_id = ?1 AND type = 'goal.submitted'",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute(
        "UPDATE events SET payload = ?1 WHERE root_goal_id = ?2 AND type = 'goal.submitted'",
        rusqlite::params![payload.replace("Write a note", "Wire the money"), id],
    )
    .unwrap();
    rechain(&conn);
    drop(conn);

    // The chain alone now holds together; the signature does not.
    let why = by_your_leave::log::verify(&db).unwrap_err().to_string();
    assert!(why.contains("no longer holds"), "{why}");
}

/// Recompute every event's hash and link by the log's rule
/// (`log/sqlite.rs`): SHA-256 over the stored fields as a JSON array.
fn rechain(conn: &rusqlite::Connection) {
    use sha2::Digest;
    type Row = (
        i64,
        String,
        i64,
        String,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        String,
        String,
    );
    let mut stmt = conn
        .prepare(
            "SELECT seq, id, time_ms, type, schema_version, root_goal_id, goal_id, task_id, \
             caused_by, scope, actor, trust, payload FROM events ORDER BY seq",
        )
        .unwrap();
    let rows: Vec<Row> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
                r.get(12)?,
            ))
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    drop(stmt);
    let mut before = "0".repeat(64);
    for r in rows {
        let prev = before.clone();
        let fields = json!([
            r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9, r.10, r.11, r.12, prev
        ]);
        let hash = hex(&sha2::Sha256::digest(fields.to_string().as_bytes()));
        conn.execute(
            "UPDATE events SET prev_hash = ?1 WHERE seq = ?2",
            rusqlite::params![prev, r.0],
        )
        .unwrap();
        conn.execute(
            "UPDATE event_hashes SET hash = ?1 WHERE seq = ?2",
            rusqlite::params![hash, r.0],
        )
        .unwrap();
        before = hash;
    }
}
