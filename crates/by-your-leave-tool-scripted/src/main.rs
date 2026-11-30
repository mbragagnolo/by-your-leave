//! A tool adapter that answers from its settings instead of touching anything.
//! Used by tests, so the action gateway can be exercised with every class and
//! outcome, fast and repeatably.
//!
//! Settings, all optional, each keyed by tool name:
//! ```json
//! { "results":  { "t.read": { "text": "..." } },   // what execute returns
//!   "classes":  { "t.maybe": 0, "t.unsure": "error" }, // what classify answers
//!   "amounts":  { "t.maybe": 120 },                  // the amount classify gives
//!   "results_by_argument": { "t.check": "key" },     // execute returns arguments[key]
//!   "fail":     { "t.broken": "simulated failure" },
//!   "sleep_ms": { "t.slow": 30000 },
//!   "crash":    { "t.crash": true },                 // exit with no reply
//!   "supply_files": { "t.fetch": { "name": "text" } }, // written to `supply_dir`
//!   "credential": "byleave-test/tool" }
//! ```
//! With `credential`, execute reads that entry from the OS credential store, as
//! a real adapter would read its key, and reports only that it did. The secret
//! itself never leaves this process (FR-TOOL-3).

use by_your_leave_protocol::tool::{ToolCall, ToolReply};
use by_your_leave_protocol::{MAX_LINE_BYTES, check_protocol};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

fn main() {
    let mut line = String::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line);
    let reply = match serde_json::from_str::<ToolCall>(&line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => handle(&call),
            Err(message) => ToolReply::Error { message },
        },
        Err(e) => ToolReply::Error {
            message: format!("bad request: {e}"),
        },
    };
    let _ = writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string(&reply).unwrap()
    );
}

fn handle(call: &ToolCall) -> ToolReply {
    let s = &call.settings;
    let t = call.tool.as_str();
    match call.op.as_str() {
        "classify" => match &s["classes"][t] {
            Value::Number(n) => ToolReply::Classified {
                class: n.as_u64().unwrap_or(3) as u8,
                basis: format!("scripted class for `{t}`"),
                amount: s["amounts"][t].as_u64(),
            },
            _ => ToolReply::Error {
                message: format!("cannot tell the class of `{t}`"),
            },
        },
        "execute" => {
            if let Some(ms) = s["sleep_ms"][t].as_u64() {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            if s["crash"][t] == true {
                std::process::exit(3);
            }
            if let Some(message) = s["fail"][t].as_str() {
                return ToolReply::Error {
                    message: message.into(),
                };
            }
            let mut result = match (&s["results"][t], s["results_by_argument"][t].as_str()) {
                (_, Some(key)) => call.arguments[key].clone(),
                (Value::Null, None) => json!({ "ok": true }),
                (v, None) => v.clone(),
            };
            // D-83: a fetching tool writes what it fetched into the
            // project's supply folder, and reports the folder it was given.
            if let (Some(dir), Some(map)) = (&call.supply_dir, result.as_object_mut()) {
                map.insert("supply_dir".into(), json!(dir));
            }
            if let (Some(files), Some(dir)) = (s["supply_files"][t].as_object(), &call.supply_dir) {
                for (name, text) in files {
                    let path = std::path::Path::new(dir).join(name);
                    if let Err(e) = std::fs::write(&path, text.as_str().unwrap_or_default()) {
                        return ToolReply::Error {
                            message: format!("write {}: {e}", path.display()),
                        };
                    }
                }
            }
            if let Some(target) = s["credential"].as_str() {
                match read_credential(target) {
                    Ok(secret) => {
                        // Use it the way a real adapter would, then report
                        // only its length.
                        result["authenticated_with_bytes"] = json!(secret.len());
                    }
                    Err(e) => {
                        return ToolReply::Error {
                            message: format!("credential: {e}"),
                        };
                    }
                }
            }
            ToolReply::Executed { result }
        }
        // FR-ACT-9: the simulator reports instead of acting.
        "simulate" => ToolReply::Executed {
            result: json!({ "simulated": true, "tool": t, "arguments": call.arguments }),
        },
        // FR-ACT-8: undo the action whose execute returned `result`.
        "undo" => ToolReply::Executed {
            result: json!({ "undone": call.result }),
        },
        other => ToolReply::Error {
            message: format!("unknown operation `{other}`"),
        },
    }
}

#[cfg(windows)]
fn read_credential(target: &str) -> Result<String, String> {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    use windows::core::HSTRING;
    unsafe {
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, None, &mut cred)
            .map_err(|e| e.message())?;
        let c = &*cred;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let secret = String::from_utf8_lossy(bytes).into_owned();
        CredFree(cred as *const _);
        Ok(secret)
    }
}

#[cfg(not(windows))]
fn read_credential(_target: &str) -> Result<String, String> {
    Err("no credential store on this platform".into())
}
