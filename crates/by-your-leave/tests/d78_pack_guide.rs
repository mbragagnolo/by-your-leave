//! D-78 (P-30): the pack author's guide, `docs/PACKS.md`, stays true to the
//! format. Its walkthrough is the example pack as it is; its list of every
//! field parses as a pack, with no field the kernel does not read; and every
//! file of this repository it names exists.

use by_your_leave::pack::PackFile;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn guide() -> String {
    // A Windows checkout may end its lines with `\r\n`.
    std::fs::read_to_string(repo().join("docs/PACKS.md"))
        .unwrap()
        .replace("\r\n", "\n")
}

/// The JSON block after the marker `<!-- guide: <name> -->`.
fn block(name: &str) -> Value {
    let text = guide();
    let marker = format!("<!-- guide: {name} -->");
    let after = &text[text
        .find(&marker)
        .unwrap_or_else(|| panic!("no `{marker}`"))..];
    let start = after
        .find("```json\n")
        .expect("a json block after the marker")
        + 8;
    let end = after[start..].find("\n```").unwrap() + start;
    serde_json::from_str(&after[start..end]).unwrap_or_else(|e| panic!("`{name}`: {e}"))
}

#[test]
fn the_walkthrough_is_the_example_pack_as_it_is() {
    let file: Value = serde_json::from_str(
        &std::fs::read_to_string(repo().join("examples/packs/notes/pack.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        block("notes pack"),
        file,
        "docs/PACKS.md quotes examples/packs/notes/pack.json: change both together"
    );
}

#[test]
fn every_field_the_guide_lists_is_one_the_kernel_reads() {
    let every = block("every field");
    // `PackFile` and its roles refuse a field they do not know.
    let _: PackFile = serde_json::from_value(every.clone())
        .unwrap_or_else(|e| panic!("the guide's \"every field\" pack does not parse: {e}"));
    // And it does show every field.
    for key in [
        "format",
        "name",
        "version",
        "description",
        "roles",
        "criteria",
        "limits",
        "tool_classes",
        "max_attempts",
        "max_invocations_per_goal",
        "max_failed_checks",
        "deadlines",
        "final_review",
    ] {
        assert!(every.get(key).is_some(), "the pack shows no `{key}`");
    }
    for key in ["invocation_s", "action_s", "escalation_s", "need_s"] {
        assert!(
            every["deadlines"].get(key).is_some(),
            "no `deadlines.{key}`"
        );
    }
    let roles = every["roles"].as_array().unwrap();
    for key in [
        "name",
        "subscribes",
        "checks",
        "plans",
        "model",
        "handler",
        "instructions",
        "instructions_file",
        "output_schema",
        "tools",
        "tool_arguments",
        "clock",
        "skills",
    ] {
        assert!(
            roles.iter().any(|r| r.get(key).is_some()),
            "no role shows `{key}`"
        );
    }
    let criterion = &every["criteria"]["writer"][0];
    for key in ["name", "tool", "arguments", "on_fail"] {
        assert!(
            criterion.get(key).is_some(),
            "the criterion shows no `{key}`"
        );
    }
}

#[test]
fn every_file_of_the_repository_the_guide_names_exists() {
    let text = guide();
    let mut named = Vec::new();
    for part in text.split('`').skip(1).step_by(2) {
        let looks_like_a_path = ["examples/", "tools/", "crates/", "docs/"]
            .iter()
            .any(|p| part.starts_with(p))
            && !part.contains(' ');
        if looks_like_a_path {
            named.push(part.trim_end_matches('/').to_owned());
        }
    }
    assert!(named.len() >= 5, "found only {named:?}");
    for p in named {
        assert!(
            repo().join(&p).exists(),
            "docs/PACKS.md names `{p}`, which is not there"
        );
    }
}
