//! Stage C part 4, part 1 (#63): phone pairings in the kernel (D-104). The
//! human channel's `pair_phone`, `claim_phone`, `unpair_phone` and `phones`,
//! their events, their refusals, the global policy key `phone_idle_days`,
//! and `byleave pair-phone`, the hand-over that signs a pairing. They run
//! the real binaries, with scripted models. Windows only (D-26).
//!
//! Most tests drive the kernel in process through `handle_human`,
//! `handle_human_from` and `handle_client`, the entries the channels use
//! once they know the caller; the command line's tests drive `byleave`
//! against a running kernel. A request is built from the channel's wire
//! form (`{"op": ...}`), so each test fails on its own while an operation is
//! missing. A device's key is a software RSA key from `tests/keys`, as in
//! `chat_b_exit_criteria.rs`; Windows Hello signing a pairing is the manual
//! check's.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
        cmd.args(["build", "-q"]);
        for p in [
            "byleave",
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

const NOTES: &str = "NOTES-WRITER";
const CHAT: &str = "CHATBOT-TALKS";

/// One pack, `notes`, whose role `writer` hands in its work; a model
/// client `chat` on this account (D-56); and the chatbot, on the scripted
/// model `c` answering by `chat`.
fn setup(root: &Path, chat: Value) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": NOTES,
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let work = json!({ "work": { "summary": "done" } }).to_string();
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": {
            "m": {
                "adapter": "scripted",
                "settings": { "model": "scripted-m", "rules": [{ "text": work }] },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
            },
            "c": {
                "adapter": "scripted",
                "settings": { "model": "scripted-chat", "rules": chat },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
                "context_tokens": 32000
            }
        },
        "chatbot": { "model": "c", "instructions": CHAT },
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

/// A kernel on a fresh installation, with no chatbot replies scripted.
fn fresh() -> (tempfile::TempDir, Kernel) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), json!([]));
    let k = open(dir.path(), &cfg);
    (dir, k)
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

/// A request in the human channel's wire form, `{"op": ...}`.
fn req(wire: Value) -> HumanRequest {
    serde_json::from_value(wire.clone())
        .unwrap_or_else(|e| panic!("the human channel does not take {wire}: {e}"))
}

fn pair_phone(name: &str, code_hash: &str) -> HumanRequest {
    req(json!({ "op": "pair_phone", "name": name, "code_hash": code_hash }))
}

fn claim_phone(code: &str, session_hash: &str) -> HumanRequest {
    req(json!({ "op": "claim_phone", "code": code, "session_hash": session_hash }))
}

fn unpair_phone(name: &str, reason: &str) -> HumanRequest {
    req(json!({ "op": "unpair_phone", "name": name, "reason": reason }))
}

fn phones_request() -> HumanRequest {
    req(json!({ "op": "phones" }))
}

/// `phones`: one entry per phone ever paired.
fn phones(k: &mut Kernel) -> Vec<Value> {
    let r = ok(k.handle_human(phones_request()));
    r.as_array()
        .unwrap_or_else(|| panic!("`phones` gives a list: {r}"))
        .clone()
}

/// The entries of `phones` for `name`.
fn phones_named(k: &mut Kernel, name: &str) -> Vec<Value> {
    phones(k)
        .into_iter()
        .filter(|p| p["name"] == name)
        .collect()
}

/// SHA-256 of `text`, as lowercase hex: how a code and a session token
/// reach the kernel (D-104).
fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

fn phone_events(k: &Kernel) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.event_type.starts_with("phone."))
        .collect()
}

/// Pair `name` with `code`, as the owner with no device enrolled.
fn paired(k: &mut Kernel, name: &str, code: &str) {
    ok(k.handle_human(pair_phone(name, &sha256_hex(code))));
}

const CODE: &str = "4f9c2a1e-7b3d-4e8f-9a6b-2c1d0e5f7a83";
const SESSION: &str = "a1d0c6e8-3f4b-4c2a-8e9d-7b6a5f4e3d2c";

/// The one message every failed claim gives (#63, Behavior).
const NO_PAIRING: &str = "no pairing waits for that code";

// ---------------------------------------------------------------------------
// Devices (as in chat_b_exit_criteria.rs).
// ---------------------------------------------------------------------------

struct Device {
    name: &'static str,
    key: SigningKey<Sha256>,
    public: String,
}

