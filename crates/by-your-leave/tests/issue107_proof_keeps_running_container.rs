//! Regression test for issue #107: a tool sandbox proof removes a sandboxed
//! tool's container that is still running.
//!
//! Diagnosed: every proof of the tool sandbox after start removes every
//! container of this kernel, running ones included. A sandboxed action
//! running at that moment is killed and logged `action.failed` with
//! "adapter exited without a reply (EOF while parsing a value at line 1
//! column 0)". The proofs after start are a pack load that grants a
//! sandboxed tool, and the gate's re-proof when the proof is too old.
//!
//! Expected: a running sandboxed action runs to its end and is
//! `action.executed`, whatever proofs happen meanwhile. Actual today: the
//! proof kills it within seconds and it is `action.failed`.
//!
//! Each test starts one long call of the test tool (`boxed.look`, class 0,
//! no project), waits until its container is running, then makes a proof
//! happen while it runs, as the diagnosis's repro does. They need Docker
//! with Linux containers and are run on request:
//!
//!     cargo test -p by-your-leave --test issue107_proof_keeps_running_container -- --include-ignored
//!
//! They build the image of `tests/container/Dockerfile` the first time.
//! Windows only until the Linux agent sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::Elevation;
use by_your_leave::kernel::{Command as KernelCommand, Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

const IMAGE: &str = "byleave-test-boxed:1";

/// How long the long call sleeps in its container: well past the few
/// seconds a proof takes, so the proof happens while it runs.
const LONG_SLEEP_S: u64 = 30;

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

/// The test image, built once per run.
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

fn docker(args: &[&str]) -> String {
    let out = Command::new("docker").args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Removes, when the test ends however it ends, the containers and volumes
/// of this test's kernel, and nothing else: they carry its label.
struct Cleanup {
    filter: String,
}

impl Cleanup {
    /// Makes `data`, so that the tag names it as the kernel will.
    fn new(data: &Path) -> Self {
        std::fs::create_dir_all(data).unwrap();
        Cleanup {
            filter: format!(
                "label=byleave.kernel={}",
                by_your_leave::container::kernel_tag(data)
            ),
        }
    }

    /// The ids of this kernel's running containers whose command is the
    /// test tool's, not a probe's.
    fn running_tool_calls(&self) -> Vec<String> {
        docker(&[
            "ps",
            "--no-trunc",
            "--filter",
            &self.filter,
            "--filter",
            "status=running",
            "--format",
            "{{.ID}} {{.Command}}",
        ])
        .lines()
        .filter(|l| l.contains("boxed_tool.py"))
        .map(|l| l.split_whitespace().next().unwrap().to_owned())
        .collect()
    }

    /// Wait until the long call's container runs: the barrier that puts the
    /// proof inside the call.
    fn wait_for_the_call(&self) {
        let started = Instant::now();
        loop {
            if !self.running_tool_calls().is_empty() {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "the long call's container never ran"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let containers = docker(&["ps", "-aq", "--filter", &self.filter]);
        let ids: Vec<&str> = containers.split_whitespace().collect();
        if !ids.is_empty() {
            let mut args = vec!["rm", "-f"];
            args.extend(ids);
            docker(&args);
        }
        let volumes = docker(&["volume", "ls", "-q", "--filter", &self.filter]);
        let names: Vec<&str> = volumes.split_whitespace().collect();
        if !names.is_empty() {
            let mut args = vec!["volume", "rm", "-f"];
            args.extend(names);
            docker(&args);
        }
    }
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

/// Pack `boxed`, loaded at start from `root/packs`: one role that calls
/// `boxed.look` once per goal, sleeping `LONG_SLEEP_S` for a goal that says
/// LONG-CALL and 1 s for one that says SHORT-CALL, then finishes on any
/// outcome.
fn config(root: &Path) -> Value {
    let look = |sleep: u64| {
        json!({ "action": { "tool": "boxed.look",
                            "arguments": { "steps": [{ "sleep": sleep }] } } })
        .to_string()
    };
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": done },
        { "when_contains": "Outcome: failed", "text": done },
        { "when_contains": "Outcome: rejected", "text": done },
        { "when_contains": "LONG-CALL", "text": look(LONG_SLEEP_S) },
        { "when_contains": "SHORT-CALL", "text": look(1) },
        { "text": done }
    ]);
    let pack = json!({
        "format": 1, "name": "boxed", "version": "1.0.0",
        "description": "The boxed test pack.",
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER", "tools": ["boxed.look"],
                    "output_schema": { "type": "object" } }]
    });
    let file = root.join("packs").join("boxed").join("pack.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, pack.to_string()).unwrap();
    json!({
        "packs": ["boxed"],
        "pack_dirs": [root.join("packs")],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "tool_dirs": [tool_dir()],
        "tool_sandbox": { "boxed": { "image": IMAGE } }
    })
}

fn open(data: &Path, cfg: Value) -> Kernel {
    Kernel::open(data, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

/// Send `request` to the kernel serving on another thread, as the human
/// channel does, and wait for its answer.
fn ask(commands: &Sender<KernelCommand>, request: HumanRequest) -> Value {
    let (reply, answer) = std::sync::mpsc::channel();
    commands
        .send(KernelCommand::Human {
            request,
            reply,
            elevation: Elevation::No,
        })
        .unwrap();
    ok(answer.recv_timeout(Duration::from_secs(120)).unwrap())
}

/// Serve on another thread until the kernel is idle: every goal settled.
fn serve(k: Kernel) -> std::thread::JoinHandle<Kernel> {
    std::thread::spawn(move || {
        let mut k = k;
        k.serve(|_| true).unwrap();
        k
    })
}

fn position(events: &[Event], goal: GoalId, event_type: &str) -> usize {
    events
        .iter()
        .position(|e| e.event_type == event_type && e.goal.is_some_and(|g| g.goal_id == goal))
        .unwrap_or_else(|| panic!("no {event_type} for {goal:?}"))
}

/// Where the long call's action ended (`action.executed` or
/// `action.failed`), and the event.
fn outcome(events: &[Event], goal: GoalId) -> (usize, &Event) {
    events
        .iter()
        .enumerate()
        .find(|(_, e)| {
            (e.event_type == "action.executed" || e.event_type == "action.failed")
                && e.goal.is_some_and(|g| g.goal_id == goal)
        })
        .unwrap_or_else(|| panic!("the long call's action has no outcome"))
}

/// The tool sandbox was proven by `trigger` between `after` and `before`.
fn proven_between(events: &[Event], trigger: &str, after: usize, before: usize) -> bool {
    events[after..before].iter().any(|e| {
        e.event_type == "tool_sandbox.changed"
            && e.payload["state"] == "proven"
            && e.payload["trigger"] == trigger
    })
}

/// The test's assertion: the long call ran to its end.
fn assert_the_long_call_executed(events: &[Event], goal: GoalId) {
    let (_, end) = outcome(events, goal);
    assert_eq!(
        end.event_type, "action.executed",
        "#107: the running sandboxed call was killed by a proof: {}",
        end.payload["error"]
    );
}

// ---------------------------------------------------------------------------
// A pack load that proves the tool sandbox leaves a running call alone.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_pack_load_while_a_sandboxed_call_runs_lets_it_finish() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let cleanup = Cleanup::new(&data);
    let mut k = open(&data, config(dir.path()));
    let long = k.submit("LONG-CALL", None, false).unwrap();
    let commands = k.commands();
    let worker = serve(k);

    cleanup.wait_for_the_call();
    let loaded = ask(
        &commands,
        HumanRequest::LoadPack {
            name: "boxed".into(),
        },
    );
    assert_eq!(loaded["tool_sandbox"]["state"], "proven", "{loaded}");

    let k = worker.join().unwrap();
    let events = k.log().read_all().unwrap();
    let started = position(&events, long, "action.proposed");
    let (ended, _) = outcome(&events, long);
    assert!(
        proven_between(&events, "pack_load", started, ended),
        "the pack load's proof did not happen while the call ran"
    );
    assert_the_long_call_executed(&events, long);
}

// ---------------------------------------------------------------------------
// The gate's re-proof of a proof too old, for another goal's call, leaves a
// running call alone.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs Docker with Linux containers"]
fn a_gate_re_proof_while_a_sandboxed_call_runs_lets_it_finish() {
    image();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let cleanup = Cleanup::new(&data);
    let mut k = open(&data, config(dir.path()));
    // Every sandboxed call's gate finds the proof too old and proves again.
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "tool_sandbox.max_age_seconds".into(),
        value: json!(0),
        pack: None,
        global: true,
    }));
    let long = k.submit("LONG-CALL", None, false).unwrap();
    let commands = k.commands();
    let worker = serve(k);

    cleanup.wait_for_the_call();
    let submitted = ask(
        &commands,
        HumanRequest::SubmitGoal {
            description: "SHORT-CALL".into(),
            project: None,
            simulate: false,
            pack: None,
        },
    );

    let k = worker.join().unwrap();
    let events = k.log().read_all().unwrap();
    let short = events
        .iter()
        .find(|e| e.event_type == "goal.submitted" && e.payload.to_string().contains("SHORT-CALL"))
        .and_then(|e| e.goal)
        .unwrap_or_else(|| panic!("no short goal: {submitted}"))
        .goal_id;
    let short_proposed = position(&events, short, "action.proposed");
    let (ended, _) = outcome(&events, long);
    assert!(
        short_proposed < ended && proven_between(&events, "action", short_proposed, ended),
        "the short call's gate did not prove while the long call ran"
    );
    assert_the_long_call_executed(&events, long);
}
