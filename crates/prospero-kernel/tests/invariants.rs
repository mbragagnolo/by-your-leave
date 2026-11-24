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
    for file in files {
        // Collapse whitespace so a statement split over lines is still caught.
        let text = std::fs::read_to_string(&file).unwrap().to_lowercase();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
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
            "prospero/anthropic",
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

/// Invariant 5, FR-MOD-1: no kernel code calls a model or the network
/// directly. Model calls go through an adapter process via the gateway.
#[test]
fn invariant_5_kernel_code_makes_no_direct_model_or_http_call() {
    for (file, text) in kernel_sources() {
        for needle in ["ureq", "reqwest", "api.anthropic.com", "https://"] {
            assert!(
                !text.contains(needle),
                "{} contains `{needle}`",
                file.display()
            );
        }
    }
}
