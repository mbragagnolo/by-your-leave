//! Issue #87: a llama.cpp server the kernel has just started (D-37) accepts
//! connections at once but answers `HTTP 503 {"error":{"message":"Loading
//! model"}}` until its model is loaded. `byleave-model-chat` failed the call
//! on the first 503 ("model call failed: HTTP 503: Loading model") instead of
//! waiting for the model, within `connect_wait_s`, as it waits for a server
//! that is not listening yet.
//!
//! These drive the adapter as the kernel does: one call on stdin, one reply on
//! stdout, against a stand-in server on this machine.

use by_your_leave_protocol::{
    AdapterCall, AdapterReply, Message, ModelRequest, PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What llama-server answers while it loads its model.
fn loading_model() -> Value {
    json!({ "error": { "code": 503, "message": "Loading model", "type": "unavailable_error" } })
}

fn completion() -> Value {
    json!({
        "model": "qwen3.5-9b",
        "choices": [{ "message": { "role": "assistant", "content": "{\"work\": {}}" }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 12, "completion_tokens": 5 }
    })
}

/// A stand-in llama-server: it answers every request with 503 "Loading
/// model" until `ready_after` has passed since the first request (forever
/// with `None`), then with a completion. Timed from the first request, not
/// from the start, so a slow start of the adapter cannot skip the loading.
/// Stopped when dropped.
struct StandIn {
    base: String,
    loading_replies: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StandIn {
    fn start(ready_after: Option<Duration>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let loading_replies = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (count, halt) = (loading_replies.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut first: Option<Instant> = None;
            while !halt.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let since = first.get_or_insert_with(Instant::now).elapsed();
                        let ready = ready_after.is_some_and(|d| since >= d);
                        if ready {
                            answer(stream, 200, &completion());
                        } else {
                            count.fetch_add(1, Ordering::SeqCst);
                            answer(stream, 503, &loading_model());
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("stand-in server: {e}"),
                }
            }
        });
        StandIn {
            base,
            loading_replies,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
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

/// Make one call through `byleave-model-chat`, as the kernel does.
fn call_adapter(settings: Value) -> AdapterReply {
    let call = AdapterCall {
        protocol: PROTOCOL_VERSION,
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
    serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("reply `{out}`: {e}"))
}

/// #87: the server is still loading its model for 1.5 s after the call
/// first reaches it; the call waits for it, within `connect_wait_s`, and
/// gets the model's reply.
#[test]
fn a_call_waits_while_the_server_is_loading_its_model() {
    let server = StandIn::start(Some(Duration::from_millis(1500)));
    let reply = call_adapter(json!({
        "base_url": server.base, "model": "qwen3.5-9b",
        "timeout_s": 10, "connect_wait_s": 10
    }));
    let AdapterReply::Ok { exchange } = &reply else {
        panic!(
            "expected the call to wait for the model to load and succeed, got {reply:?} \
             after {} `Loading model` replies",
            server.loading_replies.load(Ordering::SeqCst)
        )
    };
    assert_eq!(exchange.response.text, "{\"work\": {}}");
}

/// #87: a server that never finishes loading is waited for only
/// `connect_wait_s`; the call then fails with the 503 in the reason.
#[test]
fn a_server_that_stays_loading_fails_the_call_once_the_wait_runs_out() {
    let server = StandIn::start(None);
    let started = Instant::now();
    let reply = call_adapter(json!({
        "base_url": server.base, "model": "qwen3.5-9b",
        "timeout_s": 10, "connect_wait_s": 2
    }));
    let elapsed = started.elapsed();
    let AdapterReply::Error { error } = &reply else {
        panic!("expected the call to fail, got {reply:?}")
    };
    assert!(
        error.message.contains("503") && error.message.contains("Loading model"),
        "the reason names the 503: {error:?}"
    );
    assert!(
        elapsed >= Duration::from_secs(2),
        "expected the call to wait connect_wait_s (2 s) for the model before failing, \
         it failed after {elapsed:?} and {} `Loading model` replies: {error:?}",
        server.loading_replies.load(Ordering::SeqCst)
    );
    assert!(
        elapsed < Duration::from_secs(20),
        "the wait is bounded: {elapsed:?}"
    );
}
