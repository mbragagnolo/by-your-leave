//! Issue #88: `byleave-model-chat` reads a hosted provider's key from the
//! Windows Credential Manager entry its binding names (`api_key_credential`),
//! but nothing stores a key there in the form it reads: the adapter has no
//! `set-key` command, and `cmdkey` stores the key as UTF-16LE. So a hosted
//! provider cannot be used in practice.
//!
//! The round trip the issue asks for, driven as a user and the kernel do: the
//! key goes in on stdin with `byleave-model-chat set-key <target>`, then a call
//! whose binding names that target sends that key to the provider.
//!
//! The entry is this test's own (`byleave/test-...`), holds an obviously fake
//! key, and is deleted when the test ends, whether it passes or fails.
#![cfg(windows)]

use by_your_leave_protocol::{
    AdapterCall, AdapterReply, Message, ModelRequest, PROTOCOL_VERSION, Speaker,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
use windows::core::HSTRING;

/// An obviously fake key: never a real one.
const FAKE_KEY: &str = "sk-fake-issue88-not-a-real-key";

/// A Credential Manager entry of this test's own, deleted when dropped.
struct TestCredential(String);

impl TestCredential {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        TestCredential(format!(
            "byleave/test-issue88-{}-{nanos}",
            std::process::id()
        ))
    }
}

impl Drop for TestCredential {
    fn drop(&mut self) {
        unsafe {
            let _ = CredDeleteW(&HSTRING::from(self.0.as_str()), CRED_TYPE_GENERIC, None);
        }
    }
}

/// An adapter process, killed when dropped if it is still running.
struct Adapter(Child);

impl Drop for Adapter {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Run `byleave-model-chat` with `args`, `input` on stdin; its stdout.
fn run_adapter(args: &[&str], input: &str) -> String {
    let mut adapter = Adapter(
        Command::new(env!("CARGO_BIN_EXE_byleave-model-chat"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut stdin = adapter.0.stdin.take().unwrap();
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let mut out = String::new();
    adapter
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let _ = adapter.0.wait();
    out
}

/// A stand-in hosted provider: it answers every request with a completion
/// and records the `authorization` header each one carried. Stopped when
/// dropped.
struct Provider {
    base: String,
    authorizations: Arc<Mutex<Vec<Option<String>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Provider {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let authorizations = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, halt) = (authorizations.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !halt.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let auth = answer(stream);
                        seen.lock().unwrap().push(auth);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("stand-in provider: {e}"),
                }
            }
        });
        Provider {
            base,
            authorizations,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Read one HTTP request, answer it with a completion and close the
/// connection; the request's `authorization` header, if it had one.
fn answer(stream: TcpStream) -> Option<String> {
    stream.set_nonblocking(false).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0usize;
    let mut authorization = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return authorization;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        if lower.starts_with("authorization:") {
            authorization = Some(line["authorization:".len()..].trim().to_owned());
        }
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let text = json!({
        "model": "hosted-model",
        "choices": [{ "message": { "role": "assistant", "content": "{\"work\": {}}" }, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 12, "completion_tokens": 5 }
    })
    .to_string();
    let mut out = stream;
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
        text.len()
    );
    authorization
}

/// One call through `byleave-model-chat`, as the kernel makes it.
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
    let line = format!("{}\n", serde_json::to_string(&call).unwrap());
    let out = run_adapter(&[], &line);
    serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("reply `{out}`: {e}"))
}

/// #88: a key stored with `byleave-model-chat set-key <target>` is the key a
/// call whose binding names that target sends to the hosted provider.
#[test]
fn a_key_stored_with_set_key_is_sent_by_a_call_that_names_its_entry() {
    let credential = TestCredential::new();
    let provider = Provider::start();

    let stored = run_adapter(&["set-key", &credential.0], &format!("{FAKE_KEY}\n"));

    let reply = call_adapter(json!({
        "base_url": provider.base, "model": "hosted-model",
        "api_key_credential": credential.0,
        "timeout_s": 10, "connect_wait_s": 0
    }));
    let AdapterReply::Ok { exchange } = &reply else {
        panic!(
            "expected the call to read the key stored by `set-key {}` and succeed, \
             got {reply:?}; `set-key` printed `{}`",
            credential.0,
            stored.trim()
        )
    };
    assert_eq!(exchange.response.text, "{\"work\": {}}");
    assert_eq!(
        provider.authorizations.lock().unwrap().as_slice(),
        [Some(format!("Bearer {FAKE_KEY}"))],
        "the provider gets the key `set-key` stored, as a bearer token"
    );
}
