//! Functional tests for issue #122's records side (part 4 of #117): the
//! decision records the brief requires in `docs/DECISIONS.md` — the Windows
//! child-tree decision for the helper, the credential snapshot's `revision`
//! semantics, and `max_tokens` documented as only an output cap. Written from
//! the brief alone, before the build; the markers are substance, not wording
//! (the issue121 records convention).
//!
//! Run alone: `cargo test -p by-your-leave --test issue122_vibe_records`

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
                "#122",
                "byleave-model-vibe",
                "by-your-leave-model-vibe",
                "byleave/vibe",
            ]
            .iter()
            .any(|m| l.contains(m))
        })
        .collect()
}

/// The Vibe adapter's recorded entries, lowercased, as one text.
fn vibe_entry() -> String {
    let text = read("docs/DECISIONS.md");
    let lines = vibe_lines(&text);
    assert!(
        !lines.is_empty(),
        "docs/DECISIONS.md records nothing of the Vibe adapter work (#117, \
         #122, byleave-model-vibe, byleave/vibe)"
    );
    lines.join("\n").to_lowercase()
}

/// Done when: "A Windows test proves what happens to the Python grandchild
/// when the kernel kills the Rust adapter; any job-object or child-tree
/// decision is recorded in `DECISIONS.md`."
#[test]
fn the_decisions_log_records_the_helper_child_tree_decision() {
    let entry = vibe_entry();
    assert!(
        [
            "job object",
            "job-object",
            "child tree",
            "child-tree",
            "grandchild"
        ]
        .iter()
        .any(|w| entry.contains(w)),
        "docs/DECISIONS.md records no job-object or child-tree decision for \
         the Vibe helper's grandchild"
    );
}

/// Done when: "The helper constructs an explicit `ProviderCredentialSnapshot`
/// from the dedicated variable, removes that variable from its own
/// environment after reading, and never prints or serializes it. `revision`
/// has documented semantics; no credential hash or header enters provider
/// evidence." (The snapshot's construction is helper-internal; what this
/// stage can check is that its `revision` semantics are documented.)
#[test]
fn the_decisions_log_documents_the_credential_snapshot_revision() {
    let entry = vibe_entry();
    assert!(
        entry.contains("revision"),
        "docs/DECISIONS.md documents no `revision` semantics for the Vibe \
         credential snapshot"
    );
}

/// Done when: "Budget behavior is explicit: required `max_tokens` is only an
/// output cap; retry is zero; no inner cumulative budget is used by default;
/// kernel stop-before-next-call budgets and post-call measured usage remain
/// authoritative; possible first-call overshoot is documented and real calls
/// stay blocked." (Retry zero and the overshoot note are already recorded
/// under D-117 and checked by the issue121 records tests; the output-cap
/// half is this part's.)
#[test]
fn the_decisions_log_documents_max_tokens_as_only_an_output_cap() {
    let entry = vibe_entry();
    assert!(
        entry.contains("output cap"),
        "docs/DECISIONS.md does not document `max_tokens` as only an output cap"
    );
}
