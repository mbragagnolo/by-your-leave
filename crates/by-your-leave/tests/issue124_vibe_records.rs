//! Functional tests for issue #124's records side (part 6 of #117): the
//! `model_contract.rs` / `d77_network_declarations.rs` / `invariants.rs`
//! coverage (Done when line 3), the `README.md` documentation (line 4), the
//! `docs/ARCHITECTURE.md` / `docs/AGENTS.md` / `docs/DECISIONS.md`
//! documentation (line 5), and the unchanged-contract guards (line 6).
//! Written from the brief alone, before the build; the markers are substance,
//! not wording (the issue121 records convention).
//!
//! Run alone: `cargo test -p by-your-leave --test issue124_vibe_records`

use by_your_leave_protocol::PROTOCOL_VERSION;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A file of the repo, with `\n` line ends (a Windows checkout may end its
/// lines with `\r\n`).
fn read(path: &str) -> String {
    std::fs::read_to_string(repo().join(path))
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .replace("\r\n", "\n")
}

/// The lines of `text` that record the Vibe adapter work.
fn vibe_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| {
            [
                "#117",
                "#121",
                "#122",
                "#123",
                "#124",
                "byleave-model-vibe",
                "by-your-leave-model-vibe",
                "byleave/vibe",
            ]
            .iter()
            .any(|m| l.contains(m))
        })
        .collect()
}

/// Whether some line of `text` contains every needle (case-insensitive).
fn some_line_has(text: &str, needles: &[&str]) -> bool {
    text.lines().any(|l| {
        let lower = l.to_lowercase();
        needles.iter().all(|n| lower.contains(&n.to_lowercase()))
    })
}

// ---------------------------------------------------------------------------
// Done when line 3: model_contract.rs, d77_network_declarations.rs,
// invariants.rs.
// ---------------------------------------------------------------------------

/// Done when: "`crates/by-your-leave/tests/model_contract.rs` includes the new
/// package in its helper build list and documents its credential, but its
/// real-model test remains ignored and **is not run**."
///
/// The markers are substance: the package name in the build list, the fixed
/// credential entry or the set-key invocation documented, and the real-model
/// test still carrying the repo's live marker (`#[ignore]`).
#[test]
fn model_contract_builds_the_vibe_package_and_documents_its_credential() {
    let text = read("crates/by-your-leave/tests/model_contract.rs");
    assert!(
        text.contains("by-your-leave-model-vibe"),
        "model_contract.rs builds no `by-your-leave-model-vibe` helper: its helper \\
         build list does not include the new package"
    );
    assert!(
        text.contains("byleave/vibe") || some_line_has(&text, &["set-key", "vibe"]),
        "model_contract.rs documents no credential for the vibe binding (the fixed \\
         `byleave/vibe` entry or the `byleave-model-vibe set-key` invocation)"
    );
    // Guard: the real-model test remains ignored (and this stage does not run
    // it — no real-model call is authorized).
    assert!(
        text.contains("#[ignore"),
        "model_contract.rs's real-model test lost its `#[ignore]` live marker"
    );
}

/// Done when: "`d77_network_declarations.rs` and `invariants.rs` cover the
/// Mistral destination and selected credential/environment names without
/// weakening existing checks."
///
/// The Mistral destination belongs in `d77_network_declarations.rs` (the
/// network-declaration test file; `invariants.rs` already names
/// `api.mistral.ai` for the direct-call check, added under #121). The
/// credential/environment names stay in `invariants.rs`. No existing check may
/// be weakened.
#[test]
fn the_network_and_invariant_tests_cover_the_mistral_destination_and_names() {
    let d77 = read("crates/by-your-leave/tests/d77_network_declarations.rs");
    assert!(
        d77.contains("api.mistral.ai"),
        "d77_network_declarations.rs covers no Mistral destination: the vibe \\
         adapter's declared `api.mistral.ai:443` is not checked there"
    );
    // No weakening of d77's existing checks.
    for needle in [
        "api.anthropic.com",
        "localhost:11434",
        "check_destination",
        "model_adapter.registered",
    ] {
        assert!(
            d77.contains(needle),
            "d77_network_declarations.rs lost the existing `{needle}` check"
        );
    }

    let inv = read("crates/by-your-leave/tests/invariants.rs");
    for needle in ["byleave/vibe", "BYLEAVE_VIBE_API_KEY", "api.mistral.ai"] {
        assert!(
            inv.contains(needle),
            "invariants.rs lost the Vibe name `{needle}` (#121)"
        );
    }
    // No weakening of invariants 5 and 13's existing needles.
    for needle in [
        "x-api-key",
        "ANTHROPIC_API_KEY",
        "byleave/anthropic",
        "CredReadW",
        "Bearer ",
        "ureq",
        "reqwest",
        "api.anthropic.com",
        "https://",
    ] {
        assert!(
            inv.contains(needle),
            "invariants.rs lost the existing `{needle}` check"
        );
    }
}

