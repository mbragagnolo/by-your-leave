//! Model adapter for any server with the OpenAI-style chat-completions API
//! (D-34): Ollama, LM Studio, llama.cpp, vLLM, and hosted providers that offer
//! it. Runs as its own process, one call each (D-27).
//!
//! Settings (from the model binding):
//! ```json
//! { "base_url": "http://localhost:11434/v1", "model": "qwen3:14b",
//!   "max_tokens": 4000, "temperature": 0.2,
//!   "structured": "json_schema",
//!   "api_key_credential": "byleave/some-provider",
//!   "timeout_s": 600, "connect_wait_s": 30, "extra": { } }
//! ```
//! Only `base_url` and `model` are required. `structured` is how the reply
//! format is asked for: `json_schema` (the default), `json_object`, or `none`
//! (the prompt alone). The kernel checks the reply either way. With
//! `api_key_credential`, the key is read from that Windows Credential Manager
//! entry and sent only as a header; it never appears in what is returned to
//! the kernel. Store the key once with `byleave-model-chat set-key
//! byleave/<name>`, the key on stdin (#88); an entry made with
//! `cmdkey /generic` reads too. `connect_wait_s` is how long to wait for a server that is not
//! ready yet, such as one the kernel has just started (D-37): not listening,
//! or answering 503 while it loads its model (#87). `extra` is
//! merged into the request body as is, for options a
//! server has and this adapter does not name.
//!
//! The reply's `message.content` is read as a string, or as a list of blocks
//! as Mistral's reasoning models give it: the `text` blocks are the reply,
//! and a `thinking` block is left in the logged response only (#116).

