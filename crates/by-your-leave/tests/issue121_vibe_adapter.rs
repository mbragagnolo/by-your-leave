//! Functional tests for issue #121: the `byleave-model-vibe` adapter skeleton
//! (part 3 of #117) — the outer protocol, the initial-settings validation, the
//! fixed `byleave/vibe` credential and its `set-key` command. Written from the
//! brief alone, before the build.
//!
//! The crate does not exist yet and this stage writes no production code, so
//! these tests live beside the kernel's other cross-crate driver tests (B-13:
//! "the kernel's tests build the other binaries through cargo before using
//! them"; see `d77_network_declarations.rs`): they build `byleave-model-vibe`
//! through cargo and drive the real binary as the kernel does — one
//! `AdapterCall` JSON line on stdin, one `AdapterReply` JSON line on stdout.
//! Every test fails today because the crate is missing.
//!
//! No Python, no network, no real credential: stand-ins and obviously fake
//! keys only (#117's no-spend gate). Tests that touch the one fixed credential
//! entry refuse to run when a real `byleave/vibe` entry exists, and delete
//! what they store.
//!
//! Run alone: `cargo test -p by-your-leave --test issue121_vibe_adapter`

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES, Message, ModelRequest,
    PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The fixed credential target of this adapter (brief: "[default] fixed
/// Windows Credential Manager target `byleave/vibe` for the single dedicated
/// Mistral key").
const CREDENTIAL: &str = "byleave/vibe";

/// Obviously fake keys: never real ones.
const FAKE_KEY: &str = "sk-fake-issue121-not-a-real-key";
const FAKE_KEY_WIDE: &str = "sk-fake-issue121-cmdkey-not-a-real-key";

/// How long a call may take before the test kills the adapter: the brief
/// requires bounded replies, so a hang is a failure.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Tests that run the adapter share the one fixed credential entry, so they
/// run one at a time.
static ENTRY: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    ENTRY.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Building and driving the real binary, as the kernel does (B-13).
// ---------------------------------------------------------------------------

/// The built `byleave-model-vibe` executable. Today the crate does not exist,
/// so this panics with cargo's own error: every test fails because the feature
/// is missing.
fn adapter_exe() -> PathBuf {
    static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match EXE.get_or_init(build_adapter) {
        Ok(p) => p.clone(),
        Err(e) => panic!("{e}"),
    }
}

fn build_adapter() -> Result<PathBuf, String> {
    let out = Command::new(env!("CARGO"))
        .args([
            "build",
            "-p",
            "by-your-leave-model-vibe",
            "--message-format=json",
        ])
        .output()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "could not build byleave-model-vibe (the crate of issue #121 does not exist yet): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["reason"] == "compiler-artifact" && v["target"]["name"] == "byleave-model-vibe" {
            if let Some(exe) = v["executable"].as_str() {
                return Ok(PathBuf::from(exe));
            }
        }
    }
    Err("cargo built no byleave-model-vibe executable".into())
}

