//! D-87's kernel side (`docs/ROADMAP.md`, the Claude Code adapter's cache):
//! the number of model requests a call made, when the adapter reports it,
//! is in the logged model call; when it does not, the call is logged as
//! before. They run the real binaries, with a scripted model. Windows only
//! until the Linux sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in ["by-your-leave-agent", "by-your-leave-model-scripted"] {
            cmd.args(["-p", p]);
        }
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn run(rules: Value) -> Vec<by_your_leave::log::Event> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |p: &Path, t: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    };
    write(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0", "description": "Writes notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": "NOTES-WRITER",
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let cfg = root.join("byleave.json");
    write(
        &cfg,
        &json!({
            "packs": ["notes"], "pack_dirs": ["packs"],
            "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
            "models": { "m": {
                "adapter": "scripted",
                "settings": { "model": "scripted-m", "rules": rules },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
            } }
        })
        .to_string(),
    );
    let config = Config::load(&cfg).unwrap();
    let mut k = Kernel::open(
        &root.join("data"),
        config,
        KernelOptions {
            agent_exe: bin("byleave-agent"),
            adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
            crash: None,
            insecure_test_grants: vec![],
            insecure_tool_args: vec![],
            container_engine: None,
        },
    )
    .unwrap();
    let r = k.handle_human(HumanRequest::SubmitGoal {
        description: "Write a note".into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    });
    assert!(matches!(r, HumanResponse::Ok { .. }), "{r:?}");
    k.run_until_idle().unwrap();
    k.log().read_all().unwrap()
}

#[test]
fn the_logged_model_call_shows_the_requests_the_adapter_counted() {
    let work = json!({ "work": { "summary": "a note" } }).to_string();
    let ev = run(json!([{ "text": work, "requests": 2 }]));
    let called: Vec<_> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .collect();
    assert_eq!(called.len(), 1);
    assert_eq!(called[0].schema_version, 2);
    assert_eq!(called[0].payload["requests"], 2);

    // An adapter that does not count: version 1, with no field.
    let ev = run(json!([{ "text": work }]));
    let called: Vec<_> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .collect();
    assert_eq!(called[0].schema_version, 1);
    assert!(called[0].payload.get("requests").is_none());
}
