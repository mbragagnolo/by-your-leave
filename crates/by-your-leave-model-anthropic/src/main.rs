//! Model adapter for Anthropic's Messages API (P-5). Runs as its own process
//! and holds its own credential (D-27): the API key is read from the Windows
//! Credential Manager entry `byleave/anthropic`, never from the kernel.
//!
//! - `byleave-model-anthropic` reads one `AdapterCall` line on stdin and writes
//!   one `AdapterReply` line on stdout.
//! - `byleave-model-anthropic set-key` reads a key on stdin and stores it.
//!
//! Settings (from the model binding):
//! `{ "model": "claude-opus-5-5", "max_tokens": 16000, "effort": "high", "fallbacks": "default" }`
//! `effort` and `fallbacks` are optional. The key is sent only as a header and
//! never appears in the request or response bodies returned to the kernel.

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, ModelResponse, Speaker, check_protocol,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::time::{Duration, Instant};

mod schema;

const URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const CREDENTIAL: &str = "byleave/anthropic";

fn main() {
    if std::env::args().nth(1).as_deref() == Some("set-key") {
        let mut key = String::new();
        io::stdin().read_to_string(&mut key).expect("read key");
        match credential::write(CREDENTIAL, key.trim()) {
            Ok(()) => println!("stored in Windows Credential Manager as `{CREDENTIAL}`"),
            Err(e) => {
                eprintln!("could not store the key: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    let reply = match serde_json::from_str::<AdapterCall>(&line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => call_api(&call),
            Err(e) => fail("protocol", e, None, None, 0),
        },
        Err(e) => fail("settings", format!("bad call: {e}"), None, None, 0),
    };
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

/// The request body, built only from the settings and the internal request.
fn build_body(call: &AdapterCall) -> Result<(Value, bool), String> {
    let s = &call.settings;
    let model = s["model"].as_str().ok_or("settings.model is required")?;
    let max_tokens = s["max_tokens"]
        .as_u64()
        .ok_or("settings.max_tokens is required")?;
    let messages: Vec<Value> = call
        .request
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Speaker::User => "user",
                Speaker::Assistant => "assistant",
            };
            json!({ "role": role, "content": content_blocks(&m.content, &m.breaks) })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": max_tokens,
        "system": call.request.system,
        "messages": messages,
    });
    let mut output_config = serde_json::Map::new();
    if let Some(effort) = s["effort"].as_str() {
        output_config.insert("effort".into(), json!(effort));
    }
    // A schema the API cannot take is left out rather than refused: the
    // model still has it in its instructions, and the kernel checks the reply.
    if let Some(Ok(schema)) = call.request.output_schema.as_ref().map(schema::for_api) {
        output_config.insert(
            "format".into(),
            json!({ "type": "json_schema", "schema": schema }),
        );
    }
    if !output_config.is_empty() {
        body["output_config"] = Value::Object(output_config);
    }
    let fallbacks = !s["fallbacks"].is_null();
    if fallbacks {
        body["fallbacks"] = s["fallbacks"].clone();
    }
    Ok((body, fallbacks))
}

/// The message as text blocks split at its breaks (B-73), with a cache
/// breakpoint at the first break (the part that stays the same for the
/// whole line of work) and at the last (everything up to the latest step).
/// The API looks back up to 20 blocks from a breakpoint for an entry an
/// earlier request wrote, and the earlier request's last break is a block
/// boundary here too, so the history is read from the cache. Without breaks
/// the content stays one string, as before.
fn content_blocks(content: &str, breaks: &[usize]) -> Value {
    let mut cuts: Vec<usize> = breaks
        .iter()
        .copied()
        .filter(|&b| b > 0 && b < content.len() && content.is_char_boundary(b))
        .collect();
    cuts.dedup();
    if cuts.is_empty() {
        return json!(content);
    }
    let cached = [cuts[0], *cuts.last().unwrap()];
    let mut blocks = Vec::new();
    let mut start = 0;
    for end in cuts.into_iter().chain([content.len()]) {
        let mut block = json!({ "type": "text", "text": &content[start..end] });
        if cached.contains(&end) {
            block["cache_control"] = json!({ "type": "ephemeral" });
        }
        blocks.push(block);
        start = end;
    }
    Value::Array(blocks)
}

