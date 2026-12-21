//! Functional tests for issue #116: Mistral's hosted models as a binding on
//! `byleave-model-chat`. What `examples/models.json`, the README and
//! `docs/DECISIONS.md` must hold. Written from the brief alone, before the
//! build. (The content-block parsing itself is tested against the adapter in
//! `crates/by-your-leave-model-chat/tests/issue116_content_blocks.rs`; the
//! live call is `model_contract` with `BYLEAVE_TEST_MODELS=mistral-large`.)
//!
//! Run alone: `cargo test -p by-your-leave --test issue116_mistral_binding`

use by_your_leave::config::Config;
use serde_json::{Value, json};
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

fn models_json() -> Value {
    serde_json::from_str(&read("examples/models.json")).expect("examples/models.json parses")
}

fn says(text: &str, words: &str) -> bool {
    text.to_lowercase().contains(&words.to_lowercase())
}

// -- examples/models.json -----------------------------------------------------

/// Done when: "`examples/models.json` has a `mistral` adapter
/// (`byleave-model-chat`, `network: [\"api.mistral.ai:443\"]`)".
#[test]
fn the_example_models_have_a_mistral_adapter_on_byleave_model_chat() {
    let doc = models_json();
    let adapter = &doc["adapters"]["mistral"];
    assert_eq!(
        adapter,
        &json!({ "command": "byleave-model-chat", "network": ["api.mistral.ai:443"] }),
        "the `mistral` adapter"
    );
}

/// Done when: "... and a `mistral-large` binding on it (`base_url`
/// `https://api.mistral.ai/v1`, `model` `mistral-large-4-0`,
/// `api_key_credential` `byleave/mistral`, priced)." With the settings and
/// prices "What the user sees and does" gives, `max_tokens` 8000 [default] and
/// $0.70 / $2.10 / $0.07 per million tokens [default].
#[test]
fn the_example_models_have_a_priced_mistral_large_binding() {
    let doc = models_json();
    let binding = &doc["models"]["mistral-large"];
    assert_eq!(
        binding,
        &json!({
            "adapter": "mistral",
            "settings": {
                "base_url": "https://api.mistral.ai/v1",
                "model": "mistral-large-4-0",
                "max_tokens": 8000,
                "api_key_credential": "byleave/mistral"
            },
            "price": {
                "input_micros_per_mtok": 700000,
                "output_micros_per_mtok": 2100000,
                "cache_read_micros_per_mtok": 70000
            }
        }),
        "the `mistral-large` binding"
    );
}

/// Done when: "... a `mistral-large` binding on it": the kernel accepts the
/// example file with a role bound to it, and judges the model hosted (README:
/// "It says Mistral is hosted").
#[test]
fn the_kernel_accepts_a_role_on_mistral_large_and_judges_it_hosted() {
    let doc = models_json();
    let cfg = json!({
        "pack": "mistral-example",
        "adapters": doc["adapters"],
        "services": doc["services"],
        "models": doc["models"],
        "roles": [{
            "name": "doer",
            "subscribes": ["goal.submitted"],
            "model": "mistral-large",
            "instructions": "Answer the goal.",
            "output_schema": { "type": "object" }
        }]
    });
    let config = Config::parse(&cfg.to_string())
        .unwrap_or_else(|e| panic!("the kernel refuses the example with mistral-large: {e}"));
    let binding = config
        .models
        .get("mistral-large")
        .expect("a `mistral-large` binding");
    assert_eq!(binding.adapter, "mistral");
    let adapter = config.adapters.get("mistral").expect("a `mistral` adapter");
    assert!(!adapter.local(), "api.mistral.ai is hosted");
}

// -- README.md ----------------------------------------------------------------

/// README section 3, "Models: local or hosted", up to section 4.
fn readme_models_section() -> String {
    let text = read("README.md");
    let start = text
        .find("\n## 3.")
        .expect("README has a section 3 (Models)");
    let end = text[start + 1..]
        .find("\n## ")
        .map_or(text.len(), |e| start + 1 + e);
    text[start..end].to_owned()
}

/// What "What the user sees and does" says of the README: "The adapter
/// table's `byleave-model-chat` row names Mistral among the hosted providers,
/// with `byleave/mistral` as an example entry."
#[test]
fn the_readme_adapter_table_s_chat_row_names_mistral_and_its_entry() {
    let section = readme_models_section();
    let row = section
        .lines()
        .find(|l| l.starts_with("| `byleave-model-chat`"))
        .expect("README section 3 has a `byleave-model-chat` row in the adapter table");
    assert!(
        row.contains("Mistral"),
        "the `byleave-model-chat` row does not name Mistral: {row}"
    );
    assert!(
        row.contains("byleave/mistral"),
        "the `byleave-model-chat` row does not give `byleave/mistral` as an example entry: {row}"
    );
}

/// README: "One sentence under the bindings list: a reasoning model's
/// thinking counts against `max_tokens` and is not part of the reply."
#[test]
fn the_readme_says_a_reasoning_model_s_thinking_counts_against_max_tokens() {
    let section = readme_models_section();
    let start = section
        .find("**A binding**")
        .expect("README section 3 has the bindings list (\"**A binding**\")");
    let end = section
        .find("**Local or hosted.**")
        .expect("README section 3 has the \"Local or hosted\" paragraph");
    let bindings = &section[start..end];
    let sentence = bindings
        .split_inclusive(['.', '\n'])
        .find(|s| s.contains("max_tokens") && (says(s, "thinking") || says(s, "reasoning")));
    let Some(sentence) = sentence else {
        panic!(
            "no sentence under the bindings list says a reasoning model's thinking counts \
             against `max_tokens`: {bindings}"
        )
    };
    assert!(
        says(sentence, "reply"),
        "the sentence does not say the thinking is not part of the reply: {sentence}"
    );
}

/// README: "It says Mistral is hosted, as it says for Anthropic and Claude
/// Code."
#[test]
fn the_readme_s_local_or_hosted_paragraph_says_mistral_is_hosted() {
    let section = readme_models_section();
    let paragraph = section
        .split("\n\n")
        .find(|p| p.starts_with("**Local or hosted.**"))
        .expect("README section 3 has the \"Local or hosted\" paragraph");
    let hosted = paragraph
        .split_inclusive('.')
        .find(|s| s.contains("Mistral"))
        .unwrap_or_else(|| panic!("\"Local or hosted\" does not name Mistral: {paragraph}"));
    assert!(
        says(hosted, "hosted"),
        "\"Local or hosted\" names Mistral but not as hosted: {hosted}"
    );
}

// -- docs/DECISIONS.md --------------------------------------------------------

/// Done when: "`docs/DECISIONS.md` records why it is the direct API and not a
/// Vibe adapter." Build notes: "a B entry (next is B-144), dated 2026-12-21.
/// It records that Mistral is reached through `byleave-model-chat`, that
/// content blocks are now read, and why a Vibe adapter was not built".
#[test]
fn the_decisions_log_records_mistral_through_the_direct_api_not_vibe() {
    let text = read("docs/DECISIONS.md");
    let entry = text
        .lines()
        .find(|l| l.contains("| B-144 |"))
        .expect("docs/DECISIONS.md has a B-144 entry");
    assert!(
        entry.contains("2026-12-21"),
        "B-144 is dated 2026-12-21: {entry}"
    );
    for words in ["Mistral", "byleave-model-chat", "Vibe", "block"] {
        assert!(says(entry, words), "B-144 does not say {words:?}: {entry}");
    }
}
