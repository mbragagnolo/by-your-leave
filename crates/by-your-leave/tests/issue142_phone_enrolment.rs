//! Functional tests for issue #142, part 3 of #139: the kernel's side of
//! enrolling the phone's key. The brief expects no kernel change
//! (`EnrolDevice` and `RevokeDevice` exist), so these hold the kernel to
//! what the phone needs of it: a phone's key, RSA-2048 signing
//! RSASSA-PKCS1-v1_5 over SHA-256, enrolled as a later device by a
//! signature from the first, its signatures checked by the kernel's own
//! check (`signing.rs`), its revocation, and pairing left as it was.
//! Written from the brief alone, before the build.
//!
//! The phone's key is a software key of the same kind, `tests/keys/
//! device_b.der`, as the brief says ("a test that signs with a software key
//! of the same kind"); the desktop's is `device_a.der`, and the phone's new
//! key, when a fingerprint takes over, `device_c.der`. They run the real
//! kernel in process through `handle_human_from`, the entry the human
//! channel uses once it knows the caller, as `chat_c4_phones.rs` does. The
//! keys are files: no Windows Credential Manager entry is read or made.
//! Windows only (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use by_your_leave::signing;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    // Beside the workspace's other programs: `target/tmp`'s sibling for
    // this profile.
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

/// One pack, `notes`, on a scripted model, and a model client `chat`.
fn setup(root: &Path) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": "NOTES-WRITER",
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
            }
        },
        "clients": [{ "name": "chat", "account": human::current_user_sid().unwrap() }]
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

/// A kernel on a fresh installation.
fn fresh() -> (tempfile::TempDir, Kernel) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let config = Config::load(&cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    let k = Kernel::open(&dir.path().join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

/// The desktop's device, enrolled first.
fn desktop() -> Device {
    key("desktop", include_bytes!("keys/device_a.der"))
}

/// The phone's key, as the app makes it in the keystore: RSA-2048,
/// RSASSA-PKCS1-v1_5 over SHA-256. Its device is named for the phone's
/// pairing, `pixel`.
fn phone() -> Device {
    key("pixel", include_bytes!("keys/device_b.der"))
}

/// The phone's new key, of the same kind, under the same name: the key the
/// app makes when a fingerprint added later takes over from a key the
/// screen lock unlocks.
fn phones_new_key() -> Device {
    key("pixel", include_bytes!("keys/device_c.der"))
}

impl Device {
    /// RSASSA-PKCS1-v1_5 over SHA-256 of the statement's UTF-8 bytes, in
    /// hex: what the phone's keystore key gives for `SHA256withRSA`.
    fn sign(&self, statement: &str) -> String {
        hex(&self.key.sign(statement.as_bytes()).to_bytes())
    }
}

/// Prepare `request` as `signer` from `elevation`, sign the statement and
/// send the signature.
fn signed_as(
    k: &mut Kernel,
    elevation: Elevation,
    request: HumanRequest,
    signer: &Device,
) -> HumanResponse {
    let p = ok(k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: signer.name.into(),
        },
    ));
    let challenge = p["challenge"].as_str().unwrap().to_owned();
    let statement = p["statement"].as_str().unwrap().to_owned();
    k.handle_human_from(
        elevation,
        HumanRequest::Signed {
            challenge,
            signature: signer.sign(&statement),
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

/// `EnrolDevice { name, public_key }` for the phone, signed by the desktop
/// from a caller that is not elevated: what `byleave` sends once the owner
/// confirms with Windows Hello.
fn enrol_phone(k: &mut Kernel, desk: &Device, phone: &Device) -> HumanResponse {
    signed_as(
        k,
        Elevation::No,
        HumanRequest::EnrolDevice {
            name: phone.name.into(),
            public_key: phone.public.clone(),
            recover: false,
        },
        desk,
    )
}

fn devices(k: &mut Kernel) -> Vec<Value> {
    let r = ok(k.handle_human(HumanRequest::Devices));
    r.as_array()
        .unwrap_or_else(|| panic!("`devices` gives a list: {r}"))
        .clone()
}

fn device_named(k: &mut Kernel, name: &str) -> Option<Value> {
    devices(k).into_iter().find(|d| d["name"] == json!(name))
}

// ---------------------------------------------------------------------------
// Build notes, "Kernel tests": "an end-to-end test enrols a software RSA key
// as a second device, signed by a first test device." Done when, "Enrolling":
// "`byleave` [...] signs `EnrolDevice { name, public_key }` with Windows
// Hello, and the kernel's `Devices` read lists the phone's device."
// ---------------------------------------------------------------------------

#[test]
fn the_phones_key_enrolled_as_a_second_device_signed_by_the_first_is_listed_by_devices() {
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &phone));
    let pixel = device_named(&mut k, "pixel").expect("`devices` lists the phone's device");
    assert!(pixel["revoked"].is_null(), "{pixel}");
    // The kernel knows the key by the SHA-256 of its DER encoding: the very
    // key the phone offered.
    let der = signing::unhex(&phone.public).unwrap();
    assert_eq!(pixel["key"], json!(hex(&Sha256::digest(&der))), "{pixel}");
}

#[test]
fn the_phones_key_signed_by_itself_alone_is_not_enrolled() {
    // A later device is enrolled only with a signature from an enrolled one
    // (FR-DEV-3): the phone cannot enrol itself.
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    let p = k.handle_human_from(
        Elevation::No,
        HumanRequest::Prepare {
            request: Box::new(HumanRequest::EnrolDevice {
                name: phone.name.into(),
                public_key: phone.public.clone(),
                recover: false,
            }),
            device: phone.name.into(),
        },
    );
    if let HumanResponse::Ok { result } = p {
        let challenge = result["challenge"].as_str().unwrap().to_owned();
        let statement = result["statement"].as_str().unwrap().to_owned();
        refused(k.handle_human_from(
            Elevation::No,
            HumanRequest::Signed {
                challenge,
                signature: phone.sign(&statement),
            },
        ));
    }
    assert!(device_named(&mut k, "pixel").is_none());
}

// ---------------------------------------------------------------------------
// Done when, "A key that signs": "a signature from the phone's key over a
// statement verifies with the kernel's own check (`signing.rs`). This is
// shown by a test that signs with a software key of the same kind."
// ---------------------------------------------------------------------------

#[test]
fn a_signature_by_the_phones_key_over_a_statement_verifies_with_the_kernels_check() {
    let phone = phone();
    let statement = format!(
        "{}\nrelease_kill_switch\nreason: go on",
        signing::STATEMENT_PURPOSE
    );
    signing::verify(&phone.public, &statement, &phone.sign(&statement))
        .unwrap_or_else(|e| panic!("the phone's signature does not verify: {e}"));
    // And over any other statement it does not.
    let other = format!("{statement}!");
    assert!(signing::verify(&phone.public, &other, &phone.sign(&statement)).is_err());
}

#[test]
fn once_enrolled_the_phones_signature_is_taken_by_the_kernel() {
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &phone));
    ok(k.handle_human(HumanRequest::EngageKillSwitch {
        reason: "stop".into(),
    }));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::ReleaseKillSwitch {
            reason: "go on".into(),
        },
        &phone,
    ));
}

