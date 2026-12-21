//! Invariants from `docs/AGENTS.md` that apply so far. Each test must stay.
//!
//! Invariant 1 (the log is append-only) is also exercised against the real
//! store in `m1_exit_criteria.rs::store_refuses_update_delete_and_replace`.

use std::path::Path;

fn rust_sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Invariant 1, FR-LOG-1: no kernel source contains a statement that could
/// rewrite or remove an event.
#[test]
fn invariant_1_no_code_path_rewrites_the_log() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    assert!(!files.is_empty());

    let forbidden = [
        "update events",
        "delete from events",
        "replace into events",
        "insert or replace",
        "do update",
        "drop table",
        "drop trigger",
        "alter table events",
    ];
    // The one trigger the store may replace guards the blobs, not the
    // events: from format 3 an expired blob may go once its expiry is
    // recorded (D-60). Nothing else may drop a trigger.
    let allowed = "drop trigger if exists blobs_no_delete;";
    for file in files {
        // Collapse whitespace so a statement split over lines is still caught.
        let text = std::fs::read_to_string(&file).unwrap().to_lowercase();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = text.replacen(allowed, "", 1);
        for f in forbidden {
            assert!(!text.contains(f), "{} contains `{f}`", file.display());
        }
    }
}

/// Kernel sources, excluding the helper binaries in `src/bin/`, which run as
/// separate processes.
fn kernel_sources() -> Vec<(std::path::PathBuf, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    files
        .into_iter()
        .filter(|f| !f.components().any(|c| c.as_os_str() == "bin"))
        .map(|f| {
            let text = std::fs::read_to_string(&f).unwrap();
            (f, text)
        })
        .collect()
}

/// Invariant 13, FR-TOOL-3, D-27: no kernel code reads, names or sends a model
/// credential. Only the adapter process does.
#[test]
fn invariant_13_kernel_code_never_touches_a_model_credential() {
    let sources = kernel_sources();
    assert!(!sources.is_empty());
    for (file, text) in sources {
        for needle in [
            "x-api-key",
            "ANTHROPIC_API_KEY",
            "byleave/anthropic",
            // The Vibe adapter's dedicated entry and variable (#117, #121).
            "byleave/vibe",
            "BYLEAVE_VIBE_API_KEY",
            "CredReadW",
            "Bearer ",
        ] {
            assert!(
                !text.contains(needle),
                "{} contains `{needle}`",
                file.display()
            );
        }
    }
}

/// Invariant 6, FR-ACT-1: every effect on the outside world goes through the
/// gateway. No other kernel code starts a process or opens a socket. The one
/// other place that starts processes is `services.rs` (D-37), which starts
/// the background servers adapters need, from configuration, and never talks
/// to them.
#[test]
fn invariant_6_only_the_gateway_starts_processes_or_reaches_out() {
    for (file, text) in kernel_sources() {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        if name != "gateway.rs" && name != "services.rs" {
            for needle in ["Command::new", "process::Command"] {
                assert!(
                    !text.contains(needle),
                    "{} starts a process (`{needle}`); only gateway.rs and services.rs may",
                    file.display()
                );
            }
        }
        // The self-test's localhost listener is the one, temporary exception
        // (B-22); it only ever talks to the probe agent.
        if name != "selftest.rs" {
            for needle in ["TcpStream", "TcpListener", "UdpSocket"] {
                assert!(
                    !text.contains(needle),
                    "{} opens a socket (`{needle}`)",
                    file.display()
                );
            }
        }
    }
}

/// Invariant 8, FR-POL-1: policy decisions are deterministic code. The policy
/// engine calls no model, no tool, no process, no file and no clock.
#[test]
fn invariant_8_the_policy_engine_is_plain_code() {
    let source = kernel_sources()
        .into_iter()
        .find(|(f, _)| f.file_name().is_some_and(|n| n == "policy.rs"))
        .expect("policy.rs")
        .1;
    // Code only: the comments may describe what the engine does not do.
    let policy: String = source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "gateway",
        "ModelRequest",
        "AdapterCall",
        "Command",
        "std::fs",
        "std::net",
        "std::time",
        "SystemTime",
        "Instant",
        "rand",
        "crate::",
    ] {
        assert!(!policy.contains(needle), "policy.rs uses `{needle}`");
    }
}

/// Invariant 12: the kernel knows no domain. No kernel code names a pack, a
/// tool or a domain concept; tools are data in `tools/`, read at start.
/// One exception (D-44): the tool sandbox's transport, `container.rs`, keeps
/// a project's clone in step with the project through git, today the only
/// backend for a versioned workspace. No other kernel file may name it.
#[test]
fn invariant_12_the_kernel_names_no_tool_or_domain() {
    for (file, text) in kernel_sources() {
        let words: Vec<String> = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_lowercase)
            .collect();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        // The second example pack's domain too (M6). The first's, notes, is
        // too common a word to forbid.
        for word in [
            "workspace",
            "git",
            "sprite",
            "shader",
            "calendar",
            "game",
            "errand",
            "errands",
        ] {
            if word == "git" && name == "container.rs" {
                continue;
            }
            assert!(
                !words.iter().any(|w| w == word),
                "{} names `{word}`",
                file.display()
            );
        }
    }
}

/// Invariant 11, FR-DSP-3: nothing polls, and time enters only through the
/// clock. Only `clock.rs` may wait for a length of time or read the time to
/// decide anything; the log's own timestamp is the one other reader.
#[test]
fn invariant_11_only_the_clock_waits_on_time() {
    for (file, text) in kernel_sources() {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        if name != "clock.rs" {
            for needle in [
                "sleep(",
                "recv_timeout",
                "wait_timeout",
                "park_timeout",
                "try_recv",
            ] {
                assert!(
                    !code.contains(needle),
                    "{} waits on time (`{needle}`); only clock.rs may",
                    file.display()
                );
            }
        }
        if name != "clock.rs" && name != "event_log.rs" {
            assert!(
                !code.contains("SystemTime"),
                "{} reads the time; only the clock may",
                file.display()
            );
        }
    }
}

/// Invariant 5, FR-MOD-1: no kernel code calls a model or the network
/// directly. Model calls go through an adapter process via the gateway.
#[test]
fn invariant_5_kernel_code_makes_no_direct_model_or_http_call() {
    for (file, text) in kernel_sources() {
        for needle in [
            "ureq",
            "reqwest",
            "api.anthropic.com",
            // The Mistral host the Vibe adapter's helper will reach (#117,
            // #121); the kernel never names it.
            "api.mistral.ai",
            "https://",
        ] {
            assert!(
                !text.contains(needle),
                "{} contains `{needle}`",
                file.display()
            );
        }
    }
}
