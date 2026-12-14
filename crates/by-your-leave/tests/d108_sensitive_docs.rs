//! Functional tests for issue #76, the docs' side of sensitive packs
//! (D-108): what `docs/PACKS.md`, `docs/CHAT_SETUP.md`,
//! `docs/ARCHITECTURE.md` and `docs/milestones/CHAT_C.md` must say once the
//! kernel keeps a sensitive pack's content from hosted models. Written from
//! the brief alone, before the build.
//!
//! Run alone: `cargo test -p by-your-leave --test d108_sensitive_docs`

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn doc(name: &str) -> String {
    // A Windows checkout may end its lines with `\r\n`.
    std::fs::read_to_string(repo().join("docs").join(name))
        .unwrap_or_else(|e| panic!("docs/{name}: {e}"))
        .replace("\r\n", "\n")
}

/// The heading level of `line`, if it is a Markdown heading.
fn level(line: &str) -> Option<usize> {
    let n = line.chars().take_while(|c| *c == '#').count();
    (n > 0 && line[n..].starts_with(' ')).then_some(n)
}

/// Each line of `text` with its offset, and its heading level if it is a
/// Markdown heading outside a fenced code block.
fn lines(text: &str) -> Vec<(usize, &str, Option<usize>)> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        out.push((offset, line, if fenced { None } else { level(line) }));
        offset += line.len();
    }
    out
}

/// The section `at` falls in: from the heading above it to the next heading
/// of the same level or higher.
fn section_at(text: &str, at: usize) -> &str {
    let lines = lines(text);
    let (start, start_level) = lines
        .iter()
        .rev()
        .find_map(|(o, _, l)| (*o <= at).then_some((*o, (*l)?)))
        .unwrap_or((0, 0));
    let ends = |l: &Option<usize>| l.is_some_and(|l| start_level == 0 || l <= start_level);
    let end = lines
        .iter()
        .find(|(o, _, l)| *o > start && ends(l))
        .map_or(text.len(), |(o, _, _)| *o);
    &text[start..end]
}

/// The first section that holds `needle`, compared without case.
fn section_with<'a>(text: &'a str, needle: &str, name: &str) -> &'a str {
    let at = text
        .to_lowercase()
        .find(&needle.to_lowercase())
        .unwrap_or_else(|| panic!("docs/{name} does not say {needle:?}"));
    section_at(text, at)
}

fn says(text: &str, words: &str) -> bool {
    text.to_lowercase().contains(&words.to_lowercase())
}

// -- docs/PACKS.md ------------------------------------------------------------

/// Done when: "`docs/PACKS.md` documents `sensitive_packs` and the local
/// rule." The marking: the configuration's `sensitive_packs`.
#[test]
fn the_pack_guide_documents_sensitive_packs() {
    let text = doc("PACKS.md");
    assert!(
        text.contains("sensitive_packs"),
        "docs/PACKS.md does not document `sensitive_packs`"
    );
}

/// Done when: "... and the local rule." Parent #72: local when every
/// destination an adapter declares is loopback or on the mesh
/// (`100.64.0.0/10`); hosted otherwise.
#[test]
fn the_pack_guide_documents_the_local_rule() {
    let text = doc("PACKS.md");
    let section = section_with(&text, "100.64.0.0/10", "PACKS.md");
    for words in ["local", "hosted", "network"] {
        assert!(
            says(section, words),
            "the local rule's section in docs/PACKS.md does not say {words:?}: {section}"
        );
    }
    assert!(
        says(section, "loopback") || says(section, "127.0.0.") || says(section, "localhost"),
        "the local rule's section in docs/PACKS.md does not name loopback: {section}"
    );
}

// -- docs/CHAT_SETUP.md -------------------------------------------------------

/// Done when: "`docs/CHAT_SETUP.md` replaces "keeping sensitive work out of
/// the chat is the owner's rule" ..."
#[test]
fn the_chat_setup_no_longer_leaves_sensitive_work_to_the_owner() {
    let text = doc("CHAT_SETUP.md");
    for old in [
        "Keep sensitive work out of the chat",
        "the kernel cannot do this for you",
    ] {
        assert!(!says(&text, old), "docs/CHAT_SETUP.md still says {old:?}");
    }
}

/// Done when: "... with how to mark a pack and bind its roles to a local
/// model."
#[test]
fn the_chat_setup_says_how_to_mark_a_pack_and_bind_its_roles_locally() {
    let text = doc("CHAT_SETUP.md");
    let section = section_with(&text, "sensitive_packs", "CHAT_SETUP.md");
    assert!(
        says(section, "local"),
        "docs/CHAT_SETUP.md says how to mark a pack but not how to bind its roles to a local model: {section}"
    );
    assert!(
        says(section, "role"),
        "docs/CHAT_SETUP.md does not say the pack's roles are bound locally: {section}"
    );
}

/// Done when: "It keeps the note that a hosted chatbot's provider reads what
/// the chat says."
#[test]
fn the_chat_setup_keeps_the_note_that_a_hosted_provider_reads_the_chat() {
    let text = doc("CHAT_SETUP.md");
    // The setup is otherwise changed: the old rule is gone.
    assert!(!says(&text, "Keep sensitive work out of the chat"));
    assert!(
        says(&text, "can read the conversation"),
        "docs/CHAT_SETUP.md no longer says a hosted provider can read the conversation"
    );
}

// -- docs/ARCHITECTURE.md -----------------------------------------------------

/// Done when: "`docs/ARCHITECTURE.md` names the paths the rule closes."
/// Parent #72: a hosted chatbot, model clients over MCP, roles of later
/// goals (earlier results), the orchestrator through a need, the learner,
/// and a replay against another binding.
#[test]
fn the_architecture_names_the_paths_the_sensitive_rule_closes() {
    let text = doc("ARCHITECTURE.md");
    let section = section_with(&text, "sensitive pack", "ARCHITECTURE.md");
    for path in [
        "chatbot",
        "model client",
        "MCP",
        "need",
        "orchestrator",
        "learner",
        "replay",
    ] {
        assert!(
            says(section, path),
            "docs/ARCHITECTURE.md's section on sensitive packs does not name {path:?}: {section}"
        );
    }
    assert!(
        says(section, "earlier") || says(section, "later goal"),
        "docs/ARCHITECTURE.md's section on sensitive packs does not name earlier results: {section}"
    );
}

// -- docs/milestones/CHAT_C.md ------------------------------------------------

/// Done when: "`docs/milestones/CHAT_C.md` gains step 2's manual check, "not
/// made yet": a pack marked sensitive on the owner's installation, run on a
/// local model with a hosted chatbot; its result read on the dashboard; the
/// chatbot's logged input read for its absence." Once the check is made, the
/// note records it as made instead, so either holds.
#[test]
fn chat_c_records_step_2_s_manual_check() {
    let text = doc("milestones/CHAT_C.md");
    let lower = text.to_lowercase();
    let at = ["not made yet", "were made on"]
        .iter()
        .flat_map(|anchor| lower.match_indices(anchor))
        .map(|(i, _)| i)
        .find(|&i| says(section_at(&text, i), "sensitive"))
        .unwrap_or_else(|| {
            panic!(
                "docs/milestones/CHAT_C.md records no sensitive-pack check, made or \"not made yet\""
            )
        });
    let section = section_at(&text, at);
    for words in [
        "sensitive",
        "local model",
        "hosted chatbot",
        "dashboard",
        "input",
    ] {
        assert!(
            says(section, words),
            "step 2's manual check in docs/milestones/CHAT_C.md does not say {words:?}: {section}"
        );
    }
}
