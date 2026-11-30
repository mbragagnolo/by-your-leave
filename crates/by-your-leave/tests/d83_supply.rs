//! D-83 exit criteria (`docs/ROADMAP.md`, a supply folder for sandboxed
//! tools), on the host side: an adapter that declares `"supply": true` gets
//! its project's supply folder, `<supplies>/<project>`, on each call that
//! names a project, and may write it; one that does not, or a call that names
//! no project, gets none; and an installation with no `supplies` folder
//! refuses such an adapter. The sandbox's side, `/supply` mounted read-only,
//! is `k1_sandboxed_tools`'s, as it needs Docker.
//!
//! A kernel opens on Windows only (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = // Beside the workspace's other programs: `target/tmp`'s sibling for
    // this profile.
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) { "debug" } else { "release" });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-scripted",
        ] {
            cmd.args(["-p", p]);
        }
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn options() -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: None,
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The host adapter that has `tool`: `fetcher` declares the supply and
/// writes `deps.txt` into it; `plain` does not declare it.
fn tools(root: &Path, tool: &str) -> PathBuf {
    let decl = |name: &str| {
        json!({
            "name": name, "description": "a test tool",
            "input_schema": { "type": "object" }, "class": 0,
            "class_from_arguments": false, "undo": null, "undo_window_s": null,
            "cost_estimate_micros": 0, "simulator": false
        })
    };
    let dir = root.join("tools");
    let _ = std::fs::remove_dir_all(&dir);
    for (adapter, supply, name) in [
        ("fetcher", true, "fetch.get"),
        ("plain", false, "plain.get"),
    ]
    .into_iter()
    .filter(|(_, _, name)| *name == tool)
    {
        write_file(
            &dir.join(adapter).join("tool.json"),
            &json!({
                "format": 1, "adapter": adapter, "version": "1",
                "command": bin("byleave-tool-scripted"),
                "supply": supply, "network": [],
                "tools": [decl(name)]
            })
            .to_string(),
        );
    }
    dir
}

/// One role that calls `tool`, then reports; `extra` merged in.
fn config(root: &Path, tool: &str, extra: Value) -> Value {
    let act = json!({ "action": { "tool": tool, "arguments": {} } }).to_string();
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [
                { "when_contains": "Outcome:", "text": done },
                { "text": act }
            ] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER", "tools": [tool],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tools(root, tool)],
        "tool_settings": { "fetcher": { "supply_files": { "fetch.get": {
            "deps.txt": "dependency 1.0\n"
        } } } },
        "supplies": root.join("supplies")
    });
    std::fs::create_dir_all(root.join("supplies")).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    cfg
}

fn open(data: &Path, cfg: &Value) -> Result<Kernel, String> {
    let config = Config::parse(&cfg.to_string()).map_err(|e| e.to_string())?;
    Kernel::open(data, config, options()).map_err(|e| e.to_string())
}

/// What the tool reported, for a goal on `project`.
fn run(k: &mut Kernel, project: Option<&str>) -> Value {
    let goal: GoalId = k.submit("Get the supply", project, false).unwrap();
    k.run_until_idle().unwrap();
    let events: Vec<Event> = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect();
    let executed = events
        .iter()
        .find(|e| e.event_type == "action.executed")
        .unwrap_or_else(|| {
            let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
            panic!("no action.executed: {types:?}")
        });
    k.log()
        .get_json(executed.payload["output"].as_str().unwrap())
        .unwrap()
        .unwrap()
}

// ---------------------------------------------------------------------------
// A host tool that declares the supply gets its project's folder and may write
// it; each project has its own.
// ---------------------------------------------------------------------------

#[test]
fn a_host_tool_that_declares_the_supply_writes_its_projects_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), "fetch.get", json!({}));
    let mut k = open(&dir.path().join("data"), &cfg).unwrap();
    let supplies = dir.path().join("supplies");

    let r = run(&mut k, Some("alpha"));
    assert_eq!(
        r["supply_dir"],
        json!(supplies.join("alpha").display().to_string()),
        "{r}"
    );
    assert_eq!(
        std::fs::read_to_string(supplies.join("alpha").join("deps.txt")).unwrap(),
        "dependency 1.0\n",
        "the kernel made the project's folder, and the tool wrote it"
    );

    // Another project gets a folder of its own.
    let r = run(&mut k, Some("beta"));
    assert_eq!(
        r["supply_dir"],
        json!(supplies.join("beta").display().to_string())
    );
    assert!(supplies.join("beta").join("deps.txt").is_file());

    // A call that names no project gets none.
    let r = run(&mut k, None);
    assert!(r.get("supply_dir").is_none(), "{r}");
}

// ---------------------------------------------------------------------------
// A tool that does not declare the supply gets no `supply_dir`.
// ---------------------------------------------------------------------------

#[test]
fn a_tool_that_does_not_declare_the_supply_gets_none() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), "plain.get", json!({}));
    let mut k = open(&dir.path().join("data"), &cfg).unwrap();
    let r = run(&mut k, Some("alpha"));
    assert!(r.get("supply_dir").is_none(), "{r}");
    assert!(!dir.path().join("supplies").join("alpha").exists());
}

// ---------------------------------------------------------------------------
// An adapter that declares the supply, on an installation that names no
// `supplies` folder, is refused with a message that names the setting.
// ---------------------------------------------------------------------------

#[test]
fn a_supply_with_no_supplies_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path(), "fetch.get", json!({}));
    cfg.as_object_mut().unwrap().remove("supplies");
    let e = open(&dir.path().join("data"), &cfg)
        .err()
        .expect("the kernel started");
    assert!(
        e.contains("fetcher") && e.contains("`supplies`"),
        "the message names the adapter and the setting: {e}"
    );
    // A relative or missing folder is refused too.
    cfg["supplies"] = json!("relative/supplies");
    let e = open(&dir.path().join("data"), &cfg).err().unwrap();
    assert!(e.contains("`supplies` must be the absolute path"), "{e}");
    // With no adapter that declares it, no folder is needed.
    let mut plain = config(dir.path(), "plain.get", json!({}));
    plain.as_object_mut().unwrap().remove("supplies");
    open(&dir.path().join("data"), &plain).unwrap();
}
