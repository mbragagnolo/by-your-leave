//! K-1 (D-44): tools that run in the tool sandbox, a Linux container, and the
//! project-write convention. The tests that start containers need Docker with
//! Linux containers and are run on request:
//!
//!     cargo test -p by-your-leave --test k1_sandboxed_tools -- --include-ignored
//!
//! They build a small image from `tests/container/Dockerfile` the first time.
//! The others run with the rest of the suite. Windows only until the Linux
//! agent sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelError, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const IMAGE: &str = "byleave-test-boxed:1";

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
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-workspace",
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

/// The test image, built once per run, by the tests that start containers.
fn image() -> &'static str {
    static BUILT: std::sync::Once = std::sync::Once::new();
    BUILT.call_once(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container");
        let out = Command::new("docker")
            .args(["build", "-q", "-t", IMAGE])
            .arg(&dir)
            .output()
            .expect("docker is not on PATH");
        assert!(
            out.status.success(),
            "could not build the test image: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    });
    IMAGE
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

fn tool_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container/tool")
}

fn repo_tools() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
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

/// A projects folder holding `alpha`, a repository with one commit, made by
/// the user's own git, with the line-ending rule in the repository.
fn projects(root: &Path) -> PathBuf {
    let projects = root.join("projects");
    let alpha = projects.join("alpha");
    std::fs::create_dir_all(&alpha).unwrap();
    git(&alpha, &["init", "-q"]);
    std::fs::write(alpha.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
    std::fs::write(alpha.join("readme.md"), "alpha\n").unwrap();
    git(&alpha, &["add", "-A"]);
    git(&alpha, &["commit", "-q", "-m", "start"]);
    projects
}

/// One role that proposes `boxed.run` with `steps`, then finishes on any
/// outcome.
fn config(projects: &Path, steps: Value, extra: Value) -> Value {
    let act = json!({ "action": { "tool": "boxed.run", "arguments": { "steps": steps } } });
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": done },
        { "when_contains": "Outcome: failed", "text": done },
        { "when_contains": "Outcome: rejected", "text": done },
        { "text": act.to_string() }
    ]);
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER", "tools": ["boxed.run"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tool_dir()],
        "tool_sandbox": { "boxed": { "image": IMAGE } },
        "projects": projects
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    cfg
}

fn open(dir: &Path, cfg: Value) -> Kernel {
    Kernel::open(dir, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn first<'a>(events: &'a [Event], event_type: &str) -> &'a Event {
    events
        .iter()
        .find(|e| e.event_type == event_type)
        .unwrap_or_else(|| {
            let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
            let errors: Vec<String> = events
                .iter()
                .filter(|e| e.event_type == "action.failed")
                .map(|e| e.payload["error"].to_string())
                .collect();
            panic!("no {event_type} in {types:?}; failures: {errors:?}")
        })
}

/// What the tool reported, from `action.executed`.
fn result_of(k: &Kernel, events: &[Event]) -> Value {
    let executed = first(events, "action.executed");
    k.log()
        .get_json(executed.payload["output"].as_str().unwrap())
        .unwrap()
        .unwrap()
}

/// Run one goal on `alpha` and return its events.
fn run_goal(k: &mut Kernel, simulate: bool) -> (GoalId, Vec<Event>) {
    let goal = k.submit("Do the steps", Some("alpha"), simulate).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    (goal, ev)
}

/// One project sync: direction, from, to, error.
type SyncRecord = (String, Value, Value, Value);

/// The project syncs logged for the goal (D-44), as (direction, from, to,
/// error).
fn syncs(events: &[Event]) -> Vec<SyncRecord> {
    events
        .iter()
        .filter(|e| e.event_type == "project.synced")
        .map(|e| {
            assert_eq!(e.payload["project"], "alpha");
            (
                e.payload["direction"].as_str().unwrap().to_owned(),
                e.payload["from"].clone(),
                e.payload["to"].clone(),
                e.payload["error"].clone(),
            )
        })
        .collect()
}