struct Output {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// Run `byleave-model-vibe` with `args` and `input` on stdin, killing it if it
/// gives no reply within `timeout`.
fn run_adapter(args: &[&str], input: &[u8], timeout: Duration) -> Output {
    let input = input.to_vec();
    let mut child = Command::new(adapter_exe())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn byleave-model-vibe");
    let mut stdin = child.stdin.take().expect("piped");
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(s) = child.try_wait().expect("try_wait") {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = writer.join();
            panic!("byleave-model-vibe gave no reply within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = writer.join();
    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .stdout
        .take()
        .expect("piped")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    child
        .stderr
        .take()
        .expect("piped")
        .read_to_string(&mut stderr)
        .expect("read stderr");
    Output {
        status,
        stdout,
        stderr,
    }
}

/// The single `AdapterReply` line the brief requires on stdout, and nothing
/// else.
fn one_reply(out: &Output) -> AdapterReply {
    let text = out.stdout.trim_end_matches(['\r', '\n', ' ']);
    assert!(
        !text.is_empty(),
        "no reply on stdout; stderr: {:?}",
        out.stderr
    );
    assert_eq!(
        text.lines().count(),
        1,
        "expected exactly one AdapterReply line on stdout, got: {:?}",
        out.stdout
    );
    serde_json::from_str(text)
        .unwrap_or_else(|e| panic!("stdout is not one AdapterReply JSON line: {e}; got: {text:?}"))
}

fn expect_error(reply: AdapterReply) -> AdapterError {
    match reply {
        AdapterReply::Error { error } => error,
        AdapterReply::Ok { .. } => panic!("expected an error reply, got Ok: {reply:?}"),
    }
}

// ---------------------------------------------------------------------------
// The call, as the kernel writes it.
// ---------------------------------------------------------------------------

fn call_line(protocol: u32, settings: Value) -> Vec<u8> {
    let call = AdapterCall {
        protocol,
        settings,
        request: ModelRequest {
            system: "Be brief.".into(),
            messages: vec![Message {
                role: Speaker::User,
                content: "List the files.".into(),
                breaks: vec![],
            }],
            output_schema: Some(json!({ "type": "object" })),
        },
    };
    format!(
        "{}\n",
        serde_json::to_string(&call).expect("serialize the call")
    )
    .into_bytes()
}

/// The brief's documented initial settings [default], with a short timeout so
/// a call that wrongly launches something cannot hang the test.
fn valid_settings(python: &str) -> Value {
    json!({
        "model": "mistral-large-4-0",
        "max_tokens": 4096,
        "python": python,
        "timeout_s": 5
    })
}

/// An absolute, existing interpreter path that is harmless if a call wrongly
/// starts it: the adapter binary itself.
fn adapter_python() -> String {
    adapter_exe().display().to_string()
}

/// A stand-in "python" that leaves a marker file if it is ever started: the
/// brief requires bad calls to fail "without starting Python". (If the
/// adapter tried to start it, the marker appears; if the start itself fails,
/// the error kind is not `settings` either way.)
struct Canary {
    _dir: tempfile::TempDir,
    marker: PathBuf,
    python: String,
}

impl Canary {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("HELPER-STARTED");
        let bat = dir.path().join("canary-python.bat");
        std::fs::write(
            &bat,
            format!("@echo off\r\necho started > \"{}\"\r\n", marker.display()),
        )
        .expect("write the canary");
        Canary {
            _dir: dir,
            marker,
            python: bat.display().to_string(),
        }
    }

    fn assert_not_started(&self) {
        assert!(
            !self.marker.exists(),
            "the helper was started for a call that must not start it"
        );
    }
}

// ---------------------------------------------------------------------------
// The one fixed credential entry, guarded and deleted by RAII. These tests
// never touch a real credential: they refuse to run when one exists.
// ---------------------------------------------------------------------------

struct EntryGuard;

impl EntryGuard {
    fn assert_absent() -> Self {
        #[cfg(windows)]
        if win::read_entry(CREDENTIAL).is_ok() {
            panic!(
                "a `{CREDENTIAL}` entry already exists; these tests never touch a real \
                 credential — remove it, or run where none exists"
            );
        }
        EntryGuard
    }
}

impl Drop for EntryGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        win::delete_entry(CREDENTIAL);
    }
}

#[cfg(windows)]
mod win {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// The entry's type, persist flag and blob.
    pub fn read_entry(target: &str) -> Result<(u32, u32, Vec<u8>), String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                .to_vec();
            let out = (c.Type.0, c.Persist.0, blob);
            CredFree(cred as *const _);
            Ok(out)
        }
    }

    /// Write `blob` as a generic, local-machine entry, as `cmdkey /generic`
    /// does (UTF-16LE).
    pub fn write_entry(target: &str, blob: &[u8]) -> Result<(), String> {
        let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let mut blob = blob.to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: windows::Win32::Security::Credentials::CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0).map_err(|e| e.message()) }
    }

    pub fn delete_entry(target: &str) {
        unsafe {
            let _ = CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None);
        }
    }
}

// ---------------------------------------------------------------------------
// The outer protocol and the initial-settings validation.
// ---------------------------------------------------------------------------

/// Done when: "Malformed JSON and invalid initial settings return bounded
/// `settings` errors; an unsupported protocol returns a bounded `protocol`
/// error … None of these starts Python."
#[test]
fn malformed_json_is_a_bounded_settings_error() {
    let _lock = lock();
    let out = run_adapter(&[], b"this is not json\n", TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
}

/// Done when: "Malformed JSON and invalid initial settings return bounded
/// `settings` errors; an unsupported protocol returns a bounded `protocol`
/// error, matching the existing adapters (`by-your-leave-model-chat`,
/// `by-your-leave-model-claude-code`). None of these starts Python."
#[test]
fn an_unsupported_protocol_is_a_bounded_protocol_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let canary = Canary::new();
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION + 1, valid_settings(&canary.python)),
        TIMEOUT,
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "protocol", "{err:?}");
    canary.assert_not_started();
}

