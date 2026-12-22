//! Model adapter for Mistral Vibe's embeddable Python harness (#117, #121):
//! the proven generic `execute_utility_completion` path, run as its own
//! process, one call each (D-27). It speaks the same adapter protocol as the
//! other model adapters: one `AdapterCall` line in, one `AdapterReply` line
//! out.
//!
//! - `byleave-model-vibe` answers one call.
//! - `byleave-model-vibe set-key` reads the Mistral key on stdin and stores
//!   it in Windows Credential Manager as `byleave/vibe` (#121).
//!
//! Settings (from the model binding):
//! `{ "model": "mistral-large-4-0", "max_tokens": 4096,
//!   "python": "<absolute-pinned-python>", "timeout_s": 120 }`.
//! `model`, `max_tokens` and `python` are required; `python` is an absolute
//! pinned interpreter whose `requirements.lock` is installed beforehand,
//! never at call time. `max_tokens` is an integer in 1..=262144. `timeout_s`
//! is optional, defaults to 120, and when present is an integer in 1..=3600.
//!
//! **This part (#121) is the skeleton.** It validates the call, reads the
//! `byleave/vibe` credential and builds the launch spec behind an injected
//! runner; the helper launch and the completion call land in #122. No real
//! model call or provider network is authorized (#117's no-spend gate).

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, MAX_LINE_BYTES, check_protocol,
};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("set-key") {
        std::process::exit(match set_key() {
            Ok(()) => {
                println!("stored in Windows Credential Manager as `{CREDENTIAL}`");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    let mut line = String::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line);
    let reply = reply_for(&line);
    let _ = writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string(&reply).unwrap()
    );
}

fn fail(
    kind: &str,
    message: String,
    provider_request: Option<Value>,
    provider_response: Option<Value>,
    latency_ms: u64,
) -> AdapterReply {
    AdapterReply::Error {
        error: AdapterError {
            kind: kind.into(),
            message,
            provider_request,
            provider_response,
            latency_ms,
        },
    }
}

/// The one reply for the one call line read: parse it, check its protocol,
/// then answer the call.
fn reply_for(line: &str) -> AdapterReply {
    match serde_json::from_str::<AdapterCall>(line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => call_api(&call),
            Err(e) => fail("protocol", e, None, None, 0),
        },
        Err(e) => fail("settings", format!("bad call: {e}"), None, None, 0),
    }
}

/// Answer one call: validate the initial settings, read the `byleave/vibe`
/// credential, build the launch spec, and answer. This part (#121) stops
/// after building the spec: the settled reply is a bounded `unsupported`
/// error naming #122, with the spec shown sanitized; the helper launch and
/// the completion call land in #122.
fn call_api(call: &AdapterCall) -> AdapterReply {
    let settings = match Settings::from_value(&call.settings) {
        Ok(s) => s,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    let key = match credential::read(CREDENTIAL) {
        Ok(k) => k,
        Err(e) => {
            return fail(
                "credential",
                format!(
                    "no API key in Windows Credential Manager entry `{CREDENTIAL}` ({e}). \
                     Store one with: byleave-model-vibe set-key"
                ),
                None,
                None,
                0,
            );
        }
    };
    let spec = LaunchSpec::build(&settings, &key, &adapter_root());
    drop(key);
    fail(
        "unsupported",
        "the Vibe helper launch and the completion call land in #122; this part stops \
         after building the launch spec"
            .into(),
        Some(logged_launch(&spec, &settings)),
        None,
        0,
    )
}

/// How long a call may take when `timeout_s` is absent (#121: default 120).
const DEFAULT_TIMEOUT_S: u64 = 120;
/// The longest `timeout_s` accepted (#121: an integer in 1..=3600).
const MAX_TIMEOUT_S: u64 = 3600;
/// The longest `max_tokens` accepted (#122: an integer in 1..=262144, above
/// every Mistral context window, so it never binds a legitimate call).
const MAX_TOKENS_CAP: u64 = 262144;
/// The fixed Windows Credential Manager entry of this adapter (#121).
const CREDENTIAL: &str = "byleave/vibe";
/// The longest key `set-key` stores (#121: 64 KiB).
const KEY_CAP: usize = 64 * 1024;
/// The dedicated credential variable the helper alone receives (#121).
const CREDENTIAL_ENV: &str = "BYLEAVE_VIBE_API_KEY";

/// The embedded one-shot helper (#122): `python/vibe_helper.py`, materialized
/// under the adapter's own temp folder and started fresh for each call by the
/// Command-backed runner.
#[allow(dead_code)] // materialized by the Command-backed runner; proven here by the source tests below
const HELPER_SOURCE: &str = include_str!("../python/vibe_helper.py");

/// A credential's blob as the key: UTF-8, as `set-key` writes it, or
/// UTF-16LE, as Windows' `cmdkey /generic` writes it (#88).
#[cfg(any(windows, test))]
fn blob_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("the entry holds no key".into());
    }
    if !bytes.contains(&0)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return Ok(text.to_owned());
    }
    if bytes.len().is_multiple_of(2) {
        let wide: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        if let Ok(text) = String::from_utf16(&wide)
            && !text.contains('\0')
        {
            return Ok(text);
        }
    }
    Err("the entry's key is neither UTF-8 nor UTF-16".into())
}

