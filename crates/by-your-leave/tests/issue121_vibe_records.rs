//! Functional tests for issue #121's records side (part 3 of #117): the
//! workspace and crate files, `docs/DECISIONS.md` and `docs/ROADMAP.md`, and
//! the names the invariant/network tests gain. Written from the brief alone,
//! before the build.
//!
//! Run alone: `cargo test -p by-your-leave --test issue121_vibe_records`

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

fn says(text: &str, words: &str) -> bool {
    text.to_lowercase().contains(&words.to_lowercase())
}

/// Whether `line` carries `n` as a whole number token.
fn has_number(line: &str, n: u32) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|t| t == n.to_string())
}

// ---------------------------------------------------------------------------
// The workspace and the crate.
// ---------------------------------------------------------------------------

/// Done when: "Workspace `Cargo.toml` includes the new crate; `Cargo.lock` is
/// regenerated." Non-goals: "Do not add a shared credential crate" and "No
/// kernel source or adapter-protocol shape changes" — so the member set is
/// today's plus only `crates/by-your-leave-model-vibe`.
#[test]
fn the_workspace_adds_only_the_vibe_crate() {
    let toml = read("Cargo.toml");
    let start = toml.find("members").expect("the workspace members key");
    let open = toml[start..].find('[').expect("members [") + start;
    let close = toml[open..].find(']').expect("members ]") + open;
    let mut members: Vec<String> = toml[open + 1..close]
        .split(',')
        .map(|m| m.trim().trim_matches('"').to_string())
        .filter(|m| !m.is_empty())
        .collect();
    members.sort();
    let mut expected: Vec<String> = [
        "crates/by-your-leave",
        "crates/byleave",
        "crates/by-your-leave-protocol",
        "crates/by-your-leave-approval",
        "crates/by-your-leave-agent",
        "crates/by-your-leave-probe",
        "crates/by-your-leave-model-scripted",
        "crates/by-your-leave-model-anthropic",
        "crates/by-your-leave-model-chat",
        "crates/by-your-leave-model-claude-code",
        "crates/by-your-leave-tool-workspace",
        "crates/by-your-leave-tool-scripted",
        "crates/by-your-leave-handler-scripted",
        "crates/by-your-leave-mcp",
        "crates/by-your-leave-dashboard",
        "crates/by-your-leave-migrate",
        "crates/by-your-leave-model-vibe",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    expected.sort();
    assert_eq!(members, expected, "the workspace members");
}

/// Done when: "`Cargo.lock` is regenerated."
#[test]
fn the_lockfile_carries_the_vibe_crate() {
    let lock = read("Cargo.lock");
    assert!(
        lock.contains("name = \"by-your-leave-model-vibe\""),
        "Cargo.lock holds no by-your-leave-model-vibe package"
    );
}

/// Done when: "The crate has `Cargo.toml`, `LICENSE-APACHE`, `LICENSE-MIT`,
/// and `src/main.rs` with binary name `byleave-model-vibe` and `publish =
/// true`, following the existing model adapters."
#[test]
fn the_crate_has_its_manifest_licenses_and_binary() {
    for f in ["Cargo.toml", "LICENSE-APACHE", "LICENSE-MIT", "src/main.rs"] {
        let p = repo().join("crates/by-your-leave-model-vibe").join(f);
        assert!(
            p.is_file() && std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false),
            "crates/by-your-leave-model-vibe/{f} exists and is non-empty"
        );
    }
    let toml = read("crates/by-your-leave-model-vibe/Cargo.toml");
    for needle in [
        "name = \"by-your-leave-model-vibe\"",
        "name = \"byleave-model-vibe\"",
        "src/main.rs",
        "publish = true",
    ] {
        assert!(toml.contains(needle), "the crate manifest names {needle}");
    }
}

// ---------------------------------------------------------------------------
// docs/DECISIONS.md and docs/ROADMAP.md.
// ---------------------------------------------------------------------------

/// The lines of `text` that record the Vibe adapter work.
fn vibe_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|l| {
            [
                "#117",
                "byleave-model-vibe",
                "by-your-leave-model-vibe",
                "byleave/vibe",
            ]
            .iter()
            .any(|m| l.contains(m))
        })
        .collect()
}

