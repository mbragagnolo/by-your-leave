//! Functional tests for issue #123's records side (part 5 of #117): the
//! pinned environment lock file, the decision records the brief requires in
//! `docs/DECISIONS.md` (license review, the separate install command, the
//! nonzero-retry hazard, the native-transport evidence limitation, the
//! egress decision), the on-request setup and test command in
//! `docs/AGENTS.md` and `README.md`, and the CI-unchanged guard. Written
//! from the brief alone, before the build; the markers are substance, not
//! wording (the issue121 records convention).
//!
//! [default] settled on the issue 2026-12-22: `python/requirements.lock`
//! lives at `crates/by-your-leave-model-vibe/python/requirements.lock` — the
//! repo's only `python/` directory is the adapter crate's, beside
//! `vibe_helper.py`.
//!
//! Run alone: `cargo test -p by-your-leave --test issue123_vibe_records`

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
                "byleave-model-vibe",
                "by-your-leave-model-vibe",
                "byleave/vibe",
            ]
            .iter()
            .any(|m| l.contains(m))
        })
        .collect()
}

/// The Vibe adapter's recorded entries in `docs/DECISIONS.md`, lowercased,
/// as one text.
fn vibe_entry() -> String {
    let text = read("docs/DECISIONS.md");
    let lines = vibe_lines(&text);
    assert!(
        !lines.is_empty(),
        "docs/DECISIONS.md records nothing of the Vibe adapter work (#117, \
         #123, byleave-model-vibe, byleave/vibe)"
    );
    lines.join("\n").to_lowercase()
}

/// The Vibe adapter's recorded entries, one lowercased line each.
fn vibe_entry_lines() -> Vec<String> {
    let text = read("docs/DECISIONS.md");
    vibe_lines(&text).iter().map(|l| l.to_lowercase()).collect()
}

/// Whether `text` carries a version token: a digit, a dot, a digit.
fn has_version(text: &str) -> bool {
    let b = text.as_bytes();
    b.windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit())
}

// ---------------------------------------------------------------------------
// The pinned environment lock file.
// ---------------------------------------------------------------------------

/// Done when: "`python/requirements.lock` records the exact interpreter
/// version, Vibe harness distribution/version, transitive dependencies, and
/// hashes in a documented format." [default] the lock lives at
/// `crates/by-your-leave-model-vibe/python/requirements.lock` (settled on
/// the issue 2026-12-22). The markers are substance: an interpreter and a
/// version, the harness distribution, the dependencies, hashes, and a
/// header comment documenting the format.
#[test]
fn the_lock_file_records_the_pinned_environment() {
    let path = "crates/by-your-leave-model-vibe/python/requirements.lock";
    let full = repo().join(path);
    assert!(
        full.is_file(),
        "{path} exists ([default] location: the adapter crate's python/ \
         directory, beside vibe_helper.py)"
    );
    let text = read(path);
    assert!(!text.trim().is_empty(), "{path} is non-empty");
    let lower = text.to_lowercase();
    assert!(
        text.lines().any(|l| l.trim_start().starts_with('#')),
        "{path} documents its format in a header comment"
    );
    assert!(
        lower.contains("python"),
        "{path} records the pinned interpreter"
    );
    assert!(
        has_version(&text),
        "{path} records exact versions (interpreter and distributions)"
    );
    assert!(
        lower.contains("vibe"),
        "{path} records the Vibe harness distribution"
    );
    assert!(
        lower.contains("dependenc") || lower.contains("transitive"),
        "{path} records the transitive dependencies"
    );
    assert!(
        lower.contains("sha256") || lower.contains("hash"),
        "{path} records hashes"
    );
}

// ---------------------------------------------------------------------------
// docs/DECISIONS.md.
// ---------------------------------------------------------------------------

/// Done when: "Python and dependency license review is recorded in
/// `DECISIONS.md`." The marker is a recorded review of the licenses — one
/// entry line naming both the licenses and the review (the crate's own
/// LICENSE-APACHE/LICENSE-MIT files, recorded under #121, are not a Python
/// dependency review).
#[test]
fn the_decisions_log_records_the_python_and_dependency_license_review() {
    let lines = vibe_entry_lines();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("license") && l.contains("review")),
        "docs/DECISIONS.md records no Python and dependency license review \
         for the Vibe adapter's pinned environment"
    );
}

/// Done when: "Installation is a separate documented step; no call-time
/// install or network occurs" and Build notes: "Record the exact pin,
/// install command, license review, egress decision, and on-request command
/// in the issue and repo docs." The marker is the install command itself
/// (a pip invocation), recorded as a separate step — the exact pin's values
/// live in the lock file, checked above.
#[test]
fn the_decisions_log_records_the_separate_install_command() {
    let entry = vibe_entry();
    assert!(
        entry.contains("pip install") || entry.contains("pip.exe") || entry.contains("-m pip"),
        "docs/DECISIONS.md records no install command for the pinned \
         environment (installation is a separate documented step)"
    );
}