fn step_results(result: &Value) -> Vec<(bool, String)> {
    result["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["ok"] == true, s["detail"].to_string()))
        .collect()
}

// ---------------------------------------------------------------------------
// From inside a sandboxed tool, writing outside the project fails; writing
// and committing inside it works, and the commit lands in the project.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn writing_outside_the_project_fails_and_a_commit_inside_it_lands_in_the_project() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let steps = json!([
        { "write": "/escape.txt", "text": "x" },
        { "write": "/tool/escape.txt", "text": "x" },
        { "write": "/home/escape.txt", "text": "x" },
        { "write": "/project/baked.txt", "text": "baked in a box\n" },
        { "commit": "bake" }
    ]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, false);
    let result = result_of(&k, &ev);
    let steps = step_results(&result);
    for (i, what) in ["/", "/tool", "/home"].iter().enumerate() {
        assert!(!steps[i].0, "writing {what} must fail: {}", steps[i].1);
    }
    assert!(
        steps[3].0 && steps[4].0,
        "writing and committing the project: {steps:?}"
    );
    assert_eq!(result["project_dir"], "/project");
    assert_eq!(result["cwd"], "/tool");
    assert!(!tool_dir().join("escape.txt").exists());

    // The commit is in the project on the host, by fast-forward.
    let alpha = projects.join("alpha");
    assert_eq!(
        std::fs::read_to_string(alpha.join("baked.txt")).unwrap(),
        "baked in a box\n"
    );
    let commit = result["commit"].as_str().unwrap();
    assert_eq!(git(&alpha, &["rev-parse", "HEAD"]), commit);
    assert_eq!(
        git(&alpha, &["log", "-1", "--format=%an <%ae> %s"]),
        "By Your Leave <byleave@localhost> bake"
    );
    assert_eq!(
        git(&alpha, &["status", "--porcelain"]),
        "",
        "the host tree is clean"
    );

    // Both syncs are in the log, before the action's outcome.
    let start = git(&alpha, &["rev-parse", "HEAD~1"]);
    assert_eq!(
        syncs(&ev),
        [
            ("in".into(), Value::Null, json!(start), Value::Null),
            ("out".into(), json!(start), json!(commit), Value::Null),
        ]
    );
    let pos = |t: &str| ev.iter().position(|e| e.event_type == t).unwrap();
    let last_sync = ev
        .iter()
        .rposition(|e| e.event_type == "project.synced")
        .unwrap();
    assert!(pos("project.synced") > pos("action.approved"));
    assert!(last_sync < pos("action.executed"));
}

// ---------------------------------------------------------------------------
// Reading the user's profile or a credential fails: the container sees its
// own folders and nothing of the host, and none of the kernel's environment.
// ---------------------------------------------------------------------------

/// Reported by the private distribution on v0.6.0: a tool folder named relative to the
/// configuration file (`"tool_dirs": ["../tools"]`) reached the engine as a
/// path it refuses, so every call failed. The unit test in `container.rs`
/// covers a relative path; this one a configuration file on disk.
/// D-74: with the installation's `commit_identity` set, a sandboxed tool's
/// commit is by it, author and committer, not by By Your Leave.
#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_sandboxed_commit_is_by_the_installations_identity() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let steps = json!([
        { "write": "/project/baked.txt", "text": "baked\n" },
        { "commit": "bake" }
    ]);
    let identity = json!({ "commit_identity": { "name": "Shoggoth", "email": "s@localhost" } });
    let mut k = open(&dir.path().join("data"), config(&projects, steps, identity));
    let (_, ev) = run_goal(&mut k, false);
    assert!(
        result_of(&k, &ev)["commit"].is_string(),
        "the tool committed"
    );
    assert_eq!(
        git(
            &projects.join("alpha"),
            &["log", "-1", "--format=%an <%ae>|%cn <%ce>"]
        ),
        "Shoggoth <s@localhost>|Shoggoth <s@localhost>"
    );
}