use by_your_leave_protocol::{
    AdapterCall, AdapterError, AdapterReply, Exchange, MAX_LINE_BYTES, ModelResponse, Speaker,
    check_protocol,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::time::{Duration, Instant};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("set-key") {
        std::process::exit(match set_key(std::env::args().nth(2)) {
            Ok(target) => {
                println!("stored in Windows Credential Manager as `{target}`");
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

/// `byleave-model-chat set-key <target>`: the key on stdin, never in an
/// argument (invariant 13), stored as UTF-8 under the binding's
/// `api_key_credential` (#88).
fn set_key(target: Option<String>) -> Result<String, String> {
    let target = target.ok_or(
        "usage: byleave-model-chat set-key byleave/<name>   (the key on stdin)".to_owned(),
    )?;
    key_target(&target)?;
    let mut key = String::new();
    io::stdin()
        .lock()
        .take(64 * 1024)
        .read_to_string(&mut key)
        .map_err(|e| format!("read the key: {e}"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err("no key on stdin: nothing stored".into());
    }
    credential::write(&target, key).map_err(|e| format!("could not store the key: {e}"))?;
    Ok(target)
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
fn build_body(call: &AdapterCall) -> Result<Value, String> {
    let s = &call.settings;
    let model = s["model"].as_str().ok_or("settings.model is required")?;
    let mut messages = vec![json!({ "role": "system", "content": call.request.system })];
    for m in &call.request.messages {
        let role = match m.role {
            Speaker::User => "user",
            Speaker::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": m.content }));
    }
    let mut body = json!({ "model": model, "messages": messages, "stream": false });
    if let Some(n) = s["max_tokens"].as_u64() {
        body["max_tokens"] = json!(n);
    }
    if let Some(t) = s["temperature"].as_f64() {
        body["temperature"] = json!(t);
    }
    match (
        s["structured"].as_str().unwrap_or("json_schema"),
        &call.request.output_schema,
    ) {
        ("json_schema", Some(schema)) => {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": "proposal", "schema": schema, "strict": false }
            });
        }
        ("json_object", Some(_)) => body["response_format"] = json!({ "type": "json_object" }),
        ("json_schema" | "json_object" | "none", _) => {}
        (other, _) => {
            return Err(format!(
                "settings.structured `{other}` is not one of json_schema, json_object, none"
            ));
        }
    }
    if let Some(extra) = s["extra"].as_object() {
        for (k, v) in extra {
            body[k] = v.clone();
        }
    }
    Ok(body)
}

/// Why a reply carries no text to return.
#[derive(Debug, PartialEq)]
enum NoReply {
    /// `content` is null, absent, or neither a string nor a list.
    Absent,
    /// `content` is a list of blocks with no non-empty `text` block.
    NoText,
}

/// The reply's text from `message.content`: a string as it is, or a list of
/// blocks, as Mistral's reasoning models give, whose top-level `text` blocks
/// are joined in order (#116). A `thinking` block, or any other type, is not
/// part of the reply; it stays in the logged provider response.
fn reply_text(content: &Value) -> Result<String, NoReply> {
    match content {
        Value::String(s) => Ok(s.clone()),
        Value::Array(blocks) => {
            let text: String = blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect();
            if text.is_empty() {
                Err(NoReply::NoText)
            } else {
                Ok(text)
            }
        }
        _ => Err(NoReply::Absent),
    }
}

/// Turn the server's reply into the internal response.
fn parse_reply(status: u16, text: &str, body: Value, latency_ms: u64) -> AdapterReply {
    let raw: Value =
        serde_json::from_str(text).unwrap_or_else(|_| json!({ "unparsed_body": text }));
    if status != 200 {
        let message = format!(
            "HTTP {status}: {}",
            raw["error"]["message"]
                .as_str()
                .or_else(|| raw["error"].as_str())
                .unwrap_or("error")
        );
        return fail("http_status", message, Some(body), Some(raw), latency_ms);
    }
    let choice = &raw["choices"][0];
    let message = &choice["message"];
    let finish = choice["finish_reason"].as_str().unwrap_or("").to_owned();
    if message["refusal"].as_str().is_some_and(|r| !r.is_empty()) || finish == "content_filter" {
        return fail(
            "refusal",
            format!(
                "the model declined the request: {}",
                message["refusal"].as_str().unwrap_or(&finish)
            ),
            Some(body),
            Some(raw),
            latency_ms,
        );
    }
    let text = match reply_text(&message["content"]) {
        Ok(text) => text,
        Err(why) => {
            let message = match why {
                NoReply::Absent => "the reply has no message content".to_owned(),
                NoReply::NoText => {
                    format!("the reply has no text content (finish_reason `{finish}`)")
                }
            };
            return fail("bad_response", message, Some(body), Some(raw), latency_ms);
        }
    };
    let response = ModelResponse {
        text,
        stop_reason: finish,
        model_version: raw["model"]
            .as_str()
            .or_else(|| body["model"].as_str())
            .unwrap_or("")
            .to_owned(),
        input_tokens: raw["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: raw["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        // Chat-completions servers count cached tokens inside `prompt_tokens`
        // and name them here; none bills a write apart (B-73).
        cache_read_tokens: raw["usage"]["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .unwrap_or(0),
        cache_write_tokens: 0,
        model_requests: None,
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

fn call_api(call: &AdapterCall) -> AdapterReply {
    let s = &call.settings;
    let body = match build_body(call) {
        Ok(b) => b,
        Err(e) => return fail("settings", e, None, None, 0),
    };
    let Some(base) = s["base_url"].as_str() else {
        return fail(
            "settings",
            "settings.base_url is required".into(),
            Some(body),
            None,
            0,
        );
    };
    let url = format!("{}/chat/completions", base.trim_end_matches('/'));
    let key = match s["api_key_credential"].as_str() {
        None => None,
        Some(target) => match credential::read(target) {
            Ok(k) => Some(k),
            Err(e) => {
                return fail(
                    "credential",
                    format!("no API key in Windows Credential Manager entry `{target}` ({e})"),
                    Some(body),
                    None,
                    0,
                );
            }
        },
    };

    let timeout = Duration::from_secs(s["timeout_s"].as_u64().unwrap_or(600));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into();
    let send = || {
        let mut req = agent.post(&url).header("content-type", "application/json");
        if let Some(k) = &key {
            req = req.header("authorization", format!("Bearer {k}"));
        }
        // Schema properties go out in their `required` order (B-74).
        req.send(by_your_leave_protocol::ordered::to_string(&body))
    };
    // A local server the kernel has just started (D-37) may not be listening
    // yet, or may be listening and still loading its model (llama-server
    // answers 503 until then, #87): wait for it, up to `connect_wait_s` from
    // the first try. A hosted provider's 503 waits the same bounded time.
    let wait = Duration::from_secs(s["connect_wait_s"].as_u64().unwrap_or(30));
    let started = Instant::now();
    let sent = loop {
        let sent = send();
        let not_ready = match &sent {
            Err(e) => refused(e),
            Ok(r) => r.status().as_u16() == 503,
        };
        if !not_ready || started.elapsed() >= wait {
            break sent;
        }
        drop(sent);
        std::thread::sleep(Duration::from_millis(250));
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    drop(key);

    let mut response = match sent {
        Ok(r) => r,
        Err(e) => return fail("transport", e.to_string(), Some(body), None, latency_ms),
    };
    let status = response.status().as_u16();
    match response
        .body_mut()
        .with_config()
        .limit(MAX_LINE_BYTES as u64)
        .read_to_string()
    {
        Ok(text) => parse_reply(status, &text, body, latency_ms),
        Err(e) => fail("transport", e.to_string(), Some(body), None, latency_ms),
    }
}

/// Nothing is listening at the address (yet).
fn refused(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::Io(io) => io.kind() == std::io::ErrorKind::ConnectionRefused,
        ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

/// The entry `set-key` may write: one of the adapter's own, under
/// `byleave/`, never another program's credential (#88).
fn key_target(target: &str) -> Result<&str, String> {
    match target.strip_prefix("byleave/") {
        Some(rest)
            if !rest.is_empty() && !rest.chars().any(|c| c.is_whitespace() || c.is_control()) =>
        {
            Ok(target)
        }
        _ => Err(format!(
            "`{target}` is not an entry of this adapter's: name one under `byleave/`, such as `byleave/openrouter`"
        )),
    }
}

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
            let key = super::blob_text(bytes);
            CredFree(cred as *const _);
            key
        }
    }

    /// Store `secret` as UTF-8, as `byleave-model-anthropic set-key` does.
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
    use by_your_leave_protocol::{Message, ModelRequest, PROTOCOL_VERSION};
    use std::io::{BufReader, Write};
    use std::net::TcpListener;

    fn call(settings: Value) -> AdapterCall {
        AdapterCall {
            protocol: PROTOCOL_VERSION,
            settings,
            request: ModelRequest {
                system: "Be brief.".into(),
                messages: vec![Message {
                    role: Speaker::User,
                    content: "Six times seven?".into(),
                    breaks: vec![],
                }],
                output_schema: Some(json!({ "type": "object" })),
            },
        }
    }

    /// A one-shot server speaking just enough HTTP: it records the request
    /// body and answers with `reply`.
    fn serve_once(status: u16, reply: Value) -> (String, std::thread::JoinHandle<Value>) {
        serve(vec![(status, reply)])
    }

    /// A server answering one request per reply, in order, on a connection
    /// each: it records the last request's body.
    fn serve(replies: Vec<(u16, Value)>) -> (String, std::thread::JoinHandle<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut last = Value::Null;
            for (status, reply) in replies {
                last = answer(&listener, status, &reply);
            }
            last
        });
        (base, handle)
    }

    fn answer(listener: &TcpListener, status: u16, reply: &Value) -> Value {
        {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0usize;
            let mut path = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if path.is_empty() {
                    path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            let text = reply.to_string();
            let mut out = stream;
            write!(
                out,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
            let mut got: Value = serde_json::from_slice(&body).unwrap();
            got["_path"] = json!(path);
            got
        }
    }

    #[test]
    fn a_call_is_translated_both_ways() {
        let (base, server) = serve_once(
            200,
            json!({
                "model": "qwen3:14b",
                "choices": [{ "message": { "role": "assistant", "content": "{\"work\": {}}" }, "finish_reason": "stop" }],
                "usage": { "prompt_tokens": 12, "completion_tokens": 5 }
            }),
        );
        let reply = call_api(&call(
            json!({ "base_url": base, "model": "qwen3:14b", "temperature": 0.1, "extra": { "seed": 7 } }),
        ));
        let sent = server.join().unwrap();
        assert_eq!(sent["_path"], "/v1/chat/completions");
        assert_eq!(sent["model"], "qwen3:14b");
        assert_eq!(
            sent["messages"][0],
            json!({ "role": "system", "content": "Be brief." })
        );
        assert_eq!(sent["messages"][1]["role"], "user");
        assert_eq!(sent["response_format"]["type"], "json_schema");
        assert_eq!(sent["seed"], 7);
        let AdapterReply::Ok { exchange } = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(exchange.response.text, "{\"work\": {}}");
        assert_eq!(exchange.response.model_version, "qwen3:14b");
        assert_eq!(
            (
                exchange.response.input_tokens,
                exchange.response.output_tokens
            ),
            (12, 5)
        );
    }

    /// #88: `set-key` writes only the adapter's own entries.
    #[test]
    fn set_key_writes_only_an_entry_under_byleave() {
        assert_eq!(key_target("byleave/openrouter"), Ok("byleave/openrouter"));
        for bad in [
            "",
            "byleave/",
            "openrouter",
            "Byleave/x",
            "git:https://github.com",
            "byleave/a b",
        ] {
            assert!(key_target(bad).is_err(), "{bad:?}");
        }
    }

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

    /// #87: llama-server answers 503 "Loading model" until its model is
    /// loaded; the call waits for it, within `connect_wait_s`.
    #[test]
    fn a_server_still_loading_its_model_is_waited_for() {
        let loading = json!({ "error": { "code": 503, "message": "Loading model", "type": "unavailable_error" } });
        let (base, server) = serve(vec![
            (503, loading.clone()),
            (503, loading),
            (
                200,
                json!({
                    "model": "m",
                    "choices": [{ "message": { "role": "assistant", "content": "{}" }, "finish_reason": "stop" }],
                    "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
                }),
            ),
        ]);
        let reply = call_api(&call(
            json!({ "base_url": base, "model": "m", "connect_wait_s": 10 }),
        ));
        // Asserted first: a call that does not wait leaves the server
        // waiting for requests that never come.
        assert!(matches!(reply, AdapterReply::Ok { .. }), "{reply:?}");
        server.join().unwrap();
    }

    /// #116: content is a string, or a list of blocks of which only the
    /// top-level `text` blocks are the reply.
    #[test]
    fn the_reply_text_is_the_string_or_the_text_blocks_joined() {
        assert_eq!(reply_text(&json!("{}")), Ok("{}".to_owned()));
        assert_eq!(reply_text(&json!("")), Ok(String::new()));
        assert_eq!(
            reply_text(&json!([
                { "type": "thinking", "thinking": [{ "type": "text", "text": "no" }] },
                { "type": "text", "text": "{\"a\":" },
                { "type": "image_url", "text": "no" },
                { "type": "text", "text": "1}" }
            ])),
            Ok("{\"a\":1}".to_owned())
        );
    }

    #[test]
    fn content_with_no_text_is_told_apart_from_no_content() {
        for none in [
            json!([]),
            json!([{ "type": "thinking", "thinking": [{ "type": "text", "text": "x" }] }]),
            json!([{ "type": "text", "text": "" }, { "type": "text" }]),
        ] {
            assert_eq!(reply_text(&none), Err(NoReply::NoText), "{none}");
        }
        for absent in [json!(null), json!(5), json!({ "text": "x" })] {
            assert_eq!(reply_text(&absent), Err(NoReply::Absent), "{absent}");
        }
    }

    #[test]
    fn without_structured_output_only_the_prompt_asks_for_the_format() {
        let body = build_body(&call(json!({ "model": "m", "structured": "none" }))).unwrap();
        assert!(body.get("response_format").is_none());
        assert!(build_body(&call(json!({ "model": "m", "structured": "xml" }))).is_err());
    }

    #[test]
    fn errors_and_refusals_are_failed_calls() {
        let (base, server) = serve_once(404, json!({ "error": { "message": "model not found" } }));
        let reply = call_api(&call(json!({ "base_url": base, "model": "nope" })));
        server.join().unwrap();
        assert!(
            matches!(&reply, AdapterReply::Error { error } if error.kind == "http_status" && error.message.contains("model not found"))
        );

        let refused = parse_reply(
            200,
            &json!({ "choices": [{ "message": { "content": null, "refusal": "no" }, "finish_reason": "stop" }] }).to_string(),
            json!({}),
            0,
        );
        assert!(matches!(&refused, AdapterReply::Error { error } if error.kind == "refusal"));

        let unreachable = call_api(&call(
            json!({ "base_url": "http://127.0.0.1:9/v1", "model": "m", "timeout_s": 5, "connect_wait_s": 0 }),
        ));
        assert!(matches!(&unreachable, AdapterReply::Error { error } if error.kind == "transport"));

        // With a wait, nothing listening is retried for that long first.
        let started = Instant::now();
        let waited = call_api(&call(
            json!({ "base_url": "http://127.0.0.1:9/v1", "model": "m", "connect_wait_s": 2 }),
        ));
        assert!(matches!(&waited, AdapterReply::Error { error } if error.kind == "transport"));
        assert!(started.elapsed() >= Duration::from_secs(2));
    }
}