// ---------------------------------------------------------------------------
// Behavior, "Revoking from the desktop": "the device is revoked with `byleave
// devices revoke`, or through removal's hand-over. Both are signed. The last
// device can't be revoked (D-65)." "Revocation and pairing: a revoked phone
// stays paired and read-only."
// ---------------------------------------------------------------------------

#[test]
fn the_phones_device_revoked_signed_by_the_desktop_is_listed_revoked() {
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &phone));
    let revoke = || HumanRequest::RevokeDevice {
        name: "pixel".into(),
        reason: "removed from the dashboard".into(),
    };
    // Unsigned, it is refused.
    refused(k.handle_human(revoke()));
    ok(signed_as(&mut k, Elevation::No, revoke(), &desk));
    let pixel = device_named(&mut k, "pixel").expect("revoked devices are listed too");
    assert!(!pixel["revoked"].is_null(), "{pixel}");
    // Its signatures are refused from now on.
    ok(k.handle_human(HumanRequest::EngageKillSwitch {
        reason: "stop".into(),
    }));
    let p = k.handle_human_from(
        Elevation::No,
        HumanRequest::Prepare {
            request: Box::new(HumanRequest::ReleaseKillSwitch {
                reason: "go on".into(),
            }),
            device: "pixel".into(),
        },
    );
    if let HumanResponse::Ok { result } = p {
        let challenge = result["challenge"].as_str().unwrap().to_owned();
        let statement = result["statement"].as_str().unwrap().to_owned();
        refused(k.handle_human_from(
            Elevation::No,
            HumanRequest::Signed {
                challenge,
                signature: phone.sign(&statement),
            },
        ));
    }
}