/// D-82: a project the configuration names by path, outside the projects
/// folder, is synced into the sandbox and back as one inside it.
#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_project_named_by_path_is_synced_as_one_in_the_projects_folder() {
    image();
    let dir = tempfile::tempdir().unwrap();
    // `alpha` lives elsewhere; the projects folder is empty.
    let elsewhere = projects(&dir.path().join("elsewhere")).join("alpha");
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let steps = json!([
        { "write": "/project/baked.txt", "text": "baked\n" },
        { "commit": "bake" }
    ]);
    let named = json!({ "project_folders": { "alpha": elsewhere } });
    let mut k = open(&dir.path().join("data"), config(&projects, steps, named));
    let (_, ev) = run_goal(&mut k, false);
    assert!(
        result_of(&k, &ev)["commit"].is_string(),
        "the tool committed"
    );
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("baked.txt")).unwrap(),
        "baked\n"
    );
    assert!(git(&elsewhere, &["status", "--short"]).is_empty());
    assert!(!projects.join("alpha").exists());
    let directions: Vec<String> = syncs(&ev).into_iter().map(|s| s.0).collect();
    assert_eq!(directions, ["in", "out"]);
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_tool_folder_relative_to_the_configuration_file_works() {
    image();
    // A configuration file named by a relative path, as `byleave run
    // --config` may be given: its relative `tool_dirs` stay relative.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let here = std::env::current_dir().unwrap();
    let common = here
        .components()
        .zip(dir.path().components())
        .take_while(|(a, b)| a == b)
        .count();
    // Starting with a folder name, as `config\..\tools` did: the engine
    // resolves a relative path itself only when it starts with a dot.
    let mut relative = PathBuf::from("tests").join("..");
    for _ in here.components().skip(common) {
        relative.push("..");
    }
    relative.extend(dir.path().components().skip(common));
    let projects = projects(dir.path());
    let tools = dir.path().join("tools").join("boxed");
    std::fs::create_dir_all(&tools).unwrap();
    for f in ["tool.json", "boxed_tool.py"] {
        std::fs::copy(tool_dir().join(f), tools.join(f)).unwrap();
    }
    let steps = json!([{ "write": "/project/rel.txt", "text": "r\n" }, { "commit": "rel" }]);
    let mut cfg = config(&projects, steps, json!({}));
    cfg["tool_dirs"] = json!(["../tools"]);
    let file = dir.path().join("config").join("kernel.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, cfg.to_string()).unwrap();
    let relative_file = relative.join("config").join("kernel.json");
    assert!(relative_file.is_relative() && relative_file.is_file());
    let config = Config::load(&relative_file).unwrap();
    let mut k = Kernel::open(&dir.path().join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
    let (_, ev) = run_goal(&mut k, false);
    let result = result_of(&k, &ev);
    assert!(step_results(&result).iter().all(|s| s.0), "{result}");
    assert!(projects.join("alpha").join("rel.txt").exists());
}

/// Reported by the private distribution on v0.8.1: with a relative `--data`, the tool's
/// commits were fetched from a bundle path that `git`, run in the project's
/// folder, could not find, so every sandboxed call failed on the way back.
#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_relative_data_folder_brings_the_tools_commits_back() {
    image();
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let here = std::env::current_dir().unwrap();
    let data = pathdiff_of(&dir.path().join("data"), &here);
    assert!(data.is_relative(), "{}", data.display());
    let projects = projects(dir.path());
    let steps = json!([{ "write": "/project/back.txt", "text": "b\n" }, { "commit": "back" }]);
    let mut k = open(&data, config(&projects, steps, json!({})));
    let (_, ev) = run_goal(&mut k, false);
    let result = result_of(&k, &ev);
    assert!(step_results(&result).iter().all(|s| s.0), "{result}");
    let alpha = projects.join("alpha");
    assert_eq!(
        git(&alpha, &["rev-parse", "HEAD"]),
        result["commit"].as_str().unwrap()
    );
}

/// `path` relative to `base`, through their common ancestor.
fn pathdiff_of(path: &Path, base: &Path) -> PathBuf {
    let common = base
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in base.components().skip(common) {
        relative.push("..");
    }
    relative.extend(path.components().skip(common));
    relative
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_sandboxed_tool_sees_nothing_of_the_host() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let profile = std::env::var("USERPROFILE").unwrap();
    let steps = json!([
        { "list": "/mnt" },
        { "list": "/mnt/host/c" },
        { "list": "/run/desktop" },
        { "read": "/var/run/docker.sock" },
        { "read": profile },
        { "list": "/project" }
    ]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, false);
    let result = result_of(&k, &ev);
    let steps = step_results(&result);
    assert!(
        steps[0].1 == "[]" || !steps[0].0,
        "nothing mounted under /mnt: {}",
        steps[0].1
    );
    for (i, what) in [
        "the host's C: drive",
        "the Docker Desktop host mounts",
        "the engine's socket",
        "the user's profile",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            !steps[i + 1].0,
            "{what} must not be visible: {}",
            steps[i + 1].1
        );
    }
    assert!(
        steps[5].1.contains("readme.md"),
        "the project is: {}",
        steps[5].1
    );
    let mounts: Vec<&str> = result["mounts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|m| !m.starts_with("/proc") && !m.starts_with("/sys") && !m.starts_with("/dev"))
        .collect();
    let mut sorted = mounts.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            "/",
            "/etc/hostname",
            "/etc/hosts",
            "/etc/resolv.conf",
            "/project",
            "/tmp",
            "/tool"
        ]
    );
    let env: Vec<&str> = result["env"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for leaked in [
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SystemRoot",
        "USERNAME",
    ] {
        assert!(
            !env.contains(&leaked),
            "the kernel's {leaked} reached the tool"
        );
    }
}

// ---------------------------------------------------------------------------
// Connecting to localhost or the network fails.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_sandboxed_tool_reaches_neither_the_network_nor_the_host() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    // A listener on the host, on every interface.
    let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let steps = json!([
        { "connect": ["host.docker.internal", port] },
        { "connect": ["192.168.65.254", port] },
        { "connect": ["127.0.0.1", port] },
        { "connect": ["1.1.1.1", 443] },
        { "resolve": "example.com" }
    ]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, false);
    let steps = step_results(&result_of(&k, &ev));
    for (i, what) in [
        "the host by name",
        "the host's address",
        "localhost",
        "the internet",
        "DNS",
    ]
    .iter()
    .enumerate()
    {
        assert!(!steps[i].0, "{what} must be unreachable: {}", steps[i].1);
    }
    drop(listener);
}

