//! D-82 exit criteria (`docs/ROADMAP.md`, long-running work under one root
//! goal): a project the configuration names by path, outside the `projects`
//! folder, is worked in as one inside it; and a clone of a repository the
//! owner works in, placed in the `projects` folder, is worked in with no
//! change to the kernel, the owner's repository pulling the kernel's commits
//! from it (Q-33).
//!
//! A kernel opens on Windows only (D-26); the configuration's check runs
//! everywhere. A sandboxed tool in a project named by path is
//! `k1_sandboxed_tools`'s, as it needs Docker.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Owner",
            "-c",
            "user.email=owner@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository with one commit by the owner.
fn repo(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    std::fs::write(dir.join("readme.md"), "the owner's\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "start"]);
    dir.to_owned()
}

/// One role that writes `note.md` through the workspace tool, then reports;
/// `extra` merged into the configuration.
fn config(extra: Value) -> Value {
    let write = json!({ "action": { "tool": "workspace.write",
        "arguments": { "path": "note.md", "content": "written by the kernel\n" } } });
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
        "tool_dirs": [Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")]
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    cfg
}

fn open(data: &Path, cfg: &Value) -> Result<Kernel, String> {
    let config = Config::parse(&cfg.to_string()).map_err(|e| e.to_string())?;
    Kernel::open(data, config, options()).map_err(|e| e.to_string())
}

/// Run one goal for `project` to its end, and return its status.
fn run_goal(k: &mut Kernel, project: &str) -> String {
    let r = match k.handle_human(HumanRequest::SubmitGoal {
        description: "Write the note".into(),
        project: Some(project.into()),
        simulate: false,
        pack: None,
    }) {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    };
    k.run_until_idle().unwrap();
    let goal = r["goal"].as_str().unwrap().to_owned();
    match k.handle_human(HumanRequest::GoalResult { goal }) {
        HumanResponse::Ok { result } => result["goal"]["status"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------------------
// A project the configuration names by path, outside the `projects` folder,
// is worked in as one inside it.
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn a_project_named_by_path_is_worked_in_as_one_in_the_projects_folder() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let elsewhere = repo(&dir.path().join("elsewhere").join("game"));
    let cfg = config(json!({
        "projects": projects,
        "project_folders": { "game": elsewhere }
    }));
    let mut k = open(&dir.path().join("data"), &cfg).unwrap();

    assert_eq!(run_goal(&mut k, "game"), "produced");
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("note.md")).unwrap(),
        "written by the kernel\n"
    );
    assert_eq!(
        git(&elsewhere, &["log", "-1", "--format=%an"]),
        "By Your Leave",
        "committed in the named folder"
    );
    assert!(git(&elsewhere, &["status", "--short"]).is_empty());
    assert!(
        !projects.join("game").exists(),
        "a project named by path is not looked for in the projects folder"
    );

    // A project not named keeps its place in the projects folder.
    assert_eq!(run_goal(&mut k, "notes"), "produced");
    assert!(projects.join("notes").join("note.md").is_file());
}

// ---------------------------------------------------------------------------
// The configuration's check: a name that is one plain folder name, and the
// absolute path of a git repository with a .git folder of its own.
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn a_project_named_by_path_must_be_a_repository_named_plainly() {
    let dir = tempfile::tempdir().unwrap();
    let good = repo(&dir.path().join("good"));
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    for (folders, why) in [
        (json!({ "a/b": good }), "not a project name"),
        (
            json!({ "game": "relative/path" }),
            "absolute path of a git repository",
        ),
        (
            json!({ "game": plain }),
            "absolute path of a git repository",
        ),
    ] {
        let cfg = config(json!({ "project_folders": folders }));
        let e = open(&dir.path().join("data"), &cfg)
            .err()
            .unwrap_or_else(|| panic!("{folders} was accepted"));
        assert!(
            e.contains("project_folders") && e.contains(why),
            "{folders}: {e}"
        );
    }
    let cfg = config(json!({ "project_folders": { "game": good } }));
    open(&dir.path().join("data"), &cfg).unwrap();
}

// ---------------------------------------------------------------------------
// A clone of a repository the owner works in, placed in the `projects`
// folder, is worked in with no change to the kernel, and the owner's
// repository pulls the kernel's commits from it (Q-33).
// ---------------------------------------------------------------------------

#[test]
#[cfg(windows)]
fn a_clone_in_the_projects_folder_is_worked_in_and_the_owner_pulls_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let owners = repo(&dir.path().join("owners"));
    let branch = git(&owners, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            owners.to_str().unwrap(),
            projects.join("game").to_str().unwrap(),
        ],
    );
    let cfg = config(json!({ "projects": projects }));
    let mut k = open(&dir.path().join("data"), &cfg).unwrap();
    assert_eq!(run_goal(&mut k, "game"), "produced");

    // The owner pulls: a fast-forward to the kernel's commit.
    git(
        &owners,
        &[
            "pull",
            "-q",
            "--ff-only",
            projects.join("game").to_str().unwrap(),
            &branch,
        ],
    );
    // The owner's git may check it out with its own line endings.
    assert_eq!(
        std::fs::read_to_string(owners.join("note.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "written by the kernel\n"
    );
    assert_eq!(
        git(&owners, &["log", "-1", "--format=%an"]),
        "By Your Leave"
    );

    // The owner's own work reaches the clone by a pull inside it.
    std::fs::write(owners.join("plan.md"), "the owner's plan\n").unwrap();
    git(&owners, &["add", "-A"]);
    git(&owners, &["commit", "-q", "-m", "plan"]);
    git(
        &projects.join("game"),
        &["pull", "-q", "--ff-only", "origin", &branch],
    );
    assert!(projects.join("game").join("plan.md").is_file());
}