/// Done when: "`model`, `max_tokens`, and `python` are required" (initial
/// settings).
#[test]
fn a_call_without_model_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let mut settings = valid_settings(&adapter_python());
    settings.as_object_mut().expect("object").remove("model");
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
}

/// Done when: "`model`, `max_tokens`, and `python` are required" (initial
/// settings).
#[test]
fn a_call_without_max_tokens_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let mut settings = valid_settings(&adapter_python());
    settings
        .as_object_mut()
        .expect("object")
        .remove("max_tokens");
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
}

/// Done when: "`model`, `max_tokens`, and `python` are required" (initial
/// settings).
#[test]
fn a_call_without_python_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let mut settings = valid_settings(&adapter_python());
    settings.as_object_mut().expect("object").remove("python");
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
}

/// Done when: "`timeout_s` … when present must be an integer in 1..=3600" —
/// zero and negatives are outside the named range.
#[test]
fn a_non_positive_timeout_s_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let canary = Canary::new();
    for timeout_s in [0i64, -5] {
        let mut settings = valid_settings(&canary.python);
        settings["timeout_s"] = json!(timeout_s);
        let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
        let err = expect_error(one_reply(&out));
        assert_eq!(err.kind, "settings", "timeout_s {timeout_s}: {err:?}");
        canary.assert_not_started();
    }
}

/// Done when: "`timeout_s` … when present must be an integer in 1..=3600".
/// The brief now names the bound, so the test rejects the first value above
/// it (3601) as well as a value no bound admits (2^40 seconds).
#[test]
fn a_timeout_s_above_3600_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let canary = Canary::new();
    for timeout_s in [3601i64, 1i64 << 40] {
        let mut settings = valid_settings(&canary.python);
        settings["timeout_s"] = json!(timeout_s);
        let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
        let err = expect_error(one_reply(&out));
        assert_eq!(err.kind, "settings", "timeout_s {timeout_s}: {err:?}");
        canary.assert_not_started();
    }
}

/// Done when: "`timeout_s` … when present must be an integer in 1..=3600" —
/// a non-integer is not in the named range.
#[test]
fn a_non_integer_timeout_s_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let canary = Canary::new();
    let mut settings = valid_settings(&canary.python);
    settings["timeout_s"] = json!(1.5);
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
    canary.assert_not_started();
}

/// Done when: the launcher boundary "specifies … an absolute `settings.python`"
/// (and "[default] `settings.python` names an absolute pinned interpreter").
#[test]
fn a_relative_python_path_is_a_bounded_settings_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let settings = valid_settings("python.exe");
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "settings", "{err:?}");
}

/// Done when: "The outer program reads at most the protocol's line limit … and
/// writes exactly one `AdapterReply` line."
#[test]
fn an_over_long_line_gets_exactly_one_bounded_error_reply() {
    let _lock = lock();
    // One mebibyte over MAX_LINE_BYTES, with no newline.
    let input = vec![b'x'; MAX_LINE_BYTES + 1024 * 1024];
    let out = run_adapter(&[], &input, Duration::from_secs(120));
    let reply = one_reply(&out);
    assert!(
        matches!(reply, AdapterReply::Error { .. }),
        "an over-long line is an error reply: {reply:?}"
    );
}

/// Behavior: "Kernel → `byleave-model-vibe`: one `AdapterCall` JSON line;
/// adapter → kernel: one `AdapterReply` JSON line."
#[test]
fn a_well_formed_call_gets_exactly_one_adapter_reply_line() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION, valid_settings(&adapter_python())),
        TIMEOUT,
    );
    let _reply = one_reply(&out);
}

// ---------------------------------------------------------------------------
// `set-key` and the fixed credential entry.
// ---------------------------------------------------------------------------