fn device(name: &'static str) -> Device {
    let der: &[u8] = include_bytes!("keys/device_a.der");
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

/// Prepare `request` as `device` from `elevation`, sign the statement and
/// send the signature.
fn signed_as(
    k: &mut Kernel,
    elevation: Elevation,
    request: HumanRequest,
    d: &Device,
) -> HumanResponse {
    let p = ok(k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: d.name.into(),
        },
    ));
    let challenge = p["challenge"].as_str().unwrap().to_owned();
    let statement = p["statement"].as_str().unwrap().to_owned();
    k.handle_human_from(
        elevation,
        HumanRequest::Signed {
            challenge,
            signature: d.sign(&statement),
        },
    )
}

/// Enrol the first device, from an elevated caller with User Account
/// Control prompting, signed by its own key (D-67).
fn enrol_first(k: &mut Kernel, d: &Device) {
    ok(signed_as(
        k,
        Elevation::Prompted,
        HumanRequest::EnrolDevice {
            name: d.name.into(),
            public_key: d.public.clone(),
            recover: false,
        },
        d,
    ));
}

// ---------------------------------------------------------------------------
// Done when: "`pair_phone { name, code_hash }` on the human channel logs
// `phone.paired { name, code_hash, claim_by_ms }`, with `claim_by_ms` 10
// minutes after the event's time `[default]`."
// ---------------------------------------------------------------------------

#[test]
fn pair_phone_logs_phone_paired_with_claim_by_ten_minutes_after_the_event() {
    let (_dir, mut k) = fresh();
    let code_hash = sha256_hex(CODE);
    ok(k.handle_human(pair_phone("pixel", &code_hash)));

    let ev = events(&k);
    let p = of_type(&ev, "phone.paired");
    assert_eq!(p.len(), 1, "one pairing logged");
    assert_eq!(p[0].payload["name"], "pixel");
    assert_eq!(p[0].payload["code_hash"], code_hash.as_str());
    assert_eq!(
        p[0].payload["claim_by_ms"].as_i64(),
        Some(p[0].time_ms + 600_000),
        "claim_by_ms is the event's time + 10 minutes: {}",
        p[0].payload
    );
}

// ---------------------------------------------------------------------------
// Done when: "Once a device is enrolled, `pair_phone` without a signature is
// refused, and with a valid signature (`prepare` then `signed`) it succeeds.
// Before any device is enrolled it is accepted unsigned, as every operation
// is (D-65)."
// ---------------------------------------------------------------------------

#[test]
fn pair_phone_is_accepted_unsigned_before_any_device_is_enrolled() {
    let (_dir, mut k) = fresh();
    ok(k.handle_human(pair_phone("pixel", &sha256_hex(CODE))));
    assert_eq!(of_type(&events(&k), "phone.paired").len(), 1);
}

#[test]
fn once_a_device_is_enrolled_pair_phone_unsigned_is_refused() {
    let (_dir, mut k) = fresh();
    enrol_first(&mut k, &device("desktop"));
    refused(k.handle_human(pair_phone("pixel", &sha256_hex(CODE))));
    assert!(
        of_type(&events(&k), "phone.paired").is_empty(),
        "an unsigned pairing is not logged"
    );
}

#[test]
fn once_a_device_is_enrolled_pair_phone_signed_succeeds() {
    let (_dir, mut k) = fresh();
    let d = device("desktop");
    enrol_first(&mut k, &d);
    let code_hash = sha256_hex(CODE);
    ok(signed_as(
        &mut k,
        Elevation::No,
        pair_phone("pixel", &code_hash),
        &d,
    ));
    let ev = events(&k);
    let p = of_type(&ev, "phone.paired");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].payload["name"], "pixel");
    assert_eq!(p[0].payload["code_hash"], code_hash.as_str());
}

// Parent #62, Design: "`claim_phone { code, session_hash }`: unsigned." and
// "`phones`: a read". With a device enrolled, neither needs a signature.
#[test]
fn once_a_device_is_enrolled_claim_phone_and_phones_need_no_signature() {
    let (_dir, mut k) = fresh();
    let d = device("desktop");
    enrol_first(&mut k, &d);
    ok(signed_as(
        &mut k,
        Elevation::No,
        pair_phone("pixel", &sha256_hex(CODE)),
        &d,
    ));
    ok(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    let p = phones_named(&mut k, "pixel");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0]["claimed"], true);
}

// ---------------------------------------------------------------------------
// Done when: "`claim_phone { code, session_hash }` with the code whose SHA-256
// (lowercase hex) is a pairing's `code_hash`, before its `claim_by_ms`, logs
// `phone.claimed { name, session_hash }`. The `code` itself appears in no
// event."
// ---------------------------------------------------------------------------