/// Done when: "`docs/ROADMAP.md` and `docs/DECISIONS.md` record #117, the
/// defaults above, the no-real-call gate, and the requirement/test mapping:
/// FR-MOD-1/3/4/5, FR-ROLE-2/4, FR-TOOL-3, NFR-EXT-1, NFR-SEC-1, NFR-COST-1,
/// D-27/D-72/D-77, and invariants 4, 5, 6, and 13."
///
/// [default] The decision detail (route, defaults, gate, mapping) lives in
/// DECISIONS.md; the test checks the substance markers the brief names, not
/// their wording.
#[test]
fn the_decisions_log_records_the_vibe_adapter_route_defaults_gate_and_mapping() {
    let text = read("docs/DECISIONS.md");
    let lines = vibe_lines(&text);
    assert!(
        !lines.is_empty(),
        "docs/DECISIONS.md records nothing of the Vibe adapter work (#117, \
         byleave-model-vibe, byleave/vibe)"
    );
    let entry = lines.join("\n");
    for needle in ["#117", "byleave-model-vibe", "byleave/vibe"] {
        assert!(entry.contains(needle), "the entry names {needle}");
    }
    // The requirement/test mapping the brief lists.
    for id in [
        "FR-MOD-1",
        "FR-MOD-3",
        "FR-MOD-4",
        "FR-MOD-5",
        "FR-ROLE-2",
        "FR-ROLE-4",
        "FR-TOOL-3",
        "NFR-EXT-1",
        "NFR-SEC-1",
        "NFR-COST-1",
        "D-27",
        "D-72",
        "D-77",
    ] {
        assert!(entry.contains(id), "the entry maps {id}");
    }
    for n in [4u32, 5, 6, 13] {
        assert!(
            lines
                .iter()
                .any(|l| says(l, "invariant") && has_number(l, n)),
            "the entry maps invariant {n}"
        );
    }
    // The no-real-call gate (#117: "No real-model calls", stand-ins and
    // loopback only).
    assert!(
        [
            "no real",
            "no-real",
            "real-model",
            "real model",
            "loopback",
            "stand-in"
        ]
        .iter()
        .any(|w| says(&entry, w)),
        "the entry records the no-real-call gate"
    );
    // Two default identifiers the brief names literally.
    for needle in ["requirements.lock", "model_version_source"] {
        assert!(
            entry.contains(needle),
            "the entry records the default {needle}"
        );
    }
}

/// Done when: "`docs/ROADMAP.md` and `docs/DECISIONS.md` record #117, …".
/// [default] The roadmap names the Vibe adapter part and #117 (or the
/// binary); the detail lives in DECISIONS.md.
#[test]
fn the_roadmap_records_the_vibe_adapter_part() {
    let text = read("docs/ROADMAP.md");
    assert!(
        says(&text, "vibe") || text.contains("byleave-model-vibe"),
        "docs/ROADMAP.md names the Vibe adapter work"
    );
    assert!(
        text.contains("#117") || text.contains("byleave-model-vibe"),
        "docs/ROADMAP.md records #117"
    );
}

// ---------------------------------------------------------------------------
// The invariant/network tests' new names.
// ---------------------------------------------------------------------------

/// Done when: "Credential/environment names selected for invariant 13 and
/// `api.mistral.ai` for direct-model-call checks are added to the appropriate
/// existing invariant/network tests, with no weakening of existing
/// assertions."
///
/// [default] "The appropriate existing invariant/network tests" are
/// `invariants.rs` (invariant 5 and invariant 13 live there) or
/// `d77_network_declarations.rs`. The dedicated environment variable's name is
/// implement's choice — the brief does not name it — so only the two names the
/// brief fixes are checked.
#[test]
fn the_invariant_tests_name_the_vibe_credential_and_the_mistral_host() {
    let inv = read("crates/by-your-leave/tests/invariants.rs");
    let d77 = read("crates/by-your-leave/tests/d77_network_declarations.rs");
    for needle in ["byleave/vibe", "api.mistral.ai"] {
        assert!(
            inv.contains(needle) || d77.contains(needle),
            "{needle} was added to the invariant/network tests"
        );
    }
    // No weakening: every needle invariant 5 and invariant 13 check today is
    // still there.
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
// Guards that pass today and must keep passing.
// ---------------------------------------------------------------------------

/// Done when: "No kernel source or adapter-protocol shape changes." Guard:
/// the protocol version is still 1 (passes today; it must keep passing).
#[test]
fn the_protocol_version_is_unchanged() {
    assert_eq!(PROTOCOL_VERSION, 1);
}