/// Done when: "`set-key` is handled without starting Python. It reads a
/// trimmed nonempty key from stdin, capped at 64 KiB, and stores UTF-8 in
/// Windows Credential Manager as `byleave/vibe`, `CRED_TYPE_GENERIC`,
/// `CRED_PERSIST_LOCAL_MACHINE`." Behavior: the credential never appears in
/// "`AdapterReply`, or stderr".
#[cfg(windows)]
#[test]
fn set_key_stores_the_fixed_entry_as_utf8_generic_local_machine() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let out = run_adapter(
        &["set-key"],
        format!("  {FAKE_KEY}  \r\n").as_bytes(),
        TIMEOUT,
    );
    assert!(out.status.success(), "set-key failed: {}", out.stderr);
    let (ty, persist, blob) = win::read_entry(CREDENTIAL).expect("the entry set-key stored");
    assert_eq!(
        ty,
        windows::Win32::Security::Credentials::CRED_TYPE_GENERIC.0,
        "CRED_TYPE_GENERIC"
    );
    assert_eq!(
        persist,
        windows::Win32::Security::Credentials::CRED_PERSIST_LOCAL_MACHINE.0,
        "CRED_PERSIST_LOCAL_MACHINE"
    );
    assert_eq!(
        blob,
        FAKE_KEY.as_bytes(),
        "the trimmed key, stored as UTF-8"
    );
    assert!(
        !out.stdout.contains(FAKE_KEY) && !out.stderr.contains(FAKE_KEY),
        "the key never appears in set-key's output"
    );
}

/// Done when: "It reads a trimmed nonempty key from stdin" — an empty or
/// blank key is rejected and nothing is stored.
#[cfg(windows)]
#[test]
fn set_key_rejects_an_empty_or_blank_key() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    for input in ["", "   \r\n"] {
        let out = run_adapter(&["set-key"], input.as_bytes(), TIMEOUT);
        assert!(!out.status.success(), "input {input:?} was accepted");
        assert!(
            win::read_entry(CREDENTIAL).is_err(),
            "input {input:?} stored an entry"
        );
    }
}

/// Done when: "capped at 64 KiB" and "Credential tests … cover …
/// empty/input-too-long rejection": 64 KiB + 1 byte of input is rejected and
/// stores nothing.
///
/// Corrected 2026-12-22 (implement, #121): the first half asserted that a
/// 64 KiB key is stored, but Windows Credential Manager refuses a generic
/// entry's blob over CRED_MAX_CREDENTIAL_BLOB_SIZE (2560 bytes) — CredWriteW
/// fails with "The stub received bad data" (verified on this machine: 2560
/// bytes stores, 2561 does not), so no implementation can store 64 KiB as
/// the brief's fixed CRED_TYPE_GENERIC entry. The brief's 64 KiB is an
/// input cap, and a key the store refuses is a set-key failure (nonzero
/// exit, message on stderr), which the brief allows. The acceptance half
/// now uses the largest blob the store takes; the 64 KiB input is asserted
/// to fail at the store and store nothing.
#[cfg(windows)]
#[test]
fn set_key_caps_the_key_at_64_kib() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    // The largest blob the store takes for a generic entry: stored whole.
    let exact =
        vec![b'a'; windows::Win32::Security::Credentials::CRED_MAX_CREDENTIAL_BLOB_SIZE as usize];
    let out = run_adapter(&["set-key"], &exact, TIMEOUT);
    assert!(
        out.status.success(),
        "a key within the store's limit is stored: {}",
        out.stderr
    );
    let (_, _, blob) = win::read_entry(CREDENTIAL).expect("the key stored");
    assert_eq!(blob, exact, "the whole key");
    win::delete_entry(CREDENTIAL);

    // Within the 64 KiB input cap but over the store's limit: the store
    // refuses it, set-key fails, and nothing is stored.
    let over_store = vec![b'a'; 64 * 1024];
    let out = run_adapter(&["set-key"], &over_store, TIMEOUT);
    assert!(!out.status.success(), "a 64 KiB key was stored");
    assert!(
        win::read_entry(CREDENTIAL).is_err(),
        "the over-large key stored an entry"
    );

    // Over the 64 KiB input cap: rejected, nothing stored.
    let too_long = vec![b'a'; 64 * 1024 + 1];
    let out = run_adapter(&["set-key"], &too_long, TIMEOUT);
    assert!(!out.status.success(), "64 KiB + 1 byte was accepted");
    assert!(
        win::read_entry(CREDENTIAL).is_err(),
        "the over-long input stored an entry"
    );
}

