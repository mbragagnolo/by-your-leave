//! Functional tests for issue #116: `byleave-model-chat` reads a reply whose
//! `message.content` is a list of blocks, as Mistral's reasoning models give
//! (`[{"type":"thinking",...}, {"type":"text","text":"..."}]`), not only a
//! string. Written from the brief alone, before the build.
//!
//! These drive the adapter as the kernel does: one call on stdin, one reply on
//! stdout, against a stand-in server on this machine. No key, no network.
//!
//! Run alone: `cargo test -p by-your-leave-model-chat --test issue116_content_blocks`

use by_your_leave_protocol::{
    AdapterCall, AdapterReply, Message, ModelRequest, PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A real Mistral reply (from the brief), with a reasoning block before the
/// text. The thinking block's own inner list holds a `{"type":"text"}` item:
/// only the top-level blocks' types count.
fn mistral_reply() -> Value {
    json!({
        "model": "mistral-5-0-nano",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": [
                    { "type": "thinking", "thinking": [{ "type": "text", "text": "THOUGHT_NOT_REPLY" }] },
                    { "type": "text", "text": "{\"words\":[\"CANARY_SYSTEM\",\"CANARY_PROMPT\"]}" }
                ]
            },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 88,
            "completion_tokens": 855,
            "total_tokens": 943,
            "prompt_tokens_details": { "cached_tokens": 32 },
            "completion_tokens_details": { "reasoning_tokens": 838 }
        }
    })
}

/// A reply whose `message` is `message` and whose finish reason is `finish`.
fn reply_with(message: Value, finish: &str) -> Value {
    json!({
        "model": "mistral-large-4-0",
        "choices": [{ "message": message, "finish_reason": finish }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 20 }
    })
}

/// A reply whose `message.content` is `content`.
fn content_reply(content: Value, finish: &str) -> Value {
    reply_with(json!({ "role": "assistant", "content": content }), finish)
}

/// A stand-in chat server that answers one request with `reply`, HTTP 200.
/// It gives up after 30 s with no request, so a call that never reaches it
/// cannot hang the test.
fn serve_once(reply: Value) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => return answer(stream, 200, &reply),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("stand-in server: {e}"),
            }
        }
    });
    (base, thread)
}

