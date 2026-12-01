//! A model adapter that answers from rules in its settings instead of calling
//! a model. Used by tests and dry runs, so they are fast, free and repeatable.
//!
//! Settings:
//! ```json
//! { "model": "scripted", "rules": [
//!     { "when_contains": "was rejected", "text": "{\"summary\": \"fixed\"}" },
//!     { "text": "not json" },
//!     { "when_contains": "boom", "error": "simulated failure" } ] }
//! ```
//! The first rule whose `when_contains` occurs in the request (system prompt
//! and messages) wins; a rule without `when_contains` always matches. For
//! fault injection a rule may also `sleep_ms` before answering, `crash`
//! (exit with no reply), or give a `stop_reason` other than `end_turn`. An
//! `error` rule may name its `error_kind` (default `http_status`). A rule
//! with `pad` has each `{PAD}` in its text replaced by that many `x`, for a
//! long reply without a long configuration, and one with `requests` reports
//! that many model requests made inside the call (D-87).

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, ModelResponse, check_protocol,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn main() {
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    let reply = match serde_json::from_str::<AdapterCall>(&line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => answer(&call),
            Err(e) => error("protocol", e, None),
        },
        Err(e) => error("settings", format!("bad call: {e}"), None),
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{}", serde_json::to_string(&reply).unwrap());
}

fn error(kind: &str, message: String, provider_request: Option<Value>) -> AdapterReply {
    AdapterReply::Error {
        error: AdapterError {
            kind: kind.into(),
            message,
            provider_request,
            provider_response: None,
            latency_ms: 0,
        },
    }
}

fn answer(call: &AdapterCall) -> AdapterReply {
    let model = call.settings["model"]
        .as_str()
        .unwrap_or("scripted")
        .to_owned();
    let haystack = std::iter::once(call.request.system.as_str())
        .chain(call.request.messages.iter().map(|m| m.content.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    let provider_request = json!({ "model": model, "request": call.request });

    let rules = call.settings["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(rule) = rules.iter().find(|r| match r["when_contains"].as_str() {
        Some(needle) => haystack.contains(needle),
        None => true,
    }) else {
        return error("settings", "no rule matched".into(), Some(provider_request));
    };
    // Fault injection for the tests (NFR-REL-2, FR-DSP-3).
    if let Some(ms) = rule["sleep_ms"].as_u64() {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    if rule["crash"] == true {
        std::process::exit(3);
    }
    if let Some(message) = rule["error"].as_str() {
        let kind = rule["error_kind"].as_str().unwrap_or("http_status");
        return error(kind, message.into(), Some(provider_request));
    }
    let mut text = rule["text"].as_str().unwrap_or_default().to_owned();
    if let Some(n) = rule["pad"].as_u64() {
        text = text.replace("{PAD}", &"x".repeat(n as usize));
    }
    let response = ModelResponse {
        input_tokens: (haystack.len() as u64).div_ceil(4),
        output_tokens: (text.len() as u64).div_ceil(4),
        text: text.clone(),
        stop_reason: rule["stop_reason"]
            .as_str()
            .unwrap_or("end_turn")
            .to_owned(),
        model_version: format!("{model}-1"),
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        model_requests: rule["requests"].as_u64(),
    };
    AdapterReply::Ok {
        exchange: Exchange {
            provider_request,
            provider_response: json!({ "text": text }),
            response,
            latency_ms: 0,
        },
    }
}