/// Done when: "A well-formed call in this part validates settings and reads
/// the `byleave/vibe` entry while building the launch spec; a missing entry
/// returns a bounded `credential` error (repo convention)." Behavior:
/// "Credential flow: Windows Credential Manager → Rust adapter → dedicated
/// variable to the helper only."
#[cfg(windows)]
#[test]
fn a_call_without_the_stored_key_fails_with_a_credential_error() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION, valid_settings(&adapter_python())),
        TIMEOUT,
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "credential", "{err:?}");
}

/// Done when: "`timeout_s` is optional, defaults to 120 when absent" — a call
/// without `timeout_s` is accepted as well-formed: settings validation passes
/// (the failure is the missing `byleave/vibe` entry, past settings — see the
/// well-formed-call line above), and no helper starts.
#[cfg(windows)]
#[test]
fn a_call_without_timeout_s_is_accepted_as_well_formed() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let canary = Canary::new();
    let mut settings = valid_settings(&canary.python);
    settings
        .as_object_mut()
        .expect("object")
        .remove("timeout_s");
    let out = run_adapter(&[], &call_line(PROTOCOL_VERSION, settings), TIMEOUT);
    let err = expect_error(one_reply(&out));
    assert_eq!(
        err.kind, "credential",
        "settings without timeout_s are well-formed (default 120); the failure \
         is the missing entry, past settings: {err:?}"
    );
    canary.assert_not_started();
}

/// Done when: "Credential tests … cover round trip": the key `set-key` stores
/// is the key a call reads. Done when: "A well-formed call in this part
/// validates settings and reads the `byleave/vibe` entry while building the
/// launch spec" — what the call returns beyond the credential read belongs to
/// #122, so the test asserts only that the failure is past the credential and
/// that the key is never serialized.
#[cfg(windows)]
#[test]
fn a_key_stored_by_set_key_is_read_by_a_call() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let stored = run_adapter(&["set-key"], format!("{FAKE_KEY}\n").as_bytes(), TIMEOUT);
    assert!(stored.status.success(), "set-key failed: {}", stored.stderr);
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION, valid_settings(&adapter_python())),
        TIMEOUT,
    );
    let err = expect_error(one_reply(&out));
    assert_ne!(
        err.kind, "credential",
        "the stored key was read; the failure is past the credential: {err:?}"
    );
    assert!(
        !out.stdout.contains(FAKE_KEY) && !out.stderr.contains(FAKE_KEY),
        "the key is never serialized into the reply or stderr"
    );
}

/// Done when: "Reads accept UTF-8 and UTF-16LE, including `cmdkey` entries."
#[cfg(windows)]
#[test]
fn a_cmdkey_style_utf16le_entry_is_read_by_a_call() {
    let _lock = lock();
    let _guard = EntryGuard::assert_absent();
    let wide: Vec<u8> = FAKE_KEY_WIDE
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    win::write_entry(CREDENTIAL, &wide).expect("write the cmdkey-style entry");
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION, valid_settings(&adapter_python())),
        TIMEOUT,
    );
    let err = expect_error(one_reply(&out));
    assert_ne!(
        err.kind, "credential",
        "the UTF-16LE entry was read; the failure is past the credential: {err:?}"
    );
    assert!(
        !out.stdout.contains(FAKE_KEY_WIDE) && !out.stderr.contains(FAKE_KEY_WIDE),
        "the key is never serialized into the reply or stderr"
    );
}

/// Done when: "Non-Windows returns the explicit unsupported-store error
/// required by D-26."
#[cfg(not(windows))]
#[test]
fn set_key_on_non_windows_returns_the_unsupported_store_error() {
    let out = run_adapter(&["set-key"], FAKE_KEY.as_bytes(), TIMEOUT);
    assert!(!out.status.success(), "set-key fails off Windows");
    let text = format!("{}{}", out.stdout, out.stderr).to_lowercase();
    assert!(
        text.contains("only implemented on windows"),
        "the D-26 unsupported-store error: {text}"
    );

    // A call reads the credential and fails the same way.
    let out = run_adapter(
        &[],
        &call_line(PROTOCOL_VERSION, valid_settings(&adapter_python())),
        TIMEOUT,
    );
    let err = expect_error(one_reply(&out));
    assert_eq!(err.kind, "credential", "{err:?}");
    assert!(
        err.message.to_lowercase().contains("windows"),
        "the D-26 unsupported-store error: {err:?}"
    );
}
