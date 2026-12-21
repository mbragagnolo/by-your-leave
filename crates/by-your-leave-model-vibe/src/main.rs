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
}