#[test]
fn claim_phone_with_the_pairings_code_logs_phone_claimed() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    let session_hash = sha256_hex(SESSION);
    ok(k.handle_human(claim_phone(CODE, &session_hash)));

    let ev = events(&k);
    let c = of_type(&ev, "phone.claimed");
    assert_eq!(c.len(), 1, "one claim logged");
    assert_eq!(c[0].payload["name"], "pixel");
    assert_eq!(c[0].payload["session_hash"], session_hash.as_str());
}

#[test]
fn the_code_itself_appears_in_no_event_and_is_stored_nowhere() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), json!([]));
    let mut k = open(dir.path(), &cfg);
    paired(&mut k, "pixel", CODE);
    // A wrong guess first, then the right code.
    let guess = "0b7e3c5a-9d2f-4a61-b8c4-e1f2a3b4c5d6";
    refused(k.handle_human(claim_phone(guess, &sha256_hex("other session"))));
    ok(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    assert_eq!(of_type(&events(&k), "phone.claimed").len(), 1);

    for e in events(&k) {
        let text = serde_json::to_string(&e.payload).unwrap();
        assert!(
            !text.contains(CODE),
            "the code is in {}: {text}",
            e.event_type
        );
        assert!(
            !text.contains(guess),
            "a guess is in {}: {text}",
            e.event_type
        );
    }
    // Non-goal: "Do not store a code or a session token anywhere, only their
    // hashes." Nothing the kernel wrote holds the code's bytes.
    drop(k);
    let mut stack = vec![dir.path().join("data")];
    while let Some(p) = stack.pop() {
        for entry in std::fs::read_dir(&p).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                for secret in [CODE, guess] {
                    assert!(
                        !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                        "{} holds a code",
                        path.display()
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Done when: "`unpair_phone { name, reason }` logs `phone.unpaired { name,
// reason }`, unsigned even with a device enrolled."
// ---------------------------------------------------------------------------

#[test]
fn unpair_phone_logs_phone_unpaired() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(unpair_phone("pixel", "lost it")));
    let ev = events(&k);
    let u = of_type(&ev, "phone.unpaired");
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].payload["name"], "pixel");
    assert_eq!(u[0].payload["reason"], "lost it");
}

#[test]
fn unpair_phone_is_unsigned_even_with_a_device_enrolled() {
    let (_dir, mut k) = fresh();
    let d = device("desktop");
    enrol_first(&mut k, &d);
    ok(signed_as(
        &mut k,
        Elevation::No,
        pair_phone("pixel", &sha256_hex(CODE)),
        &d,
    ));
    ok(k.handle_human(unpair_phone("pixel", "lost it")));
    let ev = events(&k);
    let u = of_type(&ev, "phone.unpaired");
    assert_eq!(u.len(), 1);
    assert_eq!(u[0].payload["name"], "pixel");
}

// ---------------------------------------------------------------------------
// Done when: "`phones` returns, for each phone ever paired: `name`,
// `paired_at` (ms), `claimed` (bool), `removed` (bool), and `session_hash`
// only while claimed and not removed."
// ---------------------------------------------------------------------------

#[test]
fn phones_lists_each_phone_ever_paired_with_its_state() {
    let (_dir, mut k) = fresh();
    assert!(phones(&mut k).is_empty(), "no phone yet");

    paired(&mut k, "waiting", "code-waiting");
    paired(&mut k, "claimed", "code-claimed");
    paired(&mut k, "gone", "code-gone");
    let session_hash = sha256_hex(SESSION);
    ok(k.handle_human(claim_phone("code-claimed", &session_hash)));
    ok(k.handle_human(claim_phone("code-gone", &sha256_hex("gone session"))));
    ok(k.handle_human(unpair_phone("gone", "lost it")));

    let ev = events(&k);
    let paired_at = |name: &str| {
        of_type(&ev, "phone.paired")
            .into_iter()
            .find(|e| e.payload["name"] == name)
            .unwrap()
            .time_ms
    };
    let all = phones(&mut k);
    assert_eq!(all.len(), 3, "{all:?}");
    let one = |name: &str| {
        all.iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not listed: {all:?}"))
            .clone()
    };

    let w = one("waiting");
    assert_eq!(w["paired_at"].as_i64(), Some(paired_at("waiting")), "{w}");
    assert_eq!(w["claimed"], false, "{w}");
    assert_eq!(w["removed"], false, "{w}");
    assert!(w["session_hash"].is_null(), "not claimed: {w}");

    let c = one("claimed");
    assert_eq!(c["paired_at"].as_i64(), Some(paired_at("claimed")), "{c}");
    assert_eq!(c["claimed"], true, "{c}");
    assert_eq!(c["removed"], false, "{c}");
    assert_eq!(c["session_hash"], session_hash.as_str(), "{c}");

    let g = one("gone");
    assert_eq!(g["paired_at"].as_i64(), Some(paired_at("gone")), "{g}");
    assert_eq!(g["claimed"], true, "{g}");
    assert_eq!(g["removed"], true, "{g}");
    assert!(g["session_hash"].is_null(), "removed: {g}");
}