/// The adapter's own root folder: `%LOCALAPPDATA%\byleave\vibe` (the system
/// temp folder where LOCALAPPDATA is not set). Never the user's own setup.
fn adapter_root() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("byleave")
        .join("vibe")
}

/// What #122 will run for one call, built here without side effects so its
/// contents are testable: the pinned interpreter, an environment built from
/// nothing (`env_clear`) carrying only the adapter's own variables, the
/// adapter's own home and temp folders, and the timeout. Executing it —
/// spawn, kill/wait — is #122's.
#[derive(Debug, Clone)]
struct LaunchSpec {
    python: PathBuf,
    env_clear: bool,
    home: PathBuf,
    temp: PathBuf,
    env: Vec<(String, String)>,
    timeout: Duration,
}

impl LaunchSpec {
    /// The spec for one call. The environment carries the adapter's own
    /// folders and the dedicated credential variable `BYLEAVE_VIBE_API_KEY`;
    /// the key appears nowhere else.
    fn build(settings: &Settings, key: &str, root: &std::path::Path) -> LaunchSpec {
        let home = root.join("home");
        let temp = root.join("temp");
        LaunchSpec {
            python: settings.python.clone(),
            env_clear: true,
            home: home.clone(),
            temp: temp.clone(),
            env: vec![
                ("HOME".into(), home.display().to_string()),
                ("USERPROFILE".into(), home.display().to_string()),
                ("TEMP".into(), temp.display().to_string()),
                ("TMP".into(), temp.display().to_string()),
                (CREDENTIAL_ENV.into(), key.to_owned()),
            ],
            timeout: settings.timeout,
        }
    }
}

/// What the kernel log shows of the launch: the spec with the credential
/// variable masked, as byleave-model-claude-code masks its token. The key
/// itself is never serialized (#121's sanitization line).
fn logged_launch(spec: &LaunchSpec, settings: &Settings) -> Value {
    let env: serde_json::Map<String, Value> = spec
        .env
        .iter()
        .map(|(k, v)| {
            let shown = if k == CREDENTIAL_ENV { "(set)" } else { v };
            (k.clone(), Value::String(shown.to_owned()))
        })
        .collect();
    serde_json::json!({
        "python": spec.python.display().to_string(),
        "env_clear": spec.env_clear,
        "home": spec.home.display().to_string(),
        "temp": spec.temp.display().to_string(),
        "env": env,
        "timeout_s": spec.timeout.as_secs(),
        "model": settings.model,
        "max_tokens": settings.max_tokens,
    })
}

/// The launcher boundary (#121): the helper is run behind an injected runner
/// so tests need no Python. This part injects no `Command`-backed runner —
/// executing the spec (spawn, kill/wait) is #122's — and proves the spec's
/// contents with a fake runner.
trait Runner {
    /// Run the helper the spec describes and return its reply.
    fn run(&mut self, spec: &LaunchSpec) -> Result<String, String>;
}

