//! Does a model work with By Your Leave? Real calls, run on request only: they cost
//! money for hosted models and need a running server for local ones.
//!
//! ```text
//! cargo test --test model_contract -- --ignored
//! BYLEAVE_TEST_MODELS=ollama-llama3.1 cargo test --test model_contract -- --ignored
//! ```
//!
//! The bindings come from `examples/models.json` (or the file in
//! `BYLEAVE_TEST_MODELS_FILE`). `BYLEAVE_TEST_MODELS` picks some by name,
//! comma-separated; the default is all of them. A hosted model needs its key
//! stored first (`byleave-model-anthropic set-key`); a subscription one its
//! token (`byleave-model-claude-code set-token`, B-75); a local one needs its
//! server running (`ollama serve`). The Vibe adapter
//! (`by-your-leave-model-vibe`) is built too: its key lives in the fixed
//! `byleave/vibe` Windows Credential Manager entry, stored with
//! `byleave-model-vibe set-key` (the command takes no target argument), and
//! its binding is excluded from the default set below — see the note in
//! `bindings()`.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::state::GoalStatus;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin_dir() -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = // Beside the workspace's other programs: `target/tmp`'s sibling for
    // this profile.
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) { "debug" } else { "release" });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-anthropic",
            "by-your-leave-model-chat",
            "by-your-leave-model-claude-code",
            "by-your-leave-model-vibe",
        ] {
            cmd.args(["-p", p]);
        }
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir
}

fn options() -> KernelOptions {
    let dir = bin_dir();
    KernelOptions {
        agent_exe: dir.join("byleave-agent.exe"),
        adapter_dir: dir,
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: None,
    }
}

/// The bindings file, and the binding names to test.
fn bindings() -> (Value, Vec<String>) {
    let file = std::env::var("BYLEAVE_TEST_MODELS_FILE").map_or_else(
        |_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/models.json"),
        PathBuf::from,
    );
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let names = match std::env::var("BYLEAVE_TEST_MODELS") {
        Ok(list) => list.split(',').map(|s| s.trim().to_owned()).collect(),
        Err(_) => {
            // #124 [default]: the default set excludes the vibe model
            // (`mistral-vibe`). This ignored real-model test iterates every
            // model key of examples/models.json when BYLEAVE_TEST_MODELS is
            // unset, so once the vibe binding exists an on-request `--ignored`
            // run would pick it up and attempt a real call. Real-model
            // verification for vibe is a separate product-owner decision,
            // pending hard-budget and identity approval; until that decision
            // is made the vibe model is left out of the default set. The
            // explicit BYLEAVE_TEST_MODELS override still stands, and no
            // existing model's coverage is weakened.
            doc["models"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|name| name.as_str() != "mistral-vibe")
                .cloned()
                .collect()
        }
    };
    (doc, names)
}

fn config(doc: &Value, roles: Value) -> Config {
    let cfg = json!({
        "pack": "model-contract",
        "adapters": doc["adapters"],
        "services": doc["services"],
        "models": doc["models"],
        "roles": roles
    });
    Config::parse(&cfg.to_string()).unwrap()
}

/// Each model follows the proposal format well enough to answer a simple goal.
#[test]
#[ignore = "calls real models; see the file's header"]
fn each_model_answers_through_the_proposal_format() {
    let (doc, names) = bindings();
    let mut failures = Vec::new();
    for name in &names {
        let roles = json!([{
            "name": "doer",
            "subscribes": ["goal.submitted"],
            "model": name,
            "instructions": "Answer the goal.",
            "output_schema": {
                "type": "object",
                "properties": { "summary": { "type": "string" }, "answer": { "type": "string" } },
                "required": ["summary", "answer"],
                "additionalProperties": false
            }
        }]);
        let dir = tempfile::tempdir().unwrap();
        let mut k = Kernel::open(dir.path(), config(&doc, roles), options()).unwrap();
        let goal = k
            .submit_goal("What is six times seven? Answer with the number.")
            .unwrap();
        k.run_until_idle().unwrap();
        let (status, output) = k.goal_result(goal).unwrap().unwrap();
        let answer = output
            .as_ref()
            .and_then(|o| o["answer"].as_str())
            .unwrap_or_default()
            .to_owned();
        let attempts = k
            .log()
            .read_all()
            .unwrap()
            .iter()
            .filter(|e| e.event_type == "role.invoked")
            .count();
        println!("{name}: {status:?}, answer {answer:?}, {attempts} attempt(s)");
        if !matches!(status, GoalStatus::Produced { .. }) || !answer.contains("42") {
            failures.push(format!("{name}: {status:?}, answer {answer:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// NFR-PORT-1, FR-MOD-2: the doer-and-checker loop on local models only (D-34):
/// qwen3:14b does, llama3.1 checks, through Ollama on this machine.
#[test]
#[ignore = "needs Ollama running with qwen3:14b and llama3.1"]
fn the_doer_and_checker_loop_runs_offline_on_local_models() {
    let (doc, _) = bindings();
    let roles = json!([
        {
            "name": "writer",
            "subscribes": ["goal.submitted"],
            "model": "ollama-qwen3-14b",
            "instructions": "Write what the goal asks for. Give a one-sentence summary.",
            "output_schema": {
                "type": "object",
                "properties": { "summary": { "type": "string" }, "text": { "type": "string" } },
                "required": ["summary", "text"],
                "additionalProperties": false
            }
        },
        {
            "name": "reviewer",
            "checks": "writer",
            "model": "ollama-llama3.1",
            "instructions": "Check that the work does exactly what the goal asks. Pass it if it does; otherwise fail it and say what to fix."
        }
    ]);
    let dir = tempfile::tempdir().unwrap();
    let mut k = Kernel::open(dir.path(), config(&doc, roles), options()).unwrap();
    let goal = k
        .submit_goal("Write a haiku about rain: three lines, five, seven and five syllables.")
        .unwrap();
    k.run_until_idle().unwrap();

    let events = k.log().read_all().unwrap();
    for e in &events {
        println!("{:>3} {:<22} {}", e.seq, e.event_type, e.payload);
    }
    // Every model call went to a local server.
    for e in events.iter().filter(|e| e.event_type == "model.called") {
        let request = k
            .log()
            .get_json(e.payload["request"].as_str().unwrap())
            .unwrap()
            .unwrap();
        let base = request["settings"]["base_url"].as_str().unwrap_or("");
        assert!(base.starts_with("http://localhost"), "{base}");
    }
    // The loop ran: work was checked, and the goal ended or went to the human.
    assert!(events.iter().any(|e| e.event_type.starts_with("check.")));
    let status = &k.state().goals[&goal].status;
    let waiting_for_review = !k.state().pending_escalations().is_empty();
    assert!(
        matches!(status, GoalStatus::Completed { .. }) || waiting_for_review,
        "{status:?}"
    );
}