/// Read one HTTP request and answer it, closing the connection.
fn answer(stream: TcpStream, status: u16, reply: &Value) {
    stream.set_nonblocking(false).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let text = reply.to_string();
    let mut out = stream;
    let _ = write!(
        out,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
}

/// The adapter process, killed when dropped if it is still running.
struct Adapter(Child);

impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Make one call through `byleave-model-chat`, as the kernel does, against a
/// stand-in that answers `server_reply`.
fn call_with(server_reply: Value) -> AdapterReply {
    let (base, server) = serve_once(server_reply);
    let call = AdapterCall {
        protocol: PROTOCOL_VERSION,
        settings: json!({
            "base_url": base, "model": "mistral-large-4-0",
            "max_tokens": 8000, "timeout_s": 10, "connect_wait_s": 5
        }),
        request: ModelRequest {
            system: "List every word starting with CANARY you can see.".into(),
            messages: vec![Message {
                role: Speaker::User,
                content: "CANARY_PROMPT".into(),
                breaks: vec![],
            }],
            output_schema: Some(json!({ "type": "object" })),
        },
    };
    let mut adapter = Adapter(
        Command::new(env!("CARGO_BIN_EXE_byleave-model-chat"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut stdin = adapter.0.stdin.take().unwrap();
    writeln!(stdin, "{}", serde_json::to_string(&call).unwrap()).unwrap();
    drop(stdin);
    let mut out = String::new();
    adapter
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    server.join().unwrap();
    serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("reply `{out}`: {e}"))
}

/// The `Ok` exchange of `reply`, or a panic naming what came back instead.
fn ok(reply: &AdapterReply) -> &by_your_leave_protocol::Exchange {
    match reply {
        AdapterReply::Ok { exchange } => exchange,
        other => panic!("expected AdapterReply::Ok, got {other:?}"),
    }
}

/// The error of `reply`, or a panic naming what came back instead.
fn error(reply: &AdapterReply) -> &by_your_leave_protocol::AdapterError {
    match reply {
        AdapterReply::Error { error } => error,
        other => panic!("expected AdapterReply::Error, got {other:?}"),
    }
}

/// Done when: "`byleave-model-chat`, given a reply whose `message.content` is
/// a list of blocks, returns `AdapterReply::Ok`. Its `response.text` is the
/// text of the `text` blocks, joined in order, and nothing of the `thinking`
/// blocks."
#[test]
fn a_reply_of_content_blocks_is_ok_with_the_text_blocks_text() {
    let reply = call_with(mistral_reply());
    let exchange = ok(&reply);
    assert_eq!(
        exchange.response.text,
        "{\"words\":[\"CANARY_SYSTEM\",\"CANARY_PROMPT\"]}"
    );
    assert!(
        !exchange.response.text.contains("THOUGHT_NOT_REPLY"),
        "nothing of the thinking block: {:?}",
        exchange.response.text
    );
}

/// Behavior: "`response.text` is every block with `\"type\": \"text\"`, its
/// `text` joined in order with nothing between."
#[test]
fn several_text_blocks_are_joined_in_order_with_nothing_between() {
    let reply = call_with(content_reply(
        json!([
            { "type": "text", "text": "{\"a\":" },
            { "type": "thinking", "thinking": [{ "type": "text", "text": "hmm" }] },
            { "type": "text", "text": "1," },
            { "type": "text", "text": "\"b\":2}" }
        ]),
        "stop",
    ));
    assert_eq!(ok(&reply).response.text, "{\"a\":1,\"b\":2}");
}

/// Behavior: "Blocks of any other type (`thinking`, or a type not known yet)
/// are left out of `text`."
#[test]
fn blocks_of_a_type_not_known_yet_are_left_out_of_the_text() {
    let reply = call_with(content_reply(
        json!([
            { "type": "reference", "text": "UNKNOWN_TYPE_TEXT", "reference_ids": [1] },
            { "type": "text", "text": "{\"ok\":true}" },
            { "type": "image_url", "text": "ANOTHER_UNKNOWN", "image_url": "x" }
        ]),
        "stop",
    ));
    assert_eq!(ok(&reply).response.text, "{\"ok\":true}");
}

/// Behavior: "The whole reply, thinking included, stays in
/// `provider_response` as today."
#[test]
fn the_whole_reply_with_its_thinking_stays_in_provider_response() {
    let server_reply = mistral_reply();
    let reply = call_with(server_reply.clone());
    let exchange = ok(&reply);
    assert_eq!(exchange.provider_response, server_reply);
}

/// Behavior: "`stop_reason`, `model_version`, input and output tokens and
/// `cache_read_tokens` → read as today. Mistral gives `usage.prompt_tokens`,
/// `usage.completion_tokens` (reasoning included) and
/// `usage.prompt_tokens_details.cached_tokens`."
#[test]
fn a_content_block_reply_s_usage_stop_reason_and_model_are_read() {
    let reply = call_with(mistral_reply());
    let r = &ok(&reply).response;
    assert_eq!(r.stop_reason, "stop");
    assert_eq!(r.model_version, "mistral-5-0-nano");
    assert_eq!(r.input_tokens, 88);
    assert_eq!(r.output_tokens, 855, "reasoning tokens included");
    assert_eq!(r.cache_read_tokens, 32);
}

/// Behavior: "A list with no `text` block, or only empty ones, (e.g. the
/// model spent `max_tokens` thinking, `finish_reason` `length`) →
/// `bad_response`, whose message names the finish reason: \"the reply has no
/// text content (finish_reason `length`)\"."
#[test]
fn a_list_with_only_thinking_is_a_bad_response_naming_the_finish_reason() {
    let reply = call_with(content_reply(
        json!([
            { "type": "thinking", "thinking": [{ "type": "text", "text": "still thinking" }] }
        ]),
        "length",
    ));
    let error = error(&reply);
    assert_eq!(error.kind, "bad_response");
    assert!(
        error.message.contains("no text content") && error.message.contains("length"),
        "the message names the finish reason: {error:?}"
    );
}

/// Behavior: "A list with no `text` block, or only empty ones, ... →
/// `bad_response`, whose message names the finish reason".
#[test]
fn a_list_of_only_empty_text_blocks_is_a_bad_response_naming_the_finish_reason() {
    let reply = call_with(content_reply(
        json!([
            { "type": "thinking", "thinking": [{ "type": "text", "text": "…" }] },
            { "type": "text", "text": "" },
            { "type": "text", "text": "" }
        ]),
        "length",
    ));
    let error = error(&reply);
    assert_eq!(error.kind, "bad_response");
    assert!(
        error.message.contains("no text content") && error.message.contains("length"),
        "the message names the finish reason: {error:?}"
    );
}

/// Behavior: "A list with no `text` block ... → `bad_response`": the empty
/// list is the list with no block at all.
#[test]
fn an_empty_list_is_a_bad_response_naming_the_finish_reason() {
    let reply = call_with(content_reply(json!([]), "stop"));
    let error = error(&reply);
    assert_eq!(error.kind, "bad_response");
    assert!(
        error.message.contains("no text content") && error.message.contains("stop"),
        "the message names the finish reason: {error:?}"
    );
}

/// Behavior: "`message.content` a string → as today, unchanged."
#[test]
fn a_string_content_is_the_text_as_today() {
    let reply = call_with(content_reply(json!("{\"work\": {}}"), "stop"));
    let r = &ok(&reply).response;
    assert_eq!(r.text, "{\"work\": {}}");
    assert_eq!(r.stop_reason, "stop");
    assert_eq!(r.input_tokens, 10);
    assert_eq!(r.output_tokens, 20);
}

/// Behavior: "`message.content` null or absent → `bad_response`, \"the reply
/// has no message content\", as today."
#[test]
fn a_null_content_is_a_bad_response_as_today() {
    let reply = call_with(content_reply(Value::Null, "stop"));
    let error = error(&reply);
    assert_eq!(error.kind, "bad_response");
    assert!(
        error.message.contains("no message content"),
        "as today: {error:?}"
    );
}

/// Behavior: "`message.content` null or absent → `bad_response`, \"the reply
/// has no message content\", as today."
#[test]
fn an_absent_content_is_a_bad_response_as_today() {
    let reply = call_with(reply_with(json!({ "role": "assistant" }), "stop"));
    let error = error(&reply);
    assert_eq!(error.kind, "bad_response");
    assert!(
        error.message.contains("no message content"),
        "as today: {error:?}"
    );
}

/// Behavior: "A refusal or `content_filter` → `refusal`, as today, whatever
/// the shape of `content`." A refusal beside a list of blocks.
#[test]
fn a_refusal_beside_content_blocks_is_a_refusal() {
    let reply = call_with(reply_with(
        json!({
            "role": "assistant",
            "refusal": "I can't help with that.",
            "content": [{ "type": "text", "text": "{\"ok\":true}" }]
        }),
        "stop",
    ));
    assert_eq!(error(&reply).kind, "refusal");
}

/// Behavior: "A refusal or `content_filter` → `refusal`, as today, whatever
/// the shape of `content`." A `content_filter` finish with a list of blocks.
#[test]
fn a_content_filter_finish_with_content_blocks_is_a_refusal() {
    let reply = call_with(content_reply(
        json!([
            { "type": "thinking", "thinking": [{ "type": "text", "text": "…" }] },
            { "type": "text", "text": "{\"ok\":true}" }
        ]),
        "content_filter",
    ));
    assert_eq!(error(&reply).kind, "refusal");
}