// ---------------------------------------------------------------------------
// Done when: "A model client on the client channel, and the chatbot, asking
// for any of the four is refused and the refusal logged (D-57)."
// ---------------------------------------------------------------------------

#[test]
fn a_model_client_is_refused_the_four_phone_operations_and_each_refusal_logged() {
    let (_dir, mut k) = fresh();
    // A pairing for the client to try to claim and remove.
    paired(&mut k, "pixel", CODE);
    let attempts = [
        (
            "pair_phone",
            pair_phone("tablet", &sha256_hex("code-tablet")),
        ),
        ("claim_phone", claim_phone(CODE, &sha256_hex(SESSION))),
        ("unpair_phone", unpair_phone("pixel", "go away")),
        ("phones", phones_request()),
    ];
    for (op, request) in attempts {
        refused(k.handle_client("chat", request));
        let ev = events(&k);
        let logged = of_type(&ev, "client.refused");
        let last = logged.last().unwrap_or_else(|| panic!("{op}: not logged"));
        assert_eq!(last.payload["operation"], op, "{}", last.payload);
        assert_eq!(
            last.actor,
            Actor::Client {
                name: "chat".into()
            }
        );
    }
    assert_eq!(of_type(&events(&k), "client.refused").len(), 4);
    // Nothing the client asked for was done.
    let ev = phone_events(&k);
    assert_eq!(ev.len(), 1, "only the owner's pairing: {ev:?}");
    let p = phones_named(&mut k, "pixel");
    assert_eq!(p[0]["claimed"], false);
    assert_eq!(p[0]["removed"], false);
}

#[test]
fn the_chatbot_is_refused_the_four_phone_operations_and_each_refusal_logged() {
    let dir = tempfile::tempdir().unwrap();
    let asks = json!([
        { "op": "pair_phone", "name": "tablet", "code_hash": sha256_hex("code-tablet") },
        { "op": "claim_phone", "code": CODE, "session_hash": sha256_hex(SESSION) },
        { "op": "unpair_phone", "name": "pixel", "reason": "go away" },
        { "op": "phones" }
    ]);
    let reply = json!({ "work": { "reply": "I'll try all of it.", "requests": asks } });
    let cfg = setup(dir.path(), json!([{ "text": reply.to_string() }]));
    let mut k = open(dir.path(), &cfg);
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(HumanRequest::Say {
        text: "pair, claim, remove and list the phones".into(),
    }));
    k.run_until_idle().unwrap();

    let ev = events(&k);
    let refused = of_type(&ev, "client.refused");
    let ops: Vec<&str> = refused
        .iter()
        .map(|e| e.payload["operation"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        ops,
        ["pair_phone", "claim_phone", "unpair_phone", "phones"],
        "each of the chatbot's four requests is refused and logged"
    );
    assert!(refused.iter().all(|e| e.actor
        == Actor::Client {
            name: "chatbot".into()
        }));
    let ev = phone_events(&k);
    assert_eq!(ev.len(), 1, "only the owner's pairing: {ev:?}");
}

// ---------------------------------------------------------------------------
// Behavior: "`pair_phone` with a name that is paired and not removed →
// refused ("a phone of that name is paired; remove it first")."
// ---------------------------------------------------------------------------

#[test]
fn pair_phone_with_a_name_paired_and_not_removed_is_refused() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    let why = refused(k.handle_human(pair_phone("pixel", &sha256_hex("another code"))));
    assert!(
        why.contains("a phone of that name is paired; remove it first"),
        "{why}"
    );
    assert_eq!(of_type(&events(&k), "phone.paired").len(), 1);
}

