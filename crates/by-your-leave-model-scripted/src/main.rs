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
//!
//! A reply that is JSON must be one a model held to the request's schema
//! could give (#56): the schema is read as a grammar reads it, an object
//! that lists its keys and does not state `additionalProperties` being
//! closed (llama.cpp's reading). A reply that is not is an error of kind
//! `settings`, so that a schema no model could follow fails the tests that
//! send it. A rule with `"off_schema": true` is not checked: it stands for a
//! model that ignores the schema.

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
    if rule["off_schema"] != true
        && let Some(schema) = &call.request.output_schema
        && let Ok(reply) = serde_json::from_str::<Value>(&text)
        && let Err(why) = held_to(schema, &reply)
    {
        return error(
            "settings",
            format!(
                "the rule's reply is not one a model held to the schema it was sent could \
                 give ({why}); give the rule \"off_schema\": true if it stands for a model \
                 that ignores the schema"
            ),
            Some(provider_request),
        );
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

/// Whether `reply` is one a model held to `schema` could give: the schema
/// read as a grammar reads it, an object that lists its keys and does not
/// state `additionalProperties` being closed.
fn held_to(schema: &Value, reply: &Value) -> Result<(), String> {
    fn as_a_grammar_reads_it(schema: &Value) -> Value {
        match schema {
            Value::Object(m) => {
                let mut out: serde_json::Map<String, Value> = m
                    .iter()
                    .map(|(k, v)| (k.clone(), as_a_grammar_reads_it(v)))
                    .collect();
                let listed = m
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_some_and(|p| !p.is_empty());
                if listed && !m.contains_key("additionalProperties") {
                    out.insert("additionalProperties".into(), json!(false));
                }
                Value::Object(out)
            }
            Value::Array(xs) => Value::Array(xs.iter().map(as_a_grammar_reads_it).collect()),
            other => other.clone(),
        }
    }
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&as_a_grammar_reads_it(schema))
        .map_err(|e| format!("the schema is invalid: {e}"))?;
    match validator.iter_errors(reply).next() {
        None => Ok(()),
        Some(e) => Err(format!("{e} at {}", e.instance_path())),
    }
}
