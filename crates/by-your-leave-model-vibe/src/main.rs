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
//! never at call time. `timeout_s` is optional, defaults to 120, and when
//! present is an integer in 1..=3600.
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

/// Answer one call: validate the initial settings, then read the credential
/// and build the launch spec (the pieces that follow). Stub: the same
/// placeholder reply once the settings are valid.
fn call_api(call: &AdapterCall) -> AdapterReply {
    let settings = match Settings::from_value(&call.settings) {
        Ok(s) => s,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    let _ = &settings;
    fail("stub", "stub".into(), None, None, 0)
}

/// How long a call may take when `timeout_s` is absent (#121: default 120).
const DEFAULT_TIMEOUT_S: u64 = 120;
/// The longest `timeout_s` accepted (#121: an integer in 1..=3600).
const MAX_TIMEOUT_S: u64 = 3600;
/// The fixed Windows Credential Manager entry of this adapter (#121).
const CREDENTIAL: &str = "byleave/vibe";
/// The longest key `set-key` stores (#121: 64 KiB).
const KEY_CAP: usize = 64 * 1024;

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
            .filter(|n| *n > 0)
            .ok_or("settings.max_tokens is required, a positive integer")?;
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
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::PWSTR;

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
}