// ---------------------------------------------------------------------------
// Done when line 4: README.md.
// ---------------------------------------------------------------------------

/// Done when: "`README.md` documents … the adapter table row, `byleave-model-vibe
/// set-key byleave/vibe` (or the final recorded fixed-target invocation), …".
///
/// Markers: a table row naming the binary (the adapter table in section 3),
/// the fixed entry `byleave/vibe`, and the set-key invocation for this
/// adapter. (The built `set-key` takes no target argument — #121 — so any
/// recorded fixed-target invocation satisfies the line.)
#[test]
fn the_readme_documents_the_vibe_adapter_row_and_its_credential() {
    let text = read("README.md");
    assert!(
        text.lines()
            .any(|l| l.trim_start().starts_with('|') && l.contains("byleave-model-vibe")),
        "README.md's adapter table has no `byleave-model-vibe` row"
    );
    assert!(
        text.contains("byleave/vibe"),
        "README.md names no fixed `byleave/vibe` credential entry for the vibe adapter"
    );
    assert!(
        some_line_has(&text, &["set-key", "vibe"])
            || some_line_has(&text, &["set-key", "byleave-model-vibe"]),
        "README.md documents no `byleave-model-vibe set-key` invocation"
    );
}

/// Done when: "`README.md` documents … binding settings, …".
///
/// Markers: the vibe binding's settings named alongside the adapter —
/// `max_tokens` and a timeout (`settings.python` is already documented by
/// #123's loopback paragraph; the brief's line adds the rest of the binding).
#[test]
fn the_readme_documents_the_vibe_binding_settings() {
    let text = read("README.md");
    assert!(
        some_line_has(&text, &["vibe", "max_tokens"])
            || some_line_has(&text, &["byleave-model-vibe", "max_tokens"]),
        "README.md names no `max_tokens` for the vibe binding's settings"
    );
    assert!(
        some_line_has(&text, &["vibe", "timeout"])
            || some_line_has(&text, &["byleave-model-vibe", "timeout"]),
        "README.md names no timeout for the vibe binding's settings"
    );
}

/// Done when: "`README.md` documents … hosted/network classification,
/// retry-zero behavior, possible first-call overshoot, …".
#[test]
fn the_readme_documents_classification_retry_zero_and_first_call_overshoot() {
    let text = read("README.md");
    let lower = text.to_lowercase();
    assert!(
        some_line_has(&text, &["vibe", "hosted"])
            || some_line_has(&text, &["vibe", "network"])
            || some_line_has(&text, &["vibe", "api.mistral.ai"])
            || some_line_has(&text, &["byleave-model-vibe", "hosted"]),
        "README.md gives no hosted/network classification for the vibe adapter"
    );
    assert!(
        some_line_has(&text, &["vibe", "retr"])
            || some_line_has(&text, &["byleave-model-vibe", "retr"]),
        "README.md documents no retry-zero behavior for the vibe adapter"
    );
    assert!(
        lower.contains("overshoot")
            || some_line_has(&text, &["vibe", "first call"])
            || some_line_has(&text, &["byleave-model-vibe", "first call"]),
        "README.md documents no possible first-call overshoot for the vibe adapter"
    );
}

/// Done when: "`README.md` documents … requested-versus-provider model
/// identity."
#[test]
fn the_readme_documents_requested_versus_provider_model_identity() {
    let text = read("README.md");
    assert!(
        text.contains("model_version_source")
            || some_line_has(&text, &["vibe", "requested"])
            || some_line_has(&text, &["byleave-model-vibe", "requested"]),
        "README.md documents no requested-versus-provider model identity for the \\
         vibe adapter (the `model_version_source=\"requested\"` fallback)"
    );
}

// ---------------------------------------------------------------------------
// Done when line 5: docs/ARCHITECTURE.md, docs/AGENTS.md, docs/DECISIONS.md.
// ---------------------------------------------------------------------------