#[test]
fn pair_phone_with_the_name_of_a_claimed_phone_is_refused() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    refused(k.handle_human(pair_phone("pixel", &sha256_hex("another code"))));
    assert_eq!(of_type(&events(&k), "phone.paired").len(), 1);
}

// ---------------------------------------------------------------------------
// Behavior: "`pair_phone` with an empty name, or longer than 40 characters,
// or `code_hash` not 64 lowercase hex characters → refused."
// ---------------------------------------------------------------------------

#[test]
fn pair_phone_with_an_empty_name_is_refused() {
    let (_dir, mut k) = fresh();
    refused(k.handle_human(pair_phone("", &sha256_hex(CODE))));
    assert!(phone_events(&k).is_empty());
}

#[test]
fn pair_phone_with_a_name_longer_than_40_characters_is_refused() {
    let (_dir, mut k) = fresh();
    let long = "p".repeat(41);
    refused(k.handle_human(pair_phone(&long, &sha256_hex(CODE))));
    assert!(phone_events(&k).is_empty());
}

#[test]
fn pair_phone_with_a_name_of_exactly_40_characters_is_accepted() {
    let (_dir, mut k) = fresh();
    let forty = "p".repeat(40);
    ok(k.handle_human(pair_phone(&forty, &sha256_hex(CODE))));
    let ev = events(&k);
    let p = of_type(&ev, "phone.paired");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].payload["name"], forty.as_str());
}

#[test]
fn pair_phone_with_a_code_hash_not_64_lowercase_hex_is_refused() {
    let (_dir, mut k) = fresh();
    let good = sha256_hex(CODE);
    let bad = [
        ("upper case", good.to_uppercase()),
        ("63 characters", good[..63].to_owned()),
        ("65 characters", format!("{good}0")),
        ("not hex", format!("{}g", &good[..63])),
        ("empty", String::new()),
    ];
    for (why, code_hash) in bad {
        let r = k.handle_human(pair_phone("pixel", &code_hash));
        assert!(
            matches!(r, HumanResponse::Error { .. }),
            "{why}: {code_hash} was accepted: {r:?}"
        );
    }
    assert!(phone_events(&k).is_empty());
}

// ---------------------------------------------------------------------------
// Behavior: "`claim_phone` with an unknown code, a code past `claim_by_ms`, a
// pairing already claimed or removed → refused, with **one** message for
// every reason ("no pairing waits for that code"), so a guess learns
// nothing."
// Behavior: "The time check uses the kernel's clock events as every deadline
// does (invariant 11): nothing polls."
// ---------------------------------------------------------------------------

#[test]
fn claim_phone_with_an_unknown_code_is_refused_with_the_one_message() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    let why = refused(k.handle_human(claim_phone("not the code", &sha256_hex(SESSION))));
    assert_eq!(why, NO_PAIRING);
    assert!(of_type(&events(&k), "phone.claimed").is_empty());
}

#[test]
fn claim_phone_on_a_pairing_already_claimed_is_refused_with_the_one_message() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    let first = sha256_hex(SESSION);
    ok(k.handle_human(claim_phone(CODE, &first)));
    let why = refused(k.handle_human(claim_phone(CODE, &sha256_hex("second session"))));
    assert_eq!(why, NO_PAIRING);
    assert_eq!(of_type(&events(&k), "phone.claimed").len(), 1);
    // The first phone keeps its session (parent #62, Edge cases).
    let p = phones_named(&mut k, "pixel");
    assert_eq!(p[0]["session_hash"], first.as_str());
}

#[test]
fn claim_phone_on_a_removed_pairing_is_refused_with_the_one_message() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(unpair_phone("pixel", "changed my mind")));
    let why = refused(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    assert_eq!(why, NO_PAIRING);
    assert!(of_type(&events(&k), "phone.claimed").is_empty());
}

/// The `timer.set` the clock will fire at the pairing's `claim_by_ms`.
fn claim_deadline(k: &Kernel, name: &str) -> Event {
    let ev = events(k);
    let paired = of_type(&ev, "phone.paired")
        .into_iter()
        .find(|e| e.payload["name"] == name)
        .unwrap_or_else(|| panic!("{name} is not paired"));
    let claim_by = paired.payload["claim_by_ms"].clone();
    of_type(&ev, "timer.set")
        .into_iter()
        .find(|t| t.seq > paired.seq && t.payload["fires_at_ms"] == claim_by)
        .unwrap_or_else(|| {
            panic!(
                "no timer from the clock is set for {name}'s claim_by_ms {claim_by}: the \
                 deadline must arrive as a clock event (invariant 11)"
            )
        })
        .clone()
}