/// Hand the spec to the runner — the launcher boundary (#121). This part
/// calls it only from its unit tests: the call path stops after building
/// the spec (the settled `unsupported` reply), and the `Command`-backed
/// runner that executes it (spawn, kill/wait) lands in #122, which is when
/// the call path starts calling this.
#[allow(dead_code)] // used by the unit tests; the call path starts using it in #122
fn run_helper(spec: &LaunchSpec, runner: &mut dyn Runner) -> Result<String, String> {
    runner.run(spec)
}

/// The key on stdin for `set-key`: at most `KEY_CAP` bytes once one trailing
/// CR/LF pair is stripped (the read runs to `KEY_CAP + 3` bytes so an
/// over-long input is seen), then trimmed, non-empty, UTF-8.
fn read_key_from(r: impl Read) -> Result<String, String> {
    let mut buf = Vec::new();
    r.take((KEY_CAP + 3) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read the key: {e}"))?;
    if buf.ends_with(b"\r\n") {
        buf.truncate(buf.len() - 2);
    } else if buf.ends_with(b"\n") || buf.ends_with(b"\r") {
        buf.truncate(buf.len() - 1);
    }
    if buf.len() > KEY_CAP {
        return Err(format!(
            "the key is longer than {} KiB: nothing stored",
            KEY_CAP / 1024
        ));
    }
    let key = String::from_utf8(buf).map_err(|_| "the key is not UTF-8: nothing stored")?;
    let key = key.trim();
    if key.is_empty() {
        return Err("no key on stdin: nothing stored".into());
    }
    Ok(key.to_owned())
}

/// `byleave-model-vibe set-key`: the key on stdin, never in an argument
/// (invariant 13), stored as UTF-8 under this adapter's one fixed entry
/// `byleave/vibe` (#121). The command takes no target argument.
fn set_key() -> Result<(), String> {
    let key = read_key_from(io::stdin().lock())?;
    credential::write(CREDENTIAL, &key).map_err(|e| format!("could not store the key: {e}"))
}

/// The initial settings, parsed and validated once at the boundary:
/// everything the call path needs, already checked.
struct Settings {
    model: String,
    max_tokens: u64,
    python: PathBuf,
    timeout: Duration,
}

impl Settings {
    /// The settings of a call, or what is wrong with them. `python` must be
    /// an absolute path; the interpreter is not required to exist yet.
    fn from_value(s: &Value) -> Result<Settings, String> {
        let model = s["model"]
            .as_str()
            .filter(|m| !m.trim().is_empty())
            .ok_or("settings.model is required, a non-empty string")?;
        let max_tokens = s["max_tokens"]
            .as_u64()
            .filter(|n| (1..=MAX_TOKENS_CAP).contains(n))
            .ok_or("settings.max_tokens must be an integer in 1..=262144")?;
        let python = s["python"]
            .as_str()
            .filter(|p| !p.is_empty())
            .ok_or("settings.python is required, an absolute path")?;
        let python = PathBuf::from(python);
        if !python.is_absolute() {
            return Err(format!(
                "settings.python `{}` is not an absolute path",
                python.display()
            ));
        }
        let timeout_s = match &s["timeout_s"] {
            Value::Null => DEFAULT_TIMEOUT_S,
            v => v
                .as_u64()
                .filter(|n| (1..=MAX_TIMEOUT_S).contains(n))
                .ok_or("settings.timeout_s must be an integer in 1..=3600")?,
        };
        Ok(Settings {
            model: model.to_owned(),
            max_tokens,
            python,
            timeout: Duration::from_secs(timeout_s),
        })
    }
}

#[cfg(windows)]
mod credential {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// Read the entry's blob as the key: UTF-8, as `set-key` writes it, or
    /// UTF-16LE, as `cmdkey /generic` writes it (#88).
    pub fn read(target: &str) -> Result<String, String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let key = super::blob_text(bytes);
            CredFree(cred as *const _);
            key
        }
    }

    /// Store `secret` as UTF-8 under the adapter's fixed entry, as
    /// `byleave-model-chat set-key` does (#88, #121).
    pub fn write(target: &str, secret: &str) -> Result<(), String> {
        let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
        let mut blob = secret.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        unsafe { CredWriteW(&cred, 0).map_err(|e| e.message()) }
    }
}

