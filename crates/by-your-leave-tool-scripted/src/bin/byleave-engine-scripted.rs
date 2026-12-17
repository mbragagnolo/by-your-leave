//! A container engine that answers from a file instead of running anything:
//! it stands in for `docker` in the tests of the tool sandbox's state (P-26),
//! which then run without Docker.
//!
//! It reads `engine.json` beside its own program at each call, and appends
//! each call's arguments, as a JSON array on one line, to `engine.log` there:
//! ```json
//! { "up": true,                     // false: every call fails to connect
//!   "id": "E1", "version": "29.1.2", "kernel": "6.6",   // `docker info`
//!   "open": ["net"],                // routes the probe reports open
//!   "open_in": { "img:2": ["net"] }, // open only in a probe of that image
//!   "missing": ["img:1"],           // images that are not there
//!   "die_on_run": false,            // a tool's run stops the engine
//!   "reply": { "status": "executed", "result": {} } }   // a tool's reply
//! ```
//! With no `reply`, a classify request gets class 1 and any other an
//! executed result.
//!
//! Built only with the `scripted-engine` feature, which the tests ask for:
//! a release build of the workspace leaves it out.

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// The probe's routes, by the key it prints (`container.rs`).
const ROUTES: [&str; 9] = [
    "net", "rootfs", "tool", "supply", "engine", "root", "caps", "privs", "mounts",
];

fn main() {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default();
    let state_path = dir.join("engine.json");
    let mut state: Value = std::fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("engine.log"))
    {
        let _ = writeln!(log, "{}", json!(args));
    }
    if state["up"] == false {
        eprintln!("error during connect: the scripted engine is not running");
        std::process::exit(1);
    }
    let text = |k: &str, d: &str| state[k].as_str().unwrap_or(d).to_owned();
    let listed = |k: &str, v: &str| {
        state[k]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x == v))
    };
    match args.first().map(String::as_str) {
        Some("info") => println!(
            "{}\t{}\t{}",
            text("id", "E1"),
            text("version", "29.1.2"),
            text("kernel", "6.6")
        ),
        Some("version") => println!("linux"),
        Some("image") => {
            let image = args.last().cloned().unwrap_or_default();
            if listed("missing", &image) {
                eprintln!("Error: No such image: {image}");
                std::process::exit(1);
            }
            println!("[\"PATH=/usr/bin\"]");
        }
        Some("ps") | Some("rm") | Some("volume") => {}
        Some("run") => {
            let probe = args.iter().any(|a| a.contains("/sys/class/net"));
            if probe {
                // Routes open only in the image this probe runs in.
                let open_here = |key: &str| {
                    state["open_in"].as_object().is_some_and(|m| {
                        m.iter().any(|(image, routes)| {
                            args.iter().any(|a| a == image)
                                && routes
                                    .as_array()
                                    .is_some_and(|r| r.iter().any(|x| x == key))
                        })
                    })
                };
                for key in ROUTES {
                    let verdict = if listed("open", key) || open_here(key) {
                        "open"
                    } else {
                        "closed"
                    };
                    println!("{key}\t{verdict}\tscripted");
                }
                println!("env\t-\t HOME PATH");
                return;
            }
            if state["die_on_run"] == true {
                state["up"] = json!(false);
                let _ = std::fs::write(&state_path, state.to_string());
                eprintln!("docker: Cannot connect to the Docker daemon.");
                std::process::exit(125);
            }
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            let op = serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|r| r["op"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let reply = match &state["reply"] {
                Value::Null if op == "classify" => {
                    json!({ "status": "classified", "class": 1, "basis": "scripted" })
                }
                Value::Null => json!({ "status": "executed", "result": { "ran": true } }),
                r => r.clone(),
            };
            println!("{reply}");
        }
        _ => {
            eprintln!("the scripted engine does not know {args:?}");
            std::process::exit(2);
        }
    }
}
