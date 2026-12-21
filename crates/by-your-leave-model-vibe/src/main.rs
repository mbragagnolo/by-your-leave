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

/// Answer one call. Stub: the same placeholder reply.
fn call_api(_call: &AdapterCall) -> AdapterReply {
    fail("stub", "stub".into(), None, None, 0)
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
}
