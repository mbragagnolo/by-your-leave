//! D-74 (K-5): one commit identity per installation, set in its
//! configuration. Every commit the kernel makes or causes is by it: a host
//! tool's, through the git variables the kernel gives every tool process;
//! a sandboxed tool's, through the container's (`k1_sandboxed_tools`). The
//! identity in force is logged when it changes.
//!
//! A kernel opens on Windows only (D-26); the configuration's check runs
//! everywhere.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::Event;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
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
            "by-your-leave-tool-workspace",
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

fn git(ws: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A git working tree with one commit, by someone else.
fn workspace(root: &Path) -> PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    git(&ws, &["init", "-q"]);
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "start"]);
    ws
}

/// One role that writes a note through the workspace tool, then reports.
/// `identity`: the configuration's `commit_identity`, if any.
fn config(ws: &Path, identity: Option<Value>) -> Value {
    let write = json!({ "action": { "tool": "workspace.write",
        "arguments": { "path": "note.md", "content": "hello" } } });
    let rules = json!([
        { "when_contains": "Outcome:", "text": json!({ "work": { "summary": "done" } }).to_string() },
        { "text": write.to_string() }
    ]);
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "Write the note.", "tools": ["workspace.write"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")],
        "tool_settings": { "workspace": { "root": ws } }
    });
    if let Some(i) = identity {
        cfg["commit_identity"] = i;
    }
    cfg
}

fn open(data: &Path, cfg: &Value) -> Kernel {
    Kernel::open(data, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn changes(k: &Kernel) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "commit_identity.changed")
        .collect()
}

/// The author and the committer of the last commit.
fn last_by(ws: &Path) -> String {
    git(ws, &["log", "-1", "--format=%an <%ae>|%cn <%ce>"])
}

fn shoggoth() -> Value {
    json!({ "name": "Shoggoth", "email": "shoggoth@localhost" })
}

// ---------------------------------------------------------------------------
// With the key set, a write and its undo are by the installation. The
// workspace tool names By Your Leave itself with `-c user.name`, so this is
// also a host tool with an identity of its own, overridden.
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn a_write_and_its_undo_are_by_the_installation() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut k = open(&dir.path().join("data"), &config(&ws, Some(shoggoth())));
    k.submit_goal("Write a note").unwrap();
    k.run_until_idle().unwrap();
    assert!(ws.join("note.md").exists(), "the write ran");
    let by = "Shoggoth <shoggoth@localhost>|Shoggoth <shoggoth@localhost>";
    assert_eq!(last_by(&ws), by, "the write");

    let proposed = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .find(|e| e.event_type == "action.proposed")
        .unwrap()
        .id;
    let undone = k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    });
    assert!(matches!(undone, HumanResponse::Ok { .. }), "{undone:?}");
    assert!(!ws.join("note.md").exists(), "the write was reverted");
    assert_eq!(last_by(&ws), by, "the undo's revert");
}

// ---------------------------------------------------------------------------
// Without the key, By Your Leave's own identity (B-35), and nothing logged.
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn without_the_key_commits_are_by_by_your_leave() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut k = open(&dir.path().join("data"), &config(&ws, None));
    k.submit_goal("Write a note").unwrap();
    k.run_until_idle().unwrap();
    assert_eq!(
        last_by(&ws),
        "By Your Leave <byleave@localhost>|By Your Leave <byleave@localhost>"
    );
    assert!(changes(&k).is_empty(), "the default is not logged");
}

// ---------------------------------------------------------------------------
// The identity in force is logged at start when it is not the one the log
// last recorded, and only then.
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn the_identity_is_logged_when_it_changes_and_only_then() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let data = dir.path().join("data");
    let set = config(&ws, Some(shoggoth()));
    let unset = config(&ws, None);

    let k = open(&data, &set);
    let logged = changes(&k);
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].payload, shoggoth());
    drop(k);

    // The same again: nothing new.
    let k = open(&data, &set);
    assert_eq!(changes(&k).len(), 1);
    drop(k);

    // Back to the default: logged, since the log last recorded another.
    let k = open(&data, &unset);
    let logged = changes(&k);
    assert_eq!(logged.len(), 2);
    assert_eq!(
        logged[1].payload,
        json!({ "name": "By Your Leave", "email": "byleave@localhost" })
    );
    drop(k);
    let k = open(&data, &unset);
    assert_eq!(changes(&k).len(), 2);
}

// ---------------------------------------------------------------------------
// A bad value is refused at start, naming the field.
// ---------------------------------------------------------------------------

#[test]
fn a_bad_identity_is_refused_naming_the_field() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    for (identity, field) in [
        (
            json!({ "name": "", "email": "a@b" }),
            "commit_identity.name",
        ),
        (
            json!({ "name": "  ", "email": "a@b" }),
            "commit_identity.name",
        ),
        (
            json!({ "name": "A\nB", "email": "a@b" }),
            "commit_identity.name",
        ),
        (
            json!({ "name": "A", "email": "<a@b>" }),
            "commit_identity.email",
        ),
        (json!({ "name": "A", "email": "" }), "commit_identity.email"),
    ] {
        let err = Config::parse(&config(&ws, Some(identity.clone())).to_string())
            .err()
            .unwrap_or_else(|| panic!("{identity} was accepted"));
        assert!(err.contains(field), "{identity}: {err}");
    }
    let missing = Config::parse(&config(&ws, Some(json!({ "name": "A" }))).to_string());
    assert!(missing.is_err(), "both fields are needed");
}