/// Done when: "`docs/ARCHITECTURE.md` documents the Rust → fresh Python helper
/// boundary while preserving the outer one-process/one-line adapter contract
/// and trusted-adapter/credential boundaries."
///
/// Markers: the helper boundary named in the architecture doc, and — guards —
/// the outer contract and credential boundary sentences still standing.
#[test]
fn the_architecture_doc_documents_the_rust_to_fresh_python_helper_boundary() {
    let text = read("docs/ARCHITECTURE.md");
    assert!(
        some_line_has(&text, &["vibe", "python"])
            || some_line_has(&text, &["vibe", "helper"])
            || some_line_has(&text, &["byleave-model-vibe", "python"])
            || some_line_has(&text, &["byleave-model-vibe", "helper"])
            || some_line_has(&text, &["mistral", "helper"]),
        "docs/ARCHITECTURE.md documents no Rust → fresh Python helper boundary \\
         for the vibe adapter"
    );
    // Guards: the outer one-process/one-line contract and the
    // trusted-adapter/credential boundary are preserved.
    assert!(
        text.contains("one JSON line each way"),
        "docs/ARCHITECTURE.md lost the outer one-process/one-line adapter contract \\
         (D-27)"
    );
    assert!(
        text.contains("holding its own credential"),
        "docs/ARCHITECTURE.md lost the trusted-adapter credential boundary"
    );
}

/// Done when: "`docs/AGENTS.md` documents the pinned-helper and ignored
/// loopback test setup."
///
/// Met today by #123's record (the on-request setup and command); the test is
/// the guard that it stays documented.
#[test]
fn the_agents_doc_documents_the_pinned_helper_and_ignored_loopback_setup() {
    let text = read("docs/AGENTS.md");
    let lower = text.to_lowercase();
    assert!(
        lower.contains("settings.python") && lower.contains("vibe"),
        "docs/AGENTS.md documents no pinned-helper setup using `settings.python`"
    );
    assert!(
        lower.contains("cargo test")
            && (lower.contains("--ignored")
                || lower.contains("ignored")
                || lower.contains("on-request")
                || lower.contains("on request")),
        "docs/AGENTS.md documents no ignored/on-request loopback test command"
    );
}

/// Done when: "`docs/DECISIONS.md` contains the final build log and every
/// packaging/credential/identity/budget/child-tree/egress choice."
///
/// Markers: the final part (#124) recorded in the log, and — guards — every
/// choice the brief names still recorded (most were recorded under #121–#123).
#[test]
fn the_decisions_log_records_the_final_build_and_every_choice() {
    let text = read("docs/DECISIONS.md");
    let lines = vibe_lines(&text);
    assert!(
        !lines.is_empty(),
        "docs/DECISIONS.md records nothing of the Vibe adapter work"
    );
    assert!(
        lines.iter().any(|l| {
            l.contains("#124") && (l.trim_start().starts_with("| 2026") || l.contains("part 6"))
        }),
        "docs/DECISIONS.md holds no final build log for #124 (the last part of #117): \\
         no dated log row or part-6 entry records it (D-117's mention of the issue \\
         number in its range is not a build log)"
    );
    let entry = lines.join("\n").to_lowercase();
    for (choice, needle) in [
        ("packaging", "requirements.lock"),
        ("credential", "byleave/vibe"),
        ("identity", "model_version_source"),
        ("budget", "max_tokens"),
        ("child-tree", "job object"),
        ("egress", "egress"),
    ] {
        assert!(
            entry.contains(needle),
            "docs/DECISIONS.md records no {choice} choice for the vibe adapter \\
             (marker `{needle}`)"
        );
    }
}

// ---------------------------------------------------------------------------
// Done when line 6: the contract stays unchanged.
// ---------------------------------------------------------------------------

/// Done when: "`docs/REQUIREMENTS.md` and `by-your-leave-protocol/src/lib.rs`
/// remain unchanged unless a demonstrated contract need is approved in a new
/// decision; no silent contract change is made."
///
/// Guards (met today, and they must keep passing): the protocol version is
/// still 1, and neither file names the vibe adapter or its provider — no
/// silent contract change has slipped in.
#[test]
fn the_protocol_and_requirements_stay_unchanged() {
    assert_eq!(PROTOCOL_VERSION, 1, "the adapter protocol version changed");
    for path in [
        "crates/by-your-leave-protocol/src/lib.rs",
        "docs/REQUIREMENTS.md",
    ] {
        let lower = read(path).to_lowercase();
        for needle in ["vibe", "mistral", "byleave-model-vibe"] {
            assert!(
                !lower.contains(needle),
                "{path} now names `{needle}`: a silent contract change (line 6 \\
                 allows one only through an approved new decision)"
            );
        }
    }
}