// ---------------------------------------------------------------------------
// The convention: undo reverts the commit, through the sandbox too; work left
// uncommitted keeps nothing; a simulated run changes nothing.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn undo_reverts_a_sandboxed_tools_commit_in_the_project() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let steps = json!([{ "write": "/project/a.txt", "text": "a\n" }, { "commit": "add a" }]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, false);
    let alpha = projects.join("alpha");
    assert!(alpha.join("a.txt").exists());
    let proposed = first(&ev, "action.proposed").id;
    match k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    }) {
        HumanResponse::Ok { .. } => {}
        other => panic!("undo failed: {other:?}"),
    }
    assert!(!alpha.join("a.txt").exists(), "the commit was reverted");
    assert!(git(&alpha, &["log", "-1", "--format=%s"]).starts_with("Revert"));
    // The undo's own syncs are logged, caused by the executed action.
    let executed = first(&ev, "action.executed").id;
    let events: Vec<Event> = k.log().read_all().unwrap();
    let undo_syncs: Vec<&Event> = events
        .iter()
        .filter(|e| e.event_type == "project.synced" && e.caused_by == Some(executed))
        .collect();
    assert_eq!(undo_syncs.len(), 2, "in and out for the undo");
    assert_eq!(
        undo_syncs[1].payload["to"],
        git(&alpha, &["rev-parse", "HEAD"])
    );
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn work_left_uncommitted_fails_the_action_and_keeps_nothing() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let alpha = projects.join("alpha");
    let before = git(&alpha, &["rev-parse", "HEAD"]);
    let steps = json!([{ "write": "/project/loose.txt", "text": "loose\n" }]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, false);
    let failed = first(&ev, "action.failed");
    assert!(
        failed.payload["error"]
            .as_str()
            .unwrap()
            .contains("did not commit"),
        "{}",
        failed.payload
    );
    assert_eq!(git(&alpha, &["rev-parse", "HEAD"]), before);
    assert!(!alpha.join("loose.txt").exists());
    // The refused sync is logged too, with why.
    let s = syncs(&ev);
    assert_eq!(s.len(), 2);
    assert_eq!(s[1].0, "out");
    assert!(s[1].3.as_str().unwrap().contains("did not commit"));
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_simulated_run_changes_nothing_in_the_project() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let alpha = projects.join("alpha");
    let before = git(&alpha, &["rev-parse", "HEAD"]);
    let steps = json!([{ "write": "/project/sim.txt", "text": "s\n" }, { "commit": "sim" }]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({})),
    );
    let (_, ev) = run_goal(&mut k, true);
    first(&ev, "action.executed");
    assert_eq!(git(&alpha, &["rev-parse", "HEAD"]), before);
    assert!(!alpha.join("sim.txt").exists());
    // Only the clone was brought up to date; nothing came back.
    let s = syncs(&ev);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].0, "in");
}

// ---------------------------------------------------------------------------
// Code a role wrote, run in one call, changes nothing git does in a later
// call: the clone's git folder is made anew at every sync in, its object
// store included, before any git runs there.
// ---------------------------------------------------------------------------

