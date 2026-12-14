//! Functional tests for issue #80, part 2 of #78 (FR-BOT-4): what
//! `docs/CHAT_SETUP.md`, `docs/ARCHITECTURE.md` and
//! `docs/milestones/CHAT_C.md` must say once chat replay runs can compare
//! chat models. Written from the brief alone, before the build.
//!
//! Run alone: `cargo test -p by-your-leave --test chat_replay_docs`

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

/// The section under the heading that says `title`, compared without case.
fn section_titled<'a>(text: &'a str, title: &str, name: &str) -> &'a str {
    let at = lines(text)
        .into_iter()
        .find(|(_, line, l)| l.is_some() && says(line, title))
        .map(|(o, _, _)| o)
        .unwrap_or_else(|| panic!("docs/{name} has no section {title:?}"));
    section_at(text, at)
}

fn says(text: &str, words: &str) -> bool {
    text.to_lowercase().contains(&words.to_lowercase())
}

// -- docs/CHAT_SETUP.md -------------------------------------------------------

fn comparing() -> String {
    let text = doc("CHAT_SETUP.md");
    section_titled(&text, "Comparing chat models", "CHAT_SETUP.md").to_owned()
}

/// Done when: "`docs/CHAT_SETUP.md` has a section "Comparing chat models":
/// the command".
#[test]
fn the_chat_setup_s_comparing_section_gives_the_command() {
    let section = comparing();
    assert!(
        section.contains("byleave replay --chat"),
        "\"Comparing chat models\" does not give the command: {section}"
    );
    assert!(
        section.contains("--model"),
        "\"Comparing chat models\" does not say how to name a candidate: {section}"
    );
}

/// Done when: "... what is left out for a hosted candidate".
#[test]
fn the_chat_setup_s_comparing_section_says_what_is_left_out_for_a_hosted_candidate() {
    let section = comparing();
    for words in ["hosted", "sensitive", "left out"] {
        assert!(
            says(&section, words),
            "\"Comparing chat models\" does not say {words:?}: {section}"
        );
    }
}

/// Done when: "... the limit".
#[test]
fn the_chat_setup_s_comparing_section_gives_the_limit() {
    let section = comparing();
    assert!(
        section.contains("--limit"),
        "\"Comparing chat models\" does not give the limit: {section}"
    );
}

/// Done when: "... and where to read the run". The dashboard's Replays
/// view, or `byleave replays`.
#[test]
fn the_chat_setup_s_comparing_section_says_where_to_read_the_run() {
    let section = comparing();
    assert!(
        section.contains("Replays") || section.contains("byleave replays"),
        "\"Comparing chat models\" does not say where to read a run: {section}"
    );
}

// -- docs/ARCHITECTURE.md -----------------------------------------------------

/// Done when: "`docs/ARCHITECTURE.md` section 11 names chat runs."
#[test]
fn the_architecture_s_replay_section_names_chat_runs() {
    let text = doc("ARCHITECTURE.md");
    let section = section_titled(&text, "11. Replay", "ARCHITECTURE.md");
    assert!(
        ["chat replay run", "chat run", "replay --chat"]
            .iter()
            .any(|w| says(section, w)),
        "section 11 of docs/ARCHITECTURE.md does not name chat runs: {section}"
    );
}

// -- docs/milestones/CHAT_C.md ------------------------------------------------

/// Done when: "`docs/milestones/CHAT_C.md` lists step 3's manual check as
/// not made yet." Step 3 is the replay to compare chat models. Once the
/// check is made, the note records it as made instead, so either holds.
#[test]
fn chat_c_records_step_3_s_manual_check() {
    let text = doc("milestones/CHAT_C.md");
    let lower = text.to_lowercase();
    let found = ["not made yet", "were made on"]
        .iter()
        .flat_map(|anchor| lower.match_indices(anchor))
        .map(|(i, _)| section_at(&text, i))
        .any(|s| says(s, "replay"));
    assert!(
        found,
        "docs/milestones/CHAT_C.md records no replay check, made or \"not made yet\""
    );
}