/// Deliver the timer as the clock does when it comes due.
fn fire(k: &mut Kernel, timer: &Event) {
    let tx = k.commands();
    tx.send(by_your_leave::kernel::Command::TimerDue { timer: timer.id })
        .unwrap();
    tx.send(by_your_leave::kernel::Command::Shutdown).unwrap();
    k.serve(|_| false).unwrap();
}

#[test]
fn claim_phone_past_claim_by_ms_is_refused_with_the_one_message() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "late", CODE);
    paired(&mut k, "early", "code-early");
    let deadline = claim_deadline(&k, "late");
    fire(&mut k, &deadline);

    let why = refused(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    assert_eq!(why, NO_PAIRING);
    // A pairing whose deadline has not come is still claimed.
    ok(k.handle_human(claim_phone("code-early", &sha256_hex("early session"))));
    let ev = events(&k);
    let claimed = of_type(&ev, "phone.claimed");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].payload["name"], "early");
    // Past its deadline, the pairing stays unclaimed and can be removed
    // (parent #62, Edge cases).
    let p = phones_named(&mut k, "late");
    assert_eq!(p[0]["claimed"], false);
    ok(k.handle_human(unpair_phone("late", "never used")));
}

#[test]
fn every_failed_claim_gives_the_same_message() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "claimed", "code-claimed");
    paired(&mut k, "removed", "code-removed");
    paired(&mut k, "late", "code-late");
    ok(k.handle_human(claim_phone("code-claimed", &sha256_hex("s1"))));
    ok(k.handle_human(unpair_phone("removed", "changed my mind")));
    let deadline = claim_deadline(&k, "late");
    fire(&mut k, &deadline);

    let session = sha256_hex("s2");
    let messages: Vec<String> = ["unknown code", "code-claimed", "code-removed", "code-late"]
        .into_iter()
        .map(|code| refused(k.handle_human(claim_phone(code, &session))))
        .collect();
    assert!(
        messages.iter().all(|m| m == NO_PAIRING),
        "one message for every reason: {messages:?}"
    );
}

// ---------------------------------------------------------------------------
// Behavior: "`claim_phone` with a `session_hash` not 64 lowercase hex →
// refused."
// ---------------------------------------------------------------------------

#[test]
fn claim_phone_with_a_session_hash_not_64_lowercase_hex_is_refused() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    let good = sha256_hex(SESSION);
    let bad = [
        ("upper case", good.to_uppercase()),
        ("63 characters", good[..63].to_owned()),
        ("65 characters", format!("{good}0")),
        ("not hex", format!("{}z", &good[..63])),
        ("the token itself", SESSION.to_owned()),
    ];
    for (why, session_hash) in bad {
        let r = k.handle_human(claim_phone(CODE, &session_hash));
        assert!(
            matches!(r, HumanResponse::Error { .. }),
            "{why}: {session_hash} was accepted: {r:?}"
        );
    }
    assert!(of_type(&events(&k), "phone.claimed").is_empty());
    assert_eq!(phones_named(&mut k, "pixel")[0]["claimed"], false);
}

// ---------------------------------------------------------------------------
// Behavior: "`unpair_phone` for a name not paired, or already removed →
// refused."
// ---------------------------------------------------------------------------

#[test]
fn unpair_phone_for_a_name_not_paired_is_refused() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    refused(k.handle_human(unpair_phone("tablet", "lost it")));
    assert!(of_type(&events(&k), "phone.unpaired").is_empty());
}

#[test]
fn unpair_phone_for_a_name_already_removed_is_refused() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(unpair_phone("pixel", "lost it")));
    refused(k.handle_human(unpair_phone("pixel", "lost it again")));
    assert_eq!(of_type(&events(&k), "phone.unpaired").len(), 1);
}

// ---------------------------------------------------------------------------
// Behavior: "Pairing a name again after its removal → accepted; `phones`
// lists both, the old one `removed`."
// ---------------------------------------------------------------------------