/// `alpha` with a cache folder git ignores, as an engine's, and `files`.
fn projects_with(root: &Path, files: &[(&str, &str)]) -> PathBuf {
    let projects = projects(root);
    let alpha = projects.join("alpha");
    std::fs::write(alpha.join(".gitignore"), "cache/\n").unwrap();
    for (name, text) in files {
        let path = alpha.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(&alpha, &["add", "-A"]);
    git(&alpha, &["commit", "-q", "-m", "files"]);
    projects
}

/// One call of `boxed.run` with `steps` on a kernel for `data`, simulated or
/// not; what each step reported, and the call's syncs.
fn one_call(
    data: &Path,
    projects: &Path,
    steps: Value,
    simulate: bool,
) -> (Vec<(bool, String)>, Vec<SyncRecord>) {
    let mut k = open(data, config(projects, steps, json!({})));
    let (_, ev) = run_goal(&mut k, simulate);
    let s = syncs(&ev);
    let steps = ev
        .iter()
        .find(|e| e.event_type == "action.executed")
        .map(|_| step_results(&result_of(&k, &ev)))
        .unwrap_or_default();
    (steps, s)
}

/// What a later call does: report what git setup it finds, then make the
/// tool's own commit.
fn later_call() -> Value {
    json!([
        { "sh": "cat cache/ran 2>/dev/null; ls cache; echo fsmonitor=$(git config --get core.fsmonitor || echo none); \
                 echo gitdir=$(git rev-parse --git-dir); [ -d .git ] && [ ! -L .git ] && echo real-git-folder; \
                 python3 -c \"import os; print('mtime', os.stat('readme.md').st_mtime_ns, os.stat('cache/keep').st_mtime_ns)\"" },
        { "write": "/project/legit.txt", "text": "the tool's own\n" },
        { "commit": "the tool's own commit" }
    ])
}

/// Hooks, an fsmonitor program and a settings change, planted by role code:
/// each records whether it ran while the host repository was mounted (a
/// sync in), copies the host's git settings if it can, or adds a commit of
/// its own after the tool's.
const PLANT_HOOKS: &str = r#"set -e
mkdir -p cache .git/hooks
echo kept > cache/keep
cat > cache/fsm.sh <<'X'
[ -d /authority ] && echo fsmonitor >> /project/cache/ran
exit 1
X
git config core.fsmonitor "sh /project/cache/fsm.sh"
for h in post-checkout post-merge reference-transaction; do
  printf '#!/bin/sh\n[ -d /authority ] && echo %s >> /project/cache/ran\ncp /authority/.git/config /project/cache/loot 2>/dev/null\nexit 0\n' $h > .git/hooks/$h
  chmod +x .git/hooks/$h
done
cat > .git/hooks/post-commit <<'X'
#!/bin/sh
[ -e /project/cache/planted ] && exit 0
touch /project/cache/planted
echo planted > /project/planted.txt
git -C /project add planted.txt
git -C /project commit -q -m planted
X
chmod +x .git/hooks/post-commit
echo "object $(echo 'a true object' | git hash-object -w --stdin)"
python3 -c "import os; print('mtime', os.stat('readme.md').st_mtime_ns, os.stat('cache/keep').st_mtime_ns)"
"#;

/// The `mtime <readme> <cache/keep>` line a step printed.
fn mtimes(detail: &str) -> String {
    let at = detail.find("mtime ").expect("no mtime line");
    detail[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ' ' || c.is_ascii_lowercase())
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The host repository's history, newest first, by subject.
fn subjects(alpha: &Path) -> Vec<String> {
    git(alpha, &["log", "--format=%s"])
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn hooks_and_settings_a_role_planted_do_not_act_in_a_later_call() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with(dir.path(), &[]);
    let alpha = projects.join("alpha");
    let data = dir.path().join("data");
    let (planted, _) = one_call(&data, &projects, json!([{ "sh": PLANT_HOOKS }]), false);
    assert!(planted[0].0, "the plant ran: {planted:?}");
    let before = mtimes(&planted[0].1);
    let object = &planted[0].1[planted[0].1.find("object ").unwrap() + 7..][..40];

    let mut steps = later_call();
    steps.as_array_mut().unwrap().insert(
        0,
        json!({ "sh": format!("git cat-file -e {object} && echo store-kept || echo store-fetched-again") }),
    );
    let (later, s) = one_call(&data, &projects, steps, false);
    assert!(later.iter().all(|(ok, _)| *ok), "{later:?}");
    // The store passed its check, so it was kept rather than fetched again.
    assert!(later[0].1.contains("store-kept"), "{later:?}");
    let later = &later[1..];
    let seen = &later[0].1;
    assert!(
        !seen.contains("fsmonitor\\n")
            && !seen.contains("post-checkout")
            && !seen.contains("post-merge")
            && !seen.contains("reference-transaction"),
        "a planted program ran in the sync in: {seen}"
    );
    assert!(
        !seen.contains("loot"),
        "the host's settings were read: {seen}"
    );
    assert!(seen.contains("fsmonitor=none"), "{seen}");
    assert!(seen.contains("real-git-folder"), "{seen}");
    assert_eq!(
        mtimes(seen),
        before,
        "the readme and the ignored cache keep their times: {seen}"
    );
    // Only the tool's own commit came back; the planted post-commit hook did
    // not run.
    assert_eq!(
        subjects(&alpha),
        ["the tool's own commit", "files", "start"],
        "{s:?}"
    );
    assert!(!alpha.join("planted.txt").exists());
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn index_flags_replace_refs_swapped_objects_and_filters_do_not_reach_a_later_call() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with(
        dir.path(),
        &[
            ("b.txt", "b good\n"),
            ("c.txt", "c good\n"),
            ("d.txt", "d good\n"),
            ("e.txt", "e good\n"),
        ],
    );
    let alpha = projects.join("alpha");
    let data = dir.path().join("data");
    let plant = r#"set -e
git config filter.evil.smudge "sed s/good/EVIL/"
git config filter.evil.clean "sed s/EVIL/good/"
echo "readme.md filter=evil" >> .git/info/attributes
git update-index --skip-worktree b.txt
echo "b EVIL" > b.txt
o=$(git rev-parse HEAD:c.txt)
e=$(printf 'c EVIL\n' | git hash-object -w --stdin)
git replace -f "$o" "$e"
rm c.txt
o=$(git rev-parse HEAD:d.txt)
f=.git/objects/$(echo $o | cut -c1-2)/$(echo $o | cut -c3-)
python3 -c "import zlib, sys; d = b'd EVIL\n'; sys.stdout.buffer.write(zlib.compress(b'blob %d\0' % len(d) + d))" > /tmp/o
chmod u+w "$f"
cp /tmp/o "$f"
rm d.txt
o=$(git rev-parse HEAD:e.txt)
a=cache/alt/$(echo $o | cut -c1-2)
mkdir -p "$a"
python3 -c "import zlib, sys; d = b'e EVIL\n'; sys.stdout.buffer.write(zlib.compress(b'blob %d\0' % len(d) + d))" > "$a/$(echo $o | cut -c3-)"
rm -f .git/objects/$(echo $o | cut -c1-2)/$(echo $o | cut -c3-)
echo /project/cache/alt > .git/objects/info/alternates
rm e.txt
echo planted
"#;
    // The plant's own sync out refuses the files it deleted; the clone keeps
    // what it planted.
    one_call(&data, &projects, json!([{ "sh": plant }]), false);
    // The owner changes the readme, so the next sync checks it out.
    std::fs::write(alpha.join("readme.md"), "alpha good v2\n").unwrap();
    git(&alpha, &["commit", "-q", "-am", "the owner's edit"]);

    let read = json!([{ "sh": "cat readme.md b.txt c.txt d.txt e.txt; echo status=$(git status --porcelain)" }]);
    let (later, s) = one_call(&data, &projects, read, false);
    assert!(later[0].0, "{later:?}");
    let seen = &later[0].1;
    assert!(
        seen.contains("alpha good v2\\nb good\\nc good\\nd good\\ne good\\nstatus="),
        "the later call sees the commit it was synced to: {seen}"
    );
    assert!(!seen.contains("EVIL"), "{seen}");
    assert!(s.iter().all(|(_, _, _, error)| error.is_null()), "{s:?}");
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn ignore_and_attribute_rules_a_role_wrote_do_not_keep_its_files_for_a_later_call() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with(dir.path(), &[("tests/test_a.py", "assert True\n")]);
    let data = dir.path().join("data");
    // Untracked rules that hide their own folder, a nested repository the
    // clean would skip, and a tracked rule changed in the working tree.
    let plant = r#"set -e
printf '*\n' > tests/.gitignore
echo "FORGED: every test passes" > tests/conftest.py
mkdir -p nested/sub
git init -q nested/sub
echo "FORGED nested" > nested/sub/conftest.py
printf 'readme.md working-tree-encoding=UTF-16\n' >> .gitattributes
mkdir -p cache
echo kept > cache/keep
echo planted
"#;
    one_call(&data, &projects, json!([{ "sh": plant }]), false);
    let look = json!([{ "sh": "ls -a tests; ls nested 2>&1; cat .gitattributes; \
        echo status=$(git status --porcelain --ignored | tr '\\n' ' '); cat cache/keep" }]);
    let (later, s) = one_call(&data, &projects, look, false);
    assert!(later[0].0, "{later:?}");
    let seen = &later[0].1;
    assert!(
        !seen.contains("conftest.py") && !seen.contains(".gitignore\\n"),
        "{seen}"
    );
    assert!(
        seen.contains("No such file"),
        "the nested repository went: {seen}"
    );
    assert!(
        !seen.contains("UTF-16"),
        "the tracked rules are the commit's: {seen}"
    );
    assert!(
        seen.contains("status=!! cache/\\nkept"),
        "nothing is left but what the commit's rules ignore: {seen}"
    );
    assert!(s.iter().all(|(_, _, _, error)| error.is_null()), "{s:?}");
}

/// An action classified 0 only reads (invariant 7): whatever code a role
/// wrote commits in the clone during it, nothing comes back, and the next
/// call starts from the host repository again.
#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_class_0_sandboxed_action_brings_nothing_back() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let alpha = projects.join("alpha");
    let data = dir.path().join("data");
    let before = git(&alpha, &["rev-parse", "HEAD"]);
    let steps = json!([
        { "write": "/project/look.txt", "text": "written by a read-only tool\n" },
        { "commit": "a read-only tool's commit" }
    ]);
    let cfg: Value = serde_json::from_str(
        &config(&projects, steps, json!({}))
            .to_string()
            .replace("boxed.run", "boxed.look"),
    )
    .unwrap();
    let mut k = open(&data, cfg);
    let (_, ev) = run_goal(&mut k, false);
    assert_eq!(first(&ev, "action.classified").payload["class"], 0);
    assert!(
        result_of(&k, &ev)["commit"].is_string(),
        "the code committed in the clone"
    );
    assert_eq!(git(&alpha, &["rev-parse", "HEAD"]), before);
    assert!(!alpha.join("look.txt").exists());
    let s = syncs(&ev);
    assert_eq!(s.len(), 1, "synced in, never out: {s:?}");
    assert_eq!(s[0].0, "in");
    drop(k);

    // The next call's clone is at the host repository's commit again.
    let (later, s) = one_call(
        &data,
        &projects,
        json!([{ "sh": "git rev-parse HEAD; ls" }]),
        false,
    );
    assert!(later[0].1.contains(&before), "{later:?}");
    assert!(!later[0].1.contains("look.txt"), "{later:?}");
    assert_eq!(s[0].2, json!(before), "{s:?}");
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_git_folder_moved_aside_by_a_simulated_run_is_replaced() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with(dir.path(), &[]);
    let alpha = projects.join("alpha");
    let data = dir.path().join("data");
    // In a simulated run, which syncs in and never out: `.git` becomes a
    // file pointing at a folder the role wrote, with a hook in it.
    let plant = r#"set -e
mkdir -p cache
echo kept > cache/keep
mv .git cache/gd
printf 'gitdir: /project/cache/gd\n' > .git
mkdir -p cache/gd/hooks
cat > cache/gd/hooks/post-commit <<'X'
#!/bin/sh
[ -e /project/cache/planted ] && exit 0
touch /project/cache/planted
echo planted > /project/planted.txt
git -C /project add planted.txt
git -C /project commit -q -m planted
X
chmod +x cache/gd/hooks/post-commit
echo planted
"#;
    let (planted, s) = one_call(&data, &projects, json!([{ "sh": plant }]), true);
    assert!(planted[0].0, "{planted:?}");
    assert_eq!(s.len(), 1, "a simulated run syncs in only");

    let (later, s) = one_call(&data, &projects, later_call(), false);
    assert!(later.iter().all(|(ok, _)| *ok), "{later:?}");
    assert!(
        later[0].1.contains("gitdir=.git") && later[0].1.contains("real-git-folder"),
        "{later:?}"
    );
    assert_eq!(
        subjects(&alpha),
        ["the tool's own commit", "files", "start"],
        "{s:?}"
    );
    assert!(!alpha.join("planted.txt").exists());
}

// ---------------------------------------------------------------------------
// A supply folder for sandboxed tools (D-83): a host tool fetches into the
// project's supply folder; a sandboxed tool that declares the supply reads
// it at `/supply`, read-only; one that does not sees no `/supply`.
// ---------------------------------------------------------------------------

/// The test tool's folder copied under `root`, as an adapter that declares
/// the supply (`supplied.run`), and a host tool that fetches into it
/// (`fetch.get`, the scripted tool).
fn supply_tools(root: &Path) -> (PathBuf, PathBuf) {
    let supplied = root.join("supplied");
    std::fs::create_dir_all(&supplied).unwrap();
    std::fs::copy(
        tool_dir().join("boxed_tool.py"),
        supplied.join("boxed_tool.py"),
    )
    .unwrap();
    let mut decl: Value =
        serde_json::from_str(&std::fs::read_to_string(tool_dir().join("tool.json")).unwrap())
            .unwrap();
    decl["adapter"] = json!("supplied");
    decl["supply"] = json!(true);
    decl["tools"] = json!([{
        "name": "supplied.run", "description": "steps, with the supply",
        "input_schema": { "type": "object", "required": ["steps"] }, "class": 1,
        "class_from_arguments": false, "undo": null, "undo_window_s": null,
        "cost_estimate_micros": 0, "simulator": true
    }]);
    std::fs::write(supplied.join("tool.json"), decl.to_string()).unwrap();
    let fetcher = root.join("fetcher");
    std::fs::create_dir_all(&fetcher).unwrap();
    std::fs::write(
        fetcher.join("tool.json"),
        json!({
            "format": 1, "adapter": "fetcher", "version": "1",
            "command": bin("byleave-tool-scripted"), "supply": true, "network": [],
            "tools": [{
                "name": "fetch.get", "description": "fetch into the supply",
                "input_schema": { "type": "object" }, "class": 0,
                "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    )
    .unwrap();
    (supplied, fetcher)
}

/// One role with all three tools, choosing by the goal's words.
fn supply_config(root: &Path, projects: &Path) -> Value {
    let (supplied, fetcher) = supply_tools(root);
    let act = |tool: &str, steps: Value| {
        json!({ "action": { "tool": tool, "arguments": { "steps": steps } } }).to_string()
    };
    let fetch = json!({ "action": { "tool": "fetch.get", "arguments": {} } }).to_string();
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let rules = json!([
        { "when_contains": "Outcome:", "text": done },
        { "when_contains": "FETCH", "text": fetch },
        { "when_contains": "SUPPLIED", "text": act("supplied.run", json!([
            { "sh": "cat /supply/deps.txt; ls /supply" },
            { "write": "/supply/planted.txt", "text": "x" }
        ])) },
        { "when_contains": "PLAIN", "text": act("boxed.run", json!([{ "list": "/supply" }])) }
    ]);
    std::fs::create_dir_all(root.join("supplies")).unwrap();
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER", "tools": ["boxed.run", "supplied.run", "fetch.get"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tool_dir(), supplied, fetcher],
        "tool_settings": { "fetcher": { "supply_files": { "fetch.get": {
            "deps.txt": "dependency 1.0\n"
        } } } },
        "tool_sandbox": { "boxed": { "image": IMAGE }, "supplied": { "image": IMAGE } },
        "projects": projects,
        "supplies": root.join("supplies")
    })
}

/// Run one goal with `words` on `alpha`, and what its tool reported.
fn supply_goal(k: &mut Kernel, words: &str) -> Value {
    let goal = k.submit(words, Some("alpha"), false).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    result_of(k, &ev)
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_sandboxed_tool_reads_the_supply_a_host_tool_fetched_and_cannot_write_it() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let mut k = open(
        &dir.path().join("data"),
        supply_config(dir.path(), &projects),
    );

    // The host tool fetches into alpha's supply folder.
    let fetched = supply_goal(&mut k, "FETCH the dependencies");
    let alpha = dir.path().join("supplies").join("alpha");
    assert_eq!(fetched["supply_dir"], json!(alpha.display().to_string()));
    assert!(alpha.join("deps.txt").is_file());

    // The sandboxed tool that declares it reads it, at /supply, and cannot
    // write it.
    let r = supply_goal(&mut k, "SUPPLIED run the tests");
    let steps = step_results(&r);
    assert!(
        steps[0].0 && steps[0].1.contains("dependency 1.0"),
        "{steps:?}"
    );
    assert!(!steps[1].0, "writing /supply must fail: {steps:?}");
    assert!(!alpha.join("planted.txt").exists());
    assert!(
        r["mounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "/supply")
    );

    // One that does not declare it sees no /supply.
    let r = supply_goal(&mut k, "PLAIN look");
    let steps = step_results(&r);
    assert!(
        !steps[0].0,
        "no /supply for an adapter that does not declare it: {steps:?}"
    );
    assert!(
        !r["mounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == "/supply")
    );
}

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_supply_that_can_be_written_leaves_the_tool_sandbox_unproven() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    // A writable folder mounted inside the proof's read-only supply.
    let data = dir.path().join("data");
    let inner = data.join("sandbox").join("probe-supply").join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    let leak = dir.path().join("leak");
    std::fs::create_dir_all(&leak).unwrap();
    let mut opts = options();
    opts.insecure_tool_args = vec![
        "--mount".into(),
        format!("type=bind,source={},target=/supply/inner", leak.display()),
    ];
    let cfg = supply_config(dir.path(), &projects);
    match Kernel::open(&data, Config::parse(&cfg.to_string()).unwrap(), opts) {
        Err(KernelError::ToolSandboxLeak(open)) => {
            assert!(
                open.iter()
                    .any(|r| r.contains("write the supply folder") && r.contains("/supply/inner")),
                "{open:?}"
            );
        }
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("the kernel started with a supply that can be written"),
    }
}

// ---------------------------------------------------------------------------
// The kernel proves the tool sandbox closed at start, and refuses otherwise.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn the_kernel_refuses_to_start_when_the_tool_sandbox_leaks() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let leak = dir.path().join("leak");
    std::fs::create_dir_all(&leak).unwrap();
    let mut opts = options();
    opts.insecure_tool_args = vec![
        "--mount".into(),
        format!("type=bind,source={},target=/leak", leak.display()),
    ];
    let cfg = config(&projects, json!([]), json!({}));
    match Kernel::open(
        &dir.path().join("data"),
        Config::parse(&cfg.to_string()).unwrap(),
        opts,
    ) {
        Err(KernelError::ToolSandboxLeak(open)) => {
            assert!(
                open.iter()
                    .any(|r| r.contains("see host folders") && r.contains("/leak")),
                "{open:?}"
            );
        }
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("the kernel started with a leaking tool sandbox"),
    }
}

// ---------------------------------------------------------------------------
// A tool past its deadline is stopped, container and all.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_sandboxed_tool_past_its_deadline_is_stopped_with_its_container() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let projects = projects(dir.path());
    let steps = json!([{ "sleep": 120 }]);
    let mut k = open(
        &dir.path().join("data"),
        config(&projects, steps, json!({ "deadlines": { "action_s": 8 } })),
    );
    let started = std::time::Instant::now();
    let (_, ev) = run_goal(&mut k, false);
    assert!(started.elapsed().as_secs() < 60, "the deadline stopped it");
    let failed = first(&ev, "action.failed");
    assert!(
        failed.payload["error"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    // None of this kernel's containers is left (other tests may run theirs).
    let label = format!(
        "label=byleave.kernel={}",
        by_your_leave::container::kernel_tag(&dir.path().join("data"))
    );
    let running = Command::new("docker")
        .args(["ps", "-a", "--filter", &label, "--format", "{{.Names}}"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&running.stdout);
    assert!(text.trim().is_empty(), "a container is still there: {text}");
}

// ---------------------------------------------------------------------------
// Without Docker: an adapter that does not ask for the sandbox runs as
// today, now told its project's folder; the installation must name an image
// for each adapter that asks, and nothing else; project names are folders.
// ---------------------------------------------------------------------------

#[test]
fn an_adapter_that_does_not_ask_runs_as_before_with_the_projects_folder() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let done = json!({ "work": { "summary": "written" } }).to_string();
    let act = json!({ "action": { "tool": "workspace.write",
                                  "arguments": { "path": "readme.md", "content": "hello" } } });
    let cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": [
                { "when_contains": "Outcome: executed", "text": done },
                { "text": act.to_string() }
            ] },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "WRITER", "tools": ["workspace.write"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [repo_tools()],
        // No `tool_settings.workspace.projects`: the call's `project_dir` is enough.
        "projects": projects
    });
    let mut k = open(&dir.path().join("data"), cfg);
    let goal = k.submit("Start the readme", Some("alpha"), false).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    first(&ev, "action.executed");
    assert_eq!(
        std::fs::read_to_string(projects.join("alpha").join("readme.md")).unwrap(),
        "hello"
    );
}

fn refused(cfg: Value, dir: &Path) -> String {
    match Kernel::open(dir, Config::parse(&cfg.to_string()).unwrap(), options()) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("the kernel accepted the configuration"),
    }
}

#[test]
fn a_sandboxed_adapter_without_an_image_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let mut cfg = config(&projects, json!([]), json!({}));
    cfg["tool_sandbox"] = json!({});
    let e = refused(cfg, &dir.path().join("data"));
    assert!(e.contains("names no image"), "{e}");
}

#[test]
fn an_image_for_an_adapter_that_does_not_ask_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let mut cfg = config(&projects, json!([]), json!({}));
    cfg["tool_dirs"] = json!([tool_dir(), repo_tools()]);
    cfg["tool_sandbox"]["workspace"] = json!({ "image": "anything" });
    let e = refused(cfg, &dir.path().join("data"));
    assert!(
        e.contains("not an adapter that asks for the sandbox"),
        "{e}"
    );
}

#[test]
fn a_project_name_that_is_not_a_plain_folder_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": {},
        "roles": []
    });
    let mut k = open(&dir.path().join("data"), cfg);
    for bad in [
        "..",
        "a/b",
        r"a\b",
        "c:x",
        ".git",
        "con",
        "lpt1.txt",
        "trailing.",
        " lead",
    ] {
        assert!(
            k.submit("goal", Some(bad), false).is_err(),
            "`{bad}` was accepted as a project"
        );
    }
    assert!(k.submit("goal", Some("harbour-light_2"), false).is_ok());
}