#[cfg(not(windows))]
mod credential {
    pub fn read(_target: &str) -> Result<String, String> {
        Err("credential storage is only implemented on Windows so far (D-26)".into())
    }
    pub fn write(_target: &str, _secret: &str) -> Result<(), String> {
        Err("credential storage is only implemented on Windows so far (D-26)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use by_your_leave_protocol::{Message, ModelRequest, PROTOCOL_VERSION, Speaker};
    use serde_json::json;

    fn call_line(protocol: u32, settings: Value) -> String {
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
        serde_json::to_string(&call).unwrap()
    }

    fn error_kind(reply: &AdapterReply) -> &str {
        match reply {
            AdapterReply::Error { error } => &error.kind,
            AdapterReply::Ok { .. } => panic!("expected an error reply, got Ok"),
        }
    }

    /// Done when: "Malformed JSON … return[s a] bounded `settings` error".
    #[test]
    fn malformed_json_is_a_bounded_settings_error() {
        let reply = reply_for("this is not json");
        assert_eq!(error_kind(&reply), "settings");
    }

    /// Done when: "an unsupported protocol returns a bounded `protocol`
    /// error, matching the existing adapters".
    #[test]
    fn an_unsupported_protocol_is_a_bounded_protocol_error() {
        let reply = reply_for(&call_line(PROTOCOL_VERSION + 1, json!({})));
        assert_eq!(error_kind(&reply), "protocol");
    }

    // -- The initial settings (piece c) ------------------------------------

    /// An absolute interpreter path on this platform; existence is not
    /// required at settings time.
    fn absolute_python() -> String {
        if cfg!(windows) {
            r"C:\Python312\python.exe".into()
        } else {
            "/usr/bin/python3".into()
        }
    }

    fn valid_settings() -> Value {
        json!({
            "model": "mistral-large-4-0",
            "max_tokens": 4096,
            "python": absolute_python(),
            "timeout_s": 5
        })
    }

    /// Done when: "`model`, `max_tokens`, and `python` are required;
    /// `timeout_s` is optional, defaults to 120 when absent, and when present
    /// must be an integer in 1..=3600."
    #[test]
    fn valid_settings_parse_with_every_field() {
        let s = Settings::from_value(&valid_settings()).expect("valid settings");
        assert_eq!(s.model, "mistral-large-4-0");
        assert_eq!(s.max_tokens, 4096);
        assert_eq!(s.python, PathBuf::from(absolute_python()));
        assert_eq!(s.timeout, Duration::from_secs(5));
    }

    /// Done when: "`timeout_s` … defaults to 120 when absent".
    #[test]
    fn a_missing_timeout_s_defaults_to_120() {
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("timeout_s");
        let s = Settings::from_value(&settings).expect("valid settings");
        assert_eq!(s.timeout, Duration::from_secs(120));
        // The bounds of the named range are accepted.
        for timeout_s in [1u64, 3600] {
            let mut settings = valid_settings();
            settings["timeout_s"] = json!(timeout_s);
            assert!(Settings::from_value(&settings).is_ok(), "{timeout_s}");
        }
    }

    /// Done when: "`model` [is] required", a non-empty string.
    #[test]
    fn a_missing_or_empty_model_is_refused() {
        for bad in [Value::Null, json!(""), json!("   "), json!(42)] {
            let mut settings = valid_settings();
            settings["model"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "model {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("model");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when: "`max_tokens` [is] required", a positive integer.
    #[test]
    fn a_missing_or_non_positive_max_tokens_is_refused() {
        for bad in [Value::Null, json!(0), json!(-5), json!(1.5), json!("4096")] {
            let mut settings = valid_settings();
            settings["max_tokens"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "max_tokens {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("max_tokens");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when (refined 2026-12-22): "`max_tokens` as an integer in
    /// 1..=262144" — the upper bound #121 left unnamed, above every Mistral
    /// context window so it never binds a legitimate call.
    #[test]
    fn a_max_tokens_above_262144_is_refused() {
        for bad in [json!(262145u64), json!(1u64 << 40)] {
            let mut settings = valid_settings();
            settings["max_tokens"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "max_tokens {bad} was accepted"
            );
        }
        // The bounds of the named range are accepted.
        for ok in [1u64, 262144] {
            let mut settings = valid_settings();
            settings["max_tokens"] = json!(ok);
            assert!(Settings::from_value(&settings).is_ok(), "{ok}");
        }
    }

    /// Done when: "`python` [is] required", an absolute path (existence not
    /// required at settings time).
    #[test]
    fn a_missing_empty_or_relative_python_is_refused() {
        for bad in [
            Value::Null,
            json!(""),
            json!("python.exe"),
            json!("bin/python"),
        ] {
            let mut settings = valid_settings();
            settings["python"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "python {bad} was accepted"
            );
        }
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("python");
        assert!(Settings::from_value(&settings).is_err());
    }

    /// Done when: "`timeout_s` … when present must be an integer in
    /// 1..=3600" — zero, negatives, values above the bound and non-integers
    /// are outside it.
    #[test]
    fn a_timeout_s_outside_1_to_3600_is_refused() {
        for bad in [
            json!(0),
            json!(-5),
            json!(3601),
            json!(1u64 << 40),
            json!(1.5),
            json!("120"),
        ] {
            let mut settings = valid_settings();
            settings["timeout_s"] = bad.clone();
            assert!(
                Settings::from_value(&settings).is_err(),
                "timeout_s {bad} was accepted"
            );
        }
    }

    /// Done when: "invalid initial settings return bounded `settings`
    /// errors" — the call path answers a bad-settings call with one, before
    /// anything else is tried.
    #[test]
    fn a_call_with_bad_settings_is_a_bounded_settings_error() {
        let mut settings = valid_settings();
        settings.as_object_mut().unwrap().remove("model");
        let reply = reply_for(&call_line(PROTOCOL_VERSION, settings));
        assert_eq!(error_kind(&reply), "settings");
    }

    // -- The key on stdin for `set-key` (piece d) ---------------------------

    /// Done when: "It reads a trimmed nonempty key from stdin".
    #[test]
    fn the_key_is_trimmed_and_one_trailing_line_ending_is_stripped() {
        assert_eq!(
            read_key_from(&b"  sk-fake-key  \r\n"[..]).as_deref(),
            Ok("sk-fake-key")
        );
        assert_eq!(
            read_key_from(&b"sk-fake-key\n"[..]).as_deref(),
            Ok("sk-fake-key")
        );
        assert_eq!(
            read_key_from(&b"sk-fake-key"[..]).as_deref(),
            Ok("sk-fake-key")
        );
    }

    /// Done when: "a trimmed nonempty key" — an empty or blank key is
    /// rejected.
    #[test]
    fn an_empty_or_blank_key_is_rejected() {
        for input in [&b""[..], &b"   \r\n"[..], &b"\n"[..]] {
            assert!(read_key_from(input).is_err(), "{input:?} was accepted");
        }
    }

    /// Done when: "capped at 64 KiB", the cap applied to the key after
    /// stripping one trailing CR/LF pair.
    #[test]
    fn the_key_is_capped_at_64_kib() {
        let exact = vec![b'a'; KEY_CAP];
        assert_eq!(
            read_key_from(&exact[..]).unwrap().len(),
            KEY_CAP,
            "a 64 KiB key is within the cap"
        );
        // 64 KiB plus the CR/LF pair stripped before the cap is applied.
        let mut with_ending = exact.clone();
        with_ending.extend_from_slice(b"\r\n");
        assert_eq!(read_key_from(&with_ending[..]).unwrap().len(), KEY_CAP);
        // One byte over, with or without a line ending, is rejected.
        let mut over = exact.clone();
        over.push(b'a');
        assert!(read_key_from(&over[..]).is_err());
        let mut over_with_ending = over.clone();
        over_with_ending.extend_from_slice(b"\r\n");
        assert!(read_key_from(&over_with_ending[..]).is_err());
        // Far over: the read itself is capped, and the overflow is seen.
        let far_over = vec![b'a'; KEY_CAP + 100];
        assert!(read_key_from(&far_over[..]).is_err());
    }

    /// The key is stored as UTF-8, so a key that is not UTF-8 is rejected.
    #[test]
    fn a_key_that_is_not_utf8_is_rejected() {
        assert!(read_key_from(&[0xff, 0xfe, 0xfd][..]).is_err());
    }

    // -- The credential blob and the launch spec (pieces e, f) --------------

    /// #88: a key stored as UTF-8 (by `set-key`) or as UTF-16LE (by
    /// `cmdkey /generic`) reads back the same.
    #[test]
    fn a_key_stored_as_utf8_or_utf16_reads_back_the_same() {
        let key = "sk-fake-1234";
        assert_eq!(blob_text(key.as_bytes()).as_deref(), Ok(key));
        let wide: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(blob_text(&wide).as_deref(), Ok(key));
        assert!(blob_text(&[0xff, 0xfe, 0xfd]).is_err());
        assert!(blob_text(b"").is_err());
    }

    /// Done when: the launcher boundary "specifies `Command::env_clear()`, an
    /// absolute `settings.python`, adapter-owned home/temp paths, a dedicated
    /// credential variable (`BYLEAVE_VIBE_API_KEY`), timeout".
    #[test]
    fn the_launch_spec_carries_the_isolated_environment() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let root = if cfg!(windows) {
            std::path::Path::new(r"C:\byleave-test\vibe")
        } else {
            std::path::Path::new("/tmp/byleave-test/vibe")
        };
        let spec = LaunchSpec::build(&settings, "sk-fake-key", root);
        assert!(spec.env_clear, "the environment is built from nothing");
        assert_eq!(spec.python, PathBuf::from(absolute_python()));
        assert!(spec.python.is_absolute());
        assert_eq!(spec.home, root.join("home"));
        assert_eq!(spec.temp, root.join("temp"));
        assert_eq!(spec.timeout, Duration::from_secs(5));
        let env: std::collections::HashMap<_, _> = spec.env.iter().cloned().collect();
        assert_eq!(env[CREDENTIAL_ENV], "sk-fake-key");
        assert_eq!(env["HOME"], spec.home.display().to_string());
        assert_eq!(env["USERPROFILE"], spec.home.display().to_string());
        assert_eq!(env["TEMP"], spec.temp.display().to_string());
        assert_eq!(env["TMP"], spec.temp.display().to_string());
        // Nothing else rides along: no inherited variable.
        assert_eq!(
            env.len(),
            5,
            "the environment carries only our own: {env:?}"
        );
    }

    /// Behavior: "Every returned payload is sanitized before logging. The
    /// credential-bearing environment … [is] never serialized."
    #[test]
    fn the_logged_launch_masks_the_credential_variable() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", std::path::Path::new("root"));
        let logged = logged_launch(&spec, &settings);
        let text = logged.to_string();
        assert!(
            !text.contains("sk-fake-key"),
            "the key is never serialized: {text}"
        );
        assert_eq!(logged["env"][CREDENTIAL_ENV], "(set)");
        assert_eq!(logged["env_clear"], true);
        assert_eq!(logged["model"], "mistral-large-4-0");
        assert_eq!(logged["max_tokens"], 4096);
        assert_eq!(logged["timeout_s"], 5);
    }

    /// A fake runner: it records the spec it was handed and gives a fixed
    /// answer. No Python, no process.
    struct FakeRunner {
        seen: Option<LaunchSpec>,
        answer: Result<String, String>,
    }

    impl Runner for FakeRunner {
        fn run(&mut self, spec: &LaunchSpec) -> Result<String, String> {
            self.seen = Some(spec.clone());
            self.answer.clone()
        }
    }

    /// Done when: "The launcher boundary is expressed behind an injected
    /// runner so tests need no Python" — the spec reaches the runner whole,
    /// and the runner's answer (or failure) is what the call gets.
    #[test]
    fn the_spec_reaches_the_runner_whole() {
        let settings = Settings::from_value(&valid_settings()).expect("valid settings");
        let spec = LaunchSpec::build(&settings, "sk-fake-key", std::path::Path::new("root"));
        let mut fake = FakeRunner {
            seen: None,
            answer: Ok("helper reply".into()),
        };
        let out = run_helper(&spec, &mut fake).expect("the fake answers");
        assert_eq!(out, "helper reply");
        let seen = fake.seen.expect("the runner was handed the spec");
        assert_eq!(seen.python, spec.python);
        assert!(seen.env_clear);
        assert_eq!(seen.home, spec.home);
        assert_eq!(seen.temp, spec.temp);
        assert_eq!(seen.timeout, spec.timeout);
        assert_eq!(
            seen.env
                .iter()
                .find(|(k, _)| k == CREDENTIAL_ENV)
                .map(|(_, v)| v.as_str()),
            Some("sk-fake-key")
        );
        // A runner's failure is passed through.
        let mut fake = FakeRunner {
            seen: None,
            answer: Err("no helper".into()),
        };
        assert_eq!(run_helper(&spec, &mut fake).unwrap_err(), "no helper");
    }

    // -- The embedded helper's internal lines (piece: python/vibe_helper.py) --
    //
    // The functional tests drive the real binary with a compiled stand-in, so
    // the helper's own lines are proven here, on the embedded source. No real
    // Python execution is part of this suite (the pinned interpreter arrives
    // in #123); behavioral proof with an injected `complete` stand-in against
    // the pinned harness lands with #123. These check substance markers, not
    // wording.

    /// Done when: "The helper passes `api_style=\"openai\"` explicitly and
    /// re-verifies it against the pinned harness signature. #120 relied on the
    /// default and recorded that correction; production must not repeat the
    /// omission."
    #[test]
    fn the_helper_passes_api_style_openai_explicitly_and_reverifies_the_signature() {
        assert!(
            HELPER_SOURCE.contains("\"api_style\": \"openai\""),
            "the helper passes api_style=\"openai\" explicitly, not by default"
        );
        assert!(
            HELPER_SOURCE.contains("inspect.signature"),
            "the helper re-verifies the pinned harness signature before relying on it"
        );
    }

    /// Done when: "`LocalRuntimeAdapterConfig` uses `backend=\"generic\"`,
    /// `api_style=\"openai\"`, the configured provider URL, required
    /// `max_tokens`, `retry_max_elapsed_time_s=0`, `retry_max_time_with_sleep_s=0`,
    /// `base_env=lambda: {}`, `process_authority=\"disabled\"`, and
    /// `follow_redirects=False`. No inner `SharedCompletionBudget` is used by
    /// default."
    #[test]
    fn the_helper_config_is_the_settled_generic_shape() {
        for marker in [
            "\"backend\": \"generic\"",
            "\"retry_max_elapsed_time_s\": 0",
            "\"retry_max_time_with_sleep_s\": 0",
            "lambda: {}",
            "\"process_authority\": \"disabled\"",
            "follow_redirects",
            "False",
            "\"completion_budget\": None",
            "max_tokens",
            "base_url",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper config carries {marker}"
            );
        }
        assert!(
            !HELPER_SOURCE.contains("SharedCompletionBudget("),
            "no inner SharedCompletionBudget is constructed"
        );
    }

    /// Done when: "The helper constructs an explicit
    /// `ProviderCredentialSnapshot` from the dedicated variable, removes that
    /// variable from its own environment after reading, and never prints or
    /// serializes it. `revision` has documented semantics; no credential hash
    /// or header enters provider evidence."
    #[test]
    fn the_helper_takes_the_credential_from_the_dedicated_variable_only() {
        for marker in [
            "BYLEAVE_VIBE_API_KEY",
            "ProviderCredentialSnapshot(",
            "os.environ.pop",
            "revision",
            "def scrub",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's credential handling carries {marker}"
            );
        }
        assert!(
            !HELPER_SOURCE.contains("hashlib"),
            "no credential hash is derived"
        );
    }

    /// Done when: "`AdapterCall.request.system` and `messages` map to explicit
    /// `RustSystemMessage`/`RustUserMessage`/`RustAssistantMessage` values
    /// without CLI flattening. The provider call receives no tools or tool
    /// definitions."
    #[test]
    fn the_helper_maps_explicit_role_messages_and_calls_the_utility_completion() {
        for marker in [
            "RustSystemMessage",
            "RustUserMessage",
            "RustAssistantMessage",
            "execute_utility_completion",
        ] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's call path carries {marker}"
            );
        }
    }

    /// Done when: "`python/vibe_helper.py` … reads one call line and writes
    /// one reply line" — a bounded read of the one call line and a single
    /// JSON reply line on stdout.
    #[test]
    fn the_helper_speaks_the_bounded_one_line_wire_format() {
        for marker in ["stdin.buffer.read", "json.dumps", "json.loads"] {
            assert!(
                HELPER_SOURCE.contains(marker),
                "the helper's wire format carries {marker}"
            );
        }
    }
}