#[test]
fn a_name_paired_again_after_its_removal_is_accepted_and_phones_lists_both() {
    let (_dir, mut k) = fresh();
    paired(&mut k, "pixel", CODE);
    ok(k.handle_human(claim_phone(CODE, &sha256_hex(SESSION))));
    ok(k.handle_human(unpair_phone("pixel", "replaced")));
    ok(k.handle_human(pair_phone("pixel", &sha256_hex("new code"))));
    assert_eq!(of_type(&events(&k), "phone.paired").len(), 2);

    let both = phones_named(&mut k, "pixel");
    assert_eq!(both.len(), 2, "{both:?}");
    let old: Vec<&Value> = both.iter().filter(|p| p["removed"] == true).collect();
    let new: Vec<&Value> = both.iter().filter(|p| p["removed"] == false).collect();
    assert_eq!(old.len(), 1, "{both:?}");
    assert_eq!(new.len(), 1, "{both:?}");
    assert!(
        old[0]["paired_at"].as_i64() <= new[0]["paired_at"].as_i64(),
        "the removed one is the old one: {both:?}"
    );
    assert_eq!(new[0]["claimed"], false);
    // And the new pairing is claimed with its own code.
    ok(k.handle_human(claim_phone("new code", &sha256_hex("new session"))));
}

// ---------------------------------------------------------------------------
// Behavior: "After a kernel restart, `phones` gives the same answer: it is
// read from the log."
// ---------------------------------------------------------------------------

#[test]
fn after_a_kernel_restart_phones_gives_the_same_answer() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), json!([]));
    let mut k = open(dir.path(), &cfg);
    paired(&mut k, "waiting", "code-waiting");
    paired(&mut k, "claimed", "code-claimed");
    paired(&mut k, "gone", "code-gone");
    ok(k.handle_human(claim_phone("code-claimed", &sha256_hex(SESSION))));
    ok(k.handle_human(unpair_phone("gone", "lost it")));
    let before = ok(k.handle_human(phones_request()));
    assert_eq!(before.as_array().map(Vec::len), Some(3), "{before}");
    drop(k);

    let mut k = open(dir.path(), &cfg);
    let after = ok(k.handle_human(phones_request()));
    assert_eq!(after, before);
    // Claims and removals made before the restart still hold.
    refused(k.handle_human(claim_phone("code-claimed", &sha256_hex("again"))));
    refused(k.handle_human(unpair_phone("gone", "again")));
    ok(k.handle_human(claim_phone("code-waiting", &sha256_hex("late but in time"))));
}

// ---------------------------------------------------------------------------
// The command line, against a running kernel.
// ---------------------------------------------------------------------------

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

/// A running kernel on a fresh installation, and its data folder.
fn running() -> (tempfile::TempDir, PathBuf, Killed) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), json!([]));
    bin("byleave-agent");
    let data = dir.path().join("data");
    let kernel = start_kernel(&data, &cfg);
    (dir, data, kernel)
}

fn byleave(args: &[&str], data: &Path) -> std::process::Output {
    Command::new(bin("byleave"))
        .args(args)
        .arg("--data")
        .arg(data)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    ok(human::request(data, request).unwrap())
}