/// Done when: "With retry zero, … The exploratory nonzero-retry hazard is
/// documented but not enabled in production." The marker is the hazard
/// itself — nonzero retries observed repeating (the #120 spike's weekly-limit
/// 429s) — recorded alongside the retry discussion; production keeping retry
/// zero is already recorded under D-117/B-145 and checked by the issue121/
/// issue122 records tests.
#[test]
fn the_decisions_log_documents_the_nonzero_retry_hazard() {
    let entry = vibe_entry();
    assert!(
        entry.contains("retr"),
        "docs/DECISIONS.md discusses no retry behavior for the Vibe adapter"
    );
    assert!(
        entry.contains("nonzero")
            || entry.contains("non-zero")
            || entry.contains("hazard")
            || entry.contains("repeated"),
        "docs/DECISIONS.md documents no exploratory nonzero-retry hazard \
         for the Vibe adapter (not enabled in production)"
    );
}

/// Done when: "The native-transport evidence limitation is explicit: Python
/// socket audit hooks did not observe native HTTP. No-external-proof rests
/// on loopback-only URL, disabled redirects, captured loopback request, and
/// source path." The markers are the limitation (audit hooks, native HTTP)
/// and the evidence basis it leaves (loopback, redirects, the captured
/// request, the source path).
#[test]
fn the_decisions_log_records_the_native_transport_evidence_limitation() {
    let entry = vibe_entry();
    assert!(
        entry.contains("audit") && entry.contains("native"),
        "docs/DECISIONS.md records no Python-socket-audit-hook / native-HTTP \
         evidence limitation for the Vibe adapter"
    );
    assert!(
        entry.contains("loopback")
            && entry.contains("redirect")
            && (entry.contains("captured") || entry.contains("source")),
        "docs/DECISIONS.md records no no-external-proof basis (loopback-only \
         URL, disabled redirects, captured loopback request, source path)"
    );
}

/// Done when: "`[default]` add OS-level egress containment for the
/// on-request run when available; otherwise record the limitation and do not
/// claim OS-enforced isolation." The marker is the egress decision itself,
/// recorded either way.
#[test]
fn the_decisions_log_records_the_egress_decision() {
    let entry = vibe_entry();
    assert!(
        entry.contains("egress"),
        "docs/DECISIONS.md records no egress decision for the Vibe \
         adapter's on-request run"
    );
}

// ---------------------------------------------------------------------------
// docs/AGENTS.md and README.md: the on-request setup and test command.
// ---------------------------------------------------------------------------

/// Done when: "`docs/AGENTS.md` and `README.md` give the exact
/// ignored/on-request setup and test command using `settings.python`." The
/// markers are the settings key, a test command, and the ignored/on-request
/// character of the run (the repo's live marker convention:
/// `cargo test … -- --ignored`, as `tests/model_contract.rs` documents).
#[test]
fn the_agents_doc_gives_the_on_request_setup_and_test_command() {
    let text = read("docs/AGENTS.md").to_lowercase();
    assert!(
        text.contains("settings.python"),
        "docs/AGENTS.md gives no setup using `settings.python`"
    );
    assert!(
        text.contains("cargo test"),
        "docs/AGENTS.md gives no test command for the Vibe adapter"
    );
    assert!(
        text.contains("--ignored")
            || text.contains("ignored")
            || text.contains("on-request")
            || text.contains("on request"),
        "docs/AGENTS.md marks no ignored/on-request run for the Vibe adapter"
    );
}

/// Done when: "`docs/AGENTS.md` and `README.md` give the exact
/// ignored/on-request setup and test command using `settings.python`."
#[test]
fn the_readme_gives_the_on_request_setup_and_test_command() {
    let text = read("README.md").to_lowercase();
    assert!(
        text.contains("settings.python"),
        "README.md gives no setup using `settings.python`"
    );
    assert!(
        text.contains("cargo test"),
        "README.md gives no test command for the Vibe adapter"
    );
    assert!(
        text.contains("--ignored")
            || text.contains("ignored")
            || text.contains("on-request")
            || text.contains("on request"),
        "README.md marks no ignored/on-request run for the Vibe adapter"
    );
}

// ---------------------------------------------------------------------------
// Guards that pass today and must keep passing.
// ---------------------------------------------------------------------------

/// Done when: "CI remains unchanged unless a separate decision installs the
/// pin." Guard (met today): no workflow installs Python, the harness or the
/// lock file — the pin is installed by hand, on request, never in CI. Must
/// keep passing until that separate decision is made.
#[test]
fn ci_does_not_install_the_pin() {
    for f in [".github/workflows/ci.yml", ".github/workflows/publish.yml"] {
        let text = read(f).to_lowercase();
        for needle in ["pip install", "mistralai_vibe", "requirements.lock"] {
            assert!(
                !text.contains(needle),
                "CI must stay unchanged: {f} now references {needle}"
            );
        }
    }
}