/// The token counts. The API counts uncached input apart from what it read
/// from or wrote to the cache; By Your Leave counts every input token, and keeps
/// the two cache counts so the kernel can price each (B-73).
fn usage(u: &Value) -> ModelResponse {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    ModelResponse {
        text: String::new(),
        stop_reason: String::new(),
        model_version: String::new(),
        input_tokens: n("input_tokens")
            + n("cache_read_input_tokens")
            + n("cache_creation_input_tokens"),
        output_tokens: n("output_tokens"),
        cache_read_tokens: n("cache_read_input_tokens"),
        cache_write_tokens: n("cache_creation_input_tokens"),
        model_requests: None,
    }
}

fn call_api(call: &AdapterCall) -> AdapterReply {
    let (body, fallbacks) = match build_body(call) {
        Ok(b) => b,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    let key = match credential::read(CREDENTIAL) {
        Ok(k) => k,
        Err(e) => {
            return fail(
                "credential",
                format!(
                    "no API key in Windows Credential Manager entry `{CREDENTIAL}` ({e}). \
                     Store one with: byleave-model-anthropic set-key"
                ),
                Some(body),
                None,
                0,
            );
        }
    };

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    let mut req = agent
        .post(URL)
        .header("content-type", "application/json")
        .header("x-api-key", key.as_str())
        .header("anthropic-version", API_VERSION);
    if fallbacks {
        req = req.header("anthropic-beta", FALLBACK_BETA);
    }
    let started = Instant::now();
    // Schema properties go out in their `required` order (B-74).
    let sent = req.send(by_your_leave_protocol::ordered::to_string(&body));
    let latency_ms = started.elapsed().as_millis() as u64;
    drop(key);

    let mut response = match sent {
        Ok(r) => r,
        Err(e) => return fail("transport", e.to_string(), Some(body), None, latency_ms),
    };
    let status = response.status().as_u16();
    let text = match response.body_mut().read_to_string() {
        Ok(t) => t,
        Err(e) => return fail("transport", e.to_string(), Some(body), None, latency_ms),
    };
    let raw: Value =
        serde_json::from_str(&text).unwrap_or_else(|_| json!({ "unparsed_body": text }));
    if status != 200 {
        let message = format!(
            "HTTP {status}: {} {}",
            raw["error"]["type"].as_str().unwrap_or("error"),
            raw["error"]["message"].as_str().unwrap_or("")
        );
        return fail("http_status", message, Some(body), Some(raw), latency_ms);
    }
    let stop_reason = raw["stop_reason"].as_str().unwrap_or("").to_owned();
    if stop_reason == "refusal" {
        let category = raw["stop_details"]["category"]
            .as_str()
            .unwrap_or("unspecified");
        return fail(
            "refusal",
            format!("the model declined the request (category: {category})"),
            Some(body),
            Some(raw),
            latency_ms,
        );
    }
    let text: String = raw["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default();
    let response = ModelResponse {
        text,
        stop_reason,
        model_version: raw["model"].as_str().unwrap_or("").to_owned(),
        ..usage(&raw["usage"])
    };
    AdapterReply::Ok {
        exchange: Exchange {
            provider_request: body,
            provider_response: raw,
            response,
            latency_ms,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use by_your_leave_protocol::{Message, ModelRequest};

    fn call(output_schema: Value) -> AdapterCall {
        serde_json::from_value(json!({
            "protocol": by_your_leave_protocol::PROTOCOL_VERSION,
            "settings": { "model": "claude-opus-5-5", "max_tokens": 1000, "effort": "low" },
            "request": serde_json::to_value(ModelRequest {
                system: "s".into(),
                messages: vec![Message { role: Speaker::User, content: "u".into(), breaks: vec![] }],
                output_schema: Some(output_schema),
            }).unwrap(),
        }))
        .unwrap()
    }

    #[test]
    fn the_format_carries_the_sent_copy_or_is_left_out() {
        let (body, _) = build_body(&call(json!({
            "type": "object",
            "properties": { "path": { "type": "string", "minLength": 1 } }
        })))
        .unwrap();
        let schema = &body["output_config"]["format"]["schema"];
        assert_eq!(schema["additionalProperties"], json!(false));
        assert!(schema["properties"]["path"].get("minLength").is_none());

        let (body, _) = build_body(&call(json!({ "type": "object" }))).unwrap();
        assert!(body["output_config"].get("format").is_none(), "{body}");
        assert_eq!(body["output_config"]["effort"], json!("low"));
    }

    #[test]
    fn a_message_is_split_at_its_breaks_and_cached_at_the_first_and_last() {
        let blocks = content_blocks("aaabbbcccddd", &[3, 6, 9]);
        let texts: Vec<&str> = blocks
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, ["aaa", "bbb", "ccc", "ddd"]);
        let cached: Vec<bool> = blocks
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b.get("cache_control").is_some())
            .collect();
        assert_eq!(cached, [true, false, true, false]);

        // No breaks, or none inside the text: one plain string, as before.
        assert_eq!(content_blocks("abc", &[]), json!("abc"));
        assert_eq!(content_blocks("abc", &[0, 3]), json!("abc"));
        // A single break caches once.
        let one = content_blocks("abcd", &[2]);
        assert_eq!(one[0]["cache_control"]["type"], "ephemeral");
        assert!(one[1].get("cache_control").is_none());
    }

    #[test]
    fn every_input_token_is_counted_and_the_cached_ones_are_named() {
        let r = usage(&json!({
            "input_tokens": 40,
            "cache_read_input_tokens": 9000,
            "cache_creation_input_tokens": 600,
            "output_tokens": 120
        }));
        assert_eq!(r.input_tokens, 9640);
        assert_eq!((r.cache_read_tokens, r.cache_write_tokens), (9000, 600));
        assert_eq!(r.output_tokens, 120);
    }

    /// Two real calls shaped as two invocations of one role (B-73): the
    /// second repeats the first up to its last break and adds a step, and
    /// must read from the cache what the first wrote. Run with `cargo test
    /// -p by-your-leave-model-anthropic -- --ignored`; costs about $0.002.
    #[test]
    #[ignore = "calls the Anthropic API with the stored key; costs money"]
    fn the_next_invocation_reads_the_cache_the_last_one_wrote() {
        // Well above the smallest prefix any current model caches.
        let steady: String = (0..900)
            .map(|i| format!("Rule {i}: keep each sentence short and plain. "))
            .collect();
        let step = |n: usize| format!("\n{n}. Action `workspace.read` returned file {n}.\n");
        let ask = |text: &str, breaks: Vec<usize>| {
            let mut c = call(json!({
                "type": "object",
                "properties": { "done": { "type": "boolean" } },
                "required": ["done"],
                "additionalProperties": false
            }));
            c.settings = json!({ "model": "claude-haiku-5-5", "max_tokens": 64, "effort": "low" });
            c.request.messages[0].content = text.to_owned();
            c.request.messages[0].breaks = breaks;
            match call_api(&c) {
                AdapterReply::Ok { exchange } => exchange.response,
                AdapterReply::Error { error } => panic!("{}: {}", error.kind, error.message),
            }
        };
        let one = format!("{steady}{}", step(1));
        let first = ask(
            &format!("{one}Reply with done true."),
            vec![steady.len(), one.len()],
        );
        let two = format!("{one}{}", step(2));
        let second = ask(
            &format!("{two}Reply with done true now."),
            vec![steady.len(), one.len(), two.len()],
        );
        eprintln!(
            "first: input {} written {} read {}; second: input {} written {} read {}",
            first.input_tokens,
            first.cache_write_tokens,
            first.cache_read_tokens,
            second.input_tokens,
            second.cache_write_tokens,
            second.cache_read_tokens
        );
        assert!(
            second.cache_read_tokens > 0
                && second.cache_read_tokens + 100
                    >= first.cache_write_tokens + first.cache_read_tokens,
            "the second call did not read what the first cached"
        );
    }

    /// The proposal schema of a role granted the workspace tools and a skill.
    fn workspace_role_schema() -> Value {
        let decl: Value =
            serde_json::from_str(include_str!("../../../tools/workspace/tool.json")).unwrap();
        let tools: Vec<by_your_leave_protocol::ToolSpec> = decl["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| by_your_leave_protocol::ToolSpec {
                name: t["name"].as_str().unwrap().into(),
                description: t["description"].as_str().unwrap().into(),
                input_schema: t["input_schema"].clone(),
            })
            .collect();
        let skills = [by_your_leave_protocol::SkillSpec {
            name: "style".into(),
            description: "d".into(),
        }];
        let work = json!({
            "type": "object",
            "properties": { "path": { "type": "string", "pattern": "^notes/[a-z0-9-]+[.]md$" } },
            "required": ["path"]
        });
        by_your_leave_protocol::proposal::model_schema(&work, &tools, &skills, false)
    }

    /// B-74: in the bytes sent, every action names its tool before its
    /// arguments, and `workspace.write` takes its path before its content.
    #[test]
    fn the_sent_format_names_the_tool_first_and_keeps_the_argument_order() {
        let (body, _) = build_body(&call(workspace_role_schema())).unwrap();
        let sent = by_your_leave_protocol::ordered::to_string(&body);
        let branches = body["output_config"]["format"]["schema"]["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["properties"].get("action").is_some())
            .count();
        assert_eq!(branches, 4, "one branch per workspace tool");
        assert_eq!(
            sent.matches(r#""action":{"additionalProperties":false,"properties":{"tool":"#)
                .count(),
            4,
            "{sent}"
        );
        let write = sent.find(r#""enum":["workspace.write"]"#).unwrap();
        let path = write + sent[write..].find(r#""path":"#).unwrap();
        let content = write + sent[write..].find(r#""content":"#).unwrap();
        assert!(path < content, "{}", &sent[write..]);
    }

    /// One real call with the schema of a role granted the workspace tools
    /// and a skill (B-71). Run with `cargo test -p by-your-leave-model-anthropic
    /// -- --ignored`; it needs the stored key and costs about $0.001.
    #[test]
    #[ignore = "calls the Anthropic API with the stored key; costs money"]
    fn the_api_accepts_a_role_schema_with_tools() {
        let mut c = call(workspace_role_schema());
        c.settings = json!({ "model": "claude-haiku-5-5", "max_tokens": 64, "effort": "low" });
        c.request.messages[0].content = "Reply with work whose path is notes/a.md.".into();
        match call_api(&c) {
            AdapterReply::Ok { exchange } => {
                assert!(exchange.provider_request["output_config"]["format"].is_object());
            }
            AdapterReply::Error { error } => panic!("{}: {}", error.kind, error.message),
        }
    }

    /// One real call that can only be answered with `workspace.write`, the
    /// tool a real pack's role could never propose on v0.6.2 (B-74). About $0.001.
    #[test]
    #[ignore = "calls the Anthropic API with the stored key; costs money"]
    fn the_model_can_propose_a_write() {
        let mut c = call(workspace_role_schema());
        c.settings = json!({ "model": "claude-haiku-5-5", "max_tokens": 400, "effort": "low" });
        c.request.system = "Reply with one JSON object: an action with a tool.".into();
        c.request.messages[0].content =
            "Create the file notes/a.md containing the text hello. Do not read anything first."
                .into();
        let AdapterReply::Ok { exchange } = call_api(&c) else {
            panic!("the call failed");
        };
        // As the model wrote it, key order included.
        eprintln!("reply: {}", exchange.response.text);
        let reply: Value = serde_json::from_str(&exchange.response.text).unwrap();
        assert_eq!(reply["action"]["tool"], "workspace.write", "{reply}");
        assert_eq!(
            reply["action"]["arguments"]["path"], "notes/a.md",
            "{reply}"
        );
    }
}

#[cfg(windows)]
mod credential {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    pub fn read(target: &str) -> Result<String, String> {
        unsafe {
            let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
            CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
                .map_err(|e| e.message())?;
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let key = String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string());
            CredFree(cred as *const _);
            key
        }
    }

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