fn paired_events(data: &Path) -> Vec<Value> {
    ask(
        data,
        HumanRequest::SearchLog {
            event_type: Some("phone.paired".into()),
            goal: None,
            text: None,
            after_seq: None,
            before_seq: None,
            limit: None,
        },
    )["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

// Done when: "`byleave pair-phone NAME --code-hash HEX --data DIR
// [--window]` shows the kernel's view and signs with Windows Hello when a
// device is enrolled, as `byleave answer` does; without a device it sends
// the operation unsigned."
#[test]
fn byleave_pair_phone_without_a_device_sends_the_pairing_unsigned() {
    let (_dir, data, _kernel) = running();
    let code_hash = sha256_hex(CODE);
    let out = byleave(&["pair-phone", "pixel", "--code-hash", &code_hash], &data);
    assert!(
        out.status.success(),
        "pair-phone failed: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let logged = paired_events(&data);
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0]["payload"]["name"], "pixel");
    assert_eq!(logged[0]["payload"]["code_hash"], code_hash.as_str());
    let listed = ask(&data, phones_request());
    assert!(
        listed
            .as_array()
            .is_some_and(|ps| ps.iter().any(|p| p["name"] == "pixel")),
        "{listed}"
    );
}

#[test]
fn byleave_pair_phone_refused_by_the_kernel_exits_with_failure() {
    let (_dir, data, _kernel) = running();
    // The command exists and pairs: a refusal below is the kernel's.
    let first = byleave(
        &["pair-phone", "pixel", "--code-hash", &sha256_hex(CODE)],
        &data,
    );
    assert!(
        first.status.success(),
        "pair-phone failed: {}{}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    // The same name again, while it is paired: the kernel refuses it.
    let out = byleave(
        &[
            "pair-phone",
            "pixel",
            "--code-hash",
            &sha256_hex("another code"),
        ],
        &data,
    );
    assert!(!out.status.success(), "a refused pairing is a failure");
    assert_eq!(paired_events(&data).len(), 1);
}

// What the user sees and does: "Its `--window` behaves as for `answer` and
// `release` (D-94)": in a console window of its own, it sends the pairing
// and waits for the owner to read the outcome before the window closes.
#[test]
fn byleave_pair_phone_with_window_pairs_and_waits_for_the_owner() {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let (_dir, data, _kernel) = running();
    let code_hash = sha256_hex(CODE);
    let mut child = Killed(
        Command::new(bin("byleave"))
            .args(["pair-phone", "pixel", "--code-hash", &code_hash, "--data"])
            .arg(&data)
            .arg("--window")
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while paired_events(&data).is_empty() {
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!("pair-phone --window ended ({status}) without pairing");
        }
        assert!(Instant::now() < deadline, "no pairing was logged");
        std::thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(paired_events(&data)[0]["payload"]["name"], "pixel");
    // The window stays until the owner presses Enter.
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        child.0.try_wait().unwrap().is_none(),
        "the window closed before the owner read the outcome"
    );
}

// What the user sees and does: "Usage text gains one line under the
// dashboard's."
#[test]
fn the_usage_text_gains_a_pair_phone_line_under_the_dashboards() {
    let out = Command::new(bin("byleave"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let usage = String::from_utf8_lossy(&out.stderr).to_string();
    let lines: Vec<&str> = usage.lines().collect();
    let dashboard = lines
        .iter()
        .position(|l| l.contains("byleave dashboard"))
        .unwrap_or_else(|| panic!("no dashboard line: {usage}"));
    let pair: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.contains("pair-phone"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(pair.len(), 1, "one line for pair-phone: {usage}");
    assert!(pair[0] > dashboard, "under the dashboard's: {usage}");
    let line = lines[pair[0]];
    for part in ["byleave pair-phone", "NAME", "--code-hash", "--data"] {
        assert!(line.contains(part), "{part} not in {line}");
    }
}

// ---------------------------------------------------------------------------
// Done when: "`policy set phone_idle_days N --global` is accepted and shown by
// `policy`; it is refused per pack. Default 30 `[default]`."
// ---------------------------------------------------------------------------

/// The line of `byleave policy` that names `phone_idle_days`.
fn idle_days_line(data: &Path) -> String {
    let out = byleave(&["policy"], data);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{text}");
    text.lines()
        .find(|l| l.contains("phone_idle_days"))
        .unwrap_or_else(|| panic!("`byleave policy` does not show phone_idle_days:\n{text}"))
        .to_owned()
}

fn has_number(line: &str, n: u64) -> bool {
    line.split(|c: char| !c.is_ascii_digit())
        .any(|w| w == n.to_string())
}

#[test]
fn policy_shows_phone_idle_days_30_by_default() {
    let (_dir, data, _kernel) = running();
    let line = idle_days_line(&data);
    assert!(has_number(&line, 30), "{line}");
}

#[test]
fn policy_set_phone_idle_days_global_is_accepted_and_shown_by_policy() {
    let (_dir, data, _kernel) = running();
    let out = byleave(
        &["policy", "set", "phone_idle_days", "17", "--global"],
        &data,
    );
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let line = idle_days_line(&data);
    assert!(has_number(&line, 17), "{line}");
    assert!(!has_number(&line, 30), "{line}");
}

#[test]
fn policy_set_phone_idle_days_per_pack_is_refused() {
    let (_dir, data, _kernel) = running();
    // The key exists: set globally, it is accepted.
    let global = byleave(
        &["policy", "set", "phone_idle_days", "17", "--global"],
        &data,
    );
    assert!(
        global.status.success(),
        "{}{}",
        String::from_utf8_lossy(&global.stdout),
        String::from_utf8_lossy(&global.stderr)
    );
    // Per pack, it is refused, and the global value stands.
    let out = byleave(
        &["policy", "set", "phone_idle_days", "5", "--pack", "notes"],
        &data,
    );
    assert!(!out.status.success(), "set per pack was accepted");
    let line = idle_days_line(&data);
    assert!(has_number(&line, 17), "{line}");
    assert!(!has_number(&line, 5), "{line}");
}