#[test]
fn the_last_device_cannot_be_revoked() {
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &phone));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::RevokeDevice {
            name: "desktop".into(),
            reason: "replaced".into(),
        },
        &phone,
    ));
    // `pixel` is the last device now.
    refused(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::RevokeDevice {
            name: "pixel".into(),
            reason: "lost".into(),
        },
        &phone,
    ));
    let pixel = device_named(&mut k, "pixel").unwrap();
    assert!(pixel["revoked"].is_null(), "{pixel}");
}

#[test]
fn a_phone_whose_device_is_revoked_stays_paired() {
    let (_dir, mut k) = fresh();
    let (desk, phone) = (desktop(), phone());
    enrol_first(&mut k, &desk);
    // `pixel` paired and claimed, as the desktop's "Add a phone" does.
    let code = "4f9c2a1e-7b3d-4e8f-9a6b-2c1d0e5f7a83";
    let code_hash = hex(&Sha256::digest(code.as_bytes()));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::PairPhone {
            name: "pixel".into(),
            code_hash,
        },
        &desk,
    ));
    let session_hash = hex(&Sha256::digest(b"pixel-session"));
    let claim: HumanRequest = serde_json::from_value(
        json!({ "op": "claim_phone", "code": code, "session_hash": session_hash }),
    )
    .unwrap();
    ok(k.handle_human(claim));
    ok(enrol_phone(&mut k, &desk, &phone));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::RevokeDevice {
            name: "pixel".into(),
            reason: "lost".into(),
        },
        &desk,
    ));
    let phones = ok(k.handle_human(HumanRequest::Phones));
    let pixel = phones
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == json!("pixel"))
        .unwrap_or_else(|| panic!("no pixel in {phones}"));
    assert_eq!(pixel["claimed"], json!(true), "{pixel}");
    assert_eq!(pixel["removed"], json!(false), "still paired: {pixel}");
}

// ---------------------------------------------------------------------------
// Behavior, "The key's settings": "**A fingerprint added later** to a phone
// whose key uses the screen lock: Settings says so and offers to make a new
// key, so the fingerprint takes over. The new key is enrolled again on the
// computer, after the old device is revoked."
// ---------------------------------------------------------------------------

/// The SHA-256 of a device's DER public key, as `devices` names its key.
fn kernel_key(d: &Device) -> Value {
    json!(hex(&Sha256::digest(signing::unhex(&d.public).unwrap())))
}

#[test]
fn after_the_phones_device_is_revoked_its_new_key_is_enrolled_under_the_same_name() {
    let (_dir, mut k) = fresh();
    let (desk, old, new) = (desktop(), phone(), phones_new_key());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &old));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::RevokeDevice {
            name: "pixel".into(),
            reason: "a fingerprint takes over".into(),
        },
        &desk,
    ));
    ok(enrol_phone(&mut k, &desk, &new));
    let listed: Vec<Value> = devices(&mut k)
        .into_iter()
        .filter(|d| d["name"] == json!("pixel"))
        .collect();
    let unrevoked: Vec<&Value> = listed.iter().filter(|d| d["revoked"].is_null()).collect();
    assert_eq!(
        unrevoked.len(),
        1,
        "one `pixel` device in force: {listed:?}"
    );
    assert_eq!(unrevoked[0]["key"], kernel_key(&new), "{listed:?}");
    // The new key signs for the phone from now on.
    ok(k.handle_human(HumanRequest::EngageKillSwitch {
        reason: "stop".into(),
    }));
    ok(signed_as(
        &mut k,
        Elevation::No,
        HumanRequest::ReleaseKillSwitch {
            reason: "go on".into(),
        },
        &new,
    ));
}

#[test]
fn before_the_old_device_is_revoked_the_phones_new_key_is_refused() {
    // "after the old device is revoked": while it is in force, a second key
    // under the phone's name is refused, and the old key stays the phone's.
    let (_dir, mut k) = fresh();
    let (desk, old, new) = (desktop(), phone(), phones_new_key());
    enrol_first(&mut k, &desk);
    ok(enrol_phone(&mut k, &desk, &old));
    refused(enrol_phone(&mut k, &desk, &new));
    let listed: Vec<Value> = devices(&mut k)
        .into_iter()
        .filter(|d| d["name"] == json!("pixel"))
        .collect();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["key"], kernel_key(&old), "{listed:?}");
    assert!(listed[0]["revoked"].is_null(), "{listed:?}");
}
