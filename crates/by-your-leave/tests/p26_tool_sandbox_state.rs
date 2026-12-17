//! P-26 (hardening track, step 2): the tool sandbox as a state, `unproven`,
//! `proven`, `unavailable` or `unsafe`, with the sandboxed action as the
//! binding gate. A scripted engine stands in for Docker
//! (`byleave-engine-scripted`), so these run with the rest of the suite;
//! `k1_sandboxed_tools` covers the real engine. Windows only until the Linux
//! agent sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelError, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, StatusView};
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
            "by-your-leave-tool-scripted",
        ] {
            cmd.args(["-p", p]);
        }
        // The scripted engine is built only on request.
        cmd.args(["--features", "by-your-leave-tool-scripted/scripted-engine"]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// A scripted engine of its own in `root/engine`, starting in `state`.
struct Engine {
    dir: PathBuf,
}

impl Engine {
    fn new(root: &Path, state: Value) -> Self {
        let dir = root.join("engine");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(bin("byleave-engine-scripted"), dir.join("docker.exe")).unwrap();
        let e = Engine { dir };
        e.set(state);
        e
    }

    fn program(&self) -> PathBuf {
        self.dir.join("docker.exe")
    }

    fn set(&self, state: Value) {
        std::fs::write(self.dir.join("engine.json"), state.to_string()).unwrap();
    }

    /// The calls made to it so far: each one's arguments.
    fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.join("engine.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// How many calls began with `command`.
    fn count(&self, command: &str) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.first().is_some_and(|f| f == command))
            .count()
    }

    /// How many times the probe ran: one per proof that reached it.
    fn probes(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c[0] == "run" && c.iter().any(|a| a.contains("/sys/class/net")))
            .count()
    }
}

fn up() -> Value {
    json!({ "up": true, "id": "E1", "version": "29.1.2", "kernel": "6.6" })
}

fn down() -> Value {
    json!({ "up": false })
}

fn options(engine: &Engine) -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: Some(engine.program()),
    }
}

fn tool_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container/tool")
}

/// One role that proposes `boxed.run` once per goal (class 1, so policy
/// approves it), then finishes on any outcome. `grant`: whether the role is
/// granted the tool at all.
fn config(grant: bool) -> Value {
    let act = json!({ "action": { "tool": "boxed.run", "arguments": { "steps": [] } } });
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": done },
        { "when_contains": "Outcome: failed", "text": done },
        { "when_contains": "Outcome: rejected", "text": done },
        { "text": if grant { act.to_string() } else { done.clone() } }
    ]);
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER",
                    "tools": if grant { json!(["boxed.run"]) } else { json!([]) },
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tool_dir()],
        "tool_sandbox": { "boxed": { "image": IMAGE } }
    })
}

fn try_open(dir: &Path, cfg: &Value, engine: &Engine) -> Result<Kernel, KernelError> {
    Kernel::open(
        &dir.join("data"),
        Config::parse(&cfg.to_string()).unwrap(),
        options(engine),
    )
}

fn open(dir: &Path, cfg: &Value, engine: &Engine) -> Kernel {
    try_open(dir, cfg, engine).unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn status(k: &mut Kernel) -> StatusView {
    serde_json::from_value(ok(k.handle_human(HumanRequest::Status))).unwrap()
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], t: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.event_type == t).collect()
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

/// The states the tool sandbox was set to, with what set each.
fn changes(k: &Kernel) -> Vec<(String, String)> {
    of_type(&events(k), "tool_sandbox.changed")
        .iter()
        .map(|e| {
            (
                e.payload["state"].as_str().unwrap().to_owned(),
                e.payload["trigger"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn run_goal(k: &mut Kernel) -> (GoalId, Vec<Event>) {
    let goal = k.submit("Do the steps", None, false).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    (goal, ev)
}

/// The sandbox hold a goal is waiting on.
fn hold_of(events: &[Event]) -> &Event {
    let holds: Vec<&Event> = events
        .iter()
        .filter(|e| e.event_type == "escalation.raised" && e.payload.get("sandbox").is_some())
        .collect();
    holds.last().copied().unwrap_or_else(|| {
        let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
        panic!("no sandbox hold in {types:?}")
    })
}

fn answer(k: &mut Kernel, hold: &Event, a: &str) {
    ok(k.handle_human(HumanRequest::Answer {
        escalation: hold.id.to_string(),
        answer: a.into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
}

// ---------------------------------------------------------------------------
// The check runs only for a loaded pack that grants a sandboxed tool.
// ---------------------------------------------------------------------------

#[test]
fn a_sandboxed_adapter_only_registered_never_calls_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(false), &engine);
    assert!(engine.calls().is_empty(), "{:?}", engine.calls());
    assert!(changes(&k).is_empty());
    let s = status(&mut k)
        .tool_sandbox
        .expect("a sandboxed adapter is registered");
    assert_eq!(s.state, "unproven");
    // Goals that need no sandbox run.
    let (_, ev) = run_goal(&mut k);
    assert_eq!(of_type(&ev, "work.produced").len(), 1);
    assert!(engine.calls().is_empty());
}

#[test]
fn without_a_sandboxed_adapter_status_shows_no_tool_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut cfg = config(false);
    cfg.as_object_mut().unwrap().remove("tool_dirs");
    cfg.as_object_mut().unwrap().remove("tool_sandbox");
    let mut k = open(dir.path(), &cfg, &engine);
    assert!(status(&mut k).tool_sandbox.is_none());
}

// ---------------------------------------------------------------------------
// At start: a missing engine does not stop the kernel; an open route does.
// ---------------------------------------------------------------------------

#[test]
fn without_an_engine_the_kernel_starts_and_shows_the_sandbox_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &config(true), &engine);
    assert_eq!(changes(&k), [("unavailable".into(), "start".into())]);
    let s = status(&mut k).tool_sandbox.unwrap();
    assert_eq!(s.state, "unavailable");
    assert!(
        s.reason
            .as_deref()
            .unwrap_or_default()
            .contains("not running"),
        "{s:?}"
    );
}

#[test]
fn a_missing_image_makes_the_sandbox_unavailable_not_the_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = up();
    state["missing"] = json!([IMAGE]);
    let engine = Engine::new(dir.path(), state);
    let mut k = open(dir.path(), &config(true), &engine);
    let s = status(&mut k).tool_sandbox.unwrap();
    assert_eq!(s.state, "unavailable");
    assert!(s.reason.unwrap().contains("is not on this machine"));
}

#[test]
fn an_open_route_at_start_still_refuses_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = up();
    state["open"] = json!(["mounts"]);
    let engine = Engine::new(dir.path(), state);
    match try_open(dir.path(), &config(true), &engine) {
        Err(KernelError::ToolSandboxLeak(open)) => {
            assert!(
                open.iter().any(|r| r.contains("see host folders")),
                "{open:?}"
            );
        }
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("the kernel started with an open route"),
    }
}

// ---------------------------------------------------------------------------
// While unavailable, a sandboxed action is held: retry or stop.
// ---------------------------------------------------------------------------

#[test]
fn a_held_action_runs_on_retry_once_the_engine_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &config(true), &engine);
    let (goal, ev) = run_goal(&mut k);
    assert!(of_type(&ev, "action.approved").len() == 1);
    assert!(of_type(&ev, "action.executed").is_empty());
    let hold = hold_of(&ev).clone();
    assert_eq!(hold.payload["options"], json!(["retry", "stop"]));
    let pending = status(&mut k).escalations;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "tool_sandbox");

    engine.set(up());
    answer(&mut k, &hold, "retry");
    let ev = goal_events(&k, goal);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(
        changes(&k).last().unwrap(),
        &("proven".to_owned(), "retry".to_owned())
    );
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
}

#[test]
fn a_retry_while_the_engine_is_still_missing_holds_the_action_again() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &config(true), &engine);
    let (goal, ev) = run_goal(&mut k);
    let first = hold_of(&ev).clone();
    answer(&mut k, &first, "retry");
    let ev = goal_events(&k, goal);
    let second = hold_of(&ev).clone();
    assert_ne!(second.id, first.id, "held again, by a new question");
    assert!(of_type(&ev, "action.executed").is_empty());
    assert!(of_type(&ev, "action.rejected").is_empty());
    assert_eq!(
        changes(&k).last().unwrap(),
        &("unavailable".to_owned(), "retry".to_owned())
    );
}

#[test]
fn stop_rejects_the_held_action_and_the_role_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &config(true), &engine);
    let (goal, ev) = run_goal(&mut k);
    let hold = hold_of(&ev).clone();
    answer(&mut k, &hold, "stop");
    let ev = goal_events(&k, goal);
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].payload["by"], "human");
    // The role was told, and finished.
    assert_eq!(of_type(&ev, "work.produced").len(), 1);
    assert!(of_type(&ev, "action.executed").is_empty());
}

#[test]
fn a_held_action_is_not_held_twice_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &config(true), &engine);
    let (goal, _) = run_goal(&mut k);
    drop(k);
    let mut k = open(dir.path(), &config(true), &engine);
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let holds = ev
        .iter()
        .filter(|e| e.event_type == "escalation.raised" && e.payload.get("sandbox").is_some())
        .count();
    assert_eq!(holds, 1);
    // Back up, the waiting answer still runs it.
    engine.set(up());
    let hold = hold_of(&ev).clone();
    answer(&mut k, &hold, "retry");
    assert_eq!(of_type(&goal_events(&k, goal), "action.executed").len(), 1);
}

// ---------------------------------------------------------------------------
// While proven: the identity check before each action, and the maximum age.
// ---------------------------------------------------------------------------

#[test]
fn an_unchanged_engine_runs_each_action_without_a_new_proof() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    assert_eq!(engine.probes(), 1);
    for _ in 0..2 {
        let (_, ev) = run_goal(&mut k);
        assert_eq!(of_type(&ev, "action.executed").len(), 1);
    }
    assert_eq!(engine.probes(), 1, "proven once, at start");
    assert_eq!(changes(&k), [("proven".into(), "start".into())]);
    // `docker info` before each action, and once in the proof.
    assert_eq!(engine.count("info"), 3);
}

#[test]
fn a_change_of_engine_identity_proves_the_sandbox_again() {
    for change in ["id", "version", "kernel"] {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(dir.path(), up());
        let mut k = open(dir.path(), &config(true), &engine);
        let mut state = up();
        state[change] = json!("changed");
        engine.set(state);
        let (_, ev) = run_goal(&mut k);
        assert_eq!(of_type(&ev, "action.executed").len(), 1, "{change}");
        assert_eq!(
            changes(&k),
            [
                ("proven".into(), "start".into()),
                ("unproven".into(), "engine_changed".into()),
                ("proven".into(), "action".into()),
            ],
            "{change}"
        );
        assert_eq!(engine.probes(), 2);
    }
}

#[test]
fn a_failed_identity_read_makes_the_sandbox_unavailable_and_holds_the_action() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    engine.set(down());
    let (_, ev) = run_goal(&mut k);
    hold_of(&ev);
    assert!(of_type(&ev, "action.executed").is_empty());
    assert_eq!(
        changes(&k)[1..],
        [
            ("unavailable".to_owned(), "engine_failed".to_owned()),
            ("unavailable".to_owned(), "action".to_owned()),
        ]
    );
}

#[test]
fn a_proof_older_than_the_maximum_age_is_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    // Set for the whole installation only.
    let set = |global: bool| HumanRequest::SetPolicy {
        key: "tool_sandbox.max_age_seconds".into(),
        value: json!(0),
        pack: None,
        global,
    };
    assert!(matches!(
        k.handle_human(set(false)),
        HumanResponse::Error { .. }
    ));
    ok(k.handle_human(set(true)));
    // The age is measured between event timestamps: the proof's and the
    // newest event's, here at least a few milliseconds later.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let (_, ev) = run_goal(&mut k);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(
        changes(&k),
        [
            ("proven".into(), "start".into()),
            ("unproven".into(), "age".into()),
            ("proven".into(), "action".into()),
        ]
    );
    assert_eq!(engine.probes(), 2);
}

#[test]
fn the_maximum_age_is_an_hour_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    std::thread::sleep(std::time::Duration::from_millis(20));
    run_goal(&mut k);
    assert_eq!(engine.probes(), 1);
}

// ---------------------------------------------------------------------------
// An engine failure during an action; an open route found later.
// ---------------------------------------------------------------------------

#[test]
fn an_engine_failure_during_an_action_makes_the_sandbox_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    let mut state = up();
    state["die_on_run"] = json!(true);
    engine.set(state);
    let (_, ev) = run_goal(&mut k);
    assert_eq!(of_type(&ev, "action.failed").len(), 1);
    assert_eq!(
        changes(&k).last().unwrap(),
        &("unavailable".to_owned(), "engine_failed".to_owned())
    );
    // The next sandboxed action is held, not run.
    let (_, ev) = run_goal(&mut k);
    hold_of(&ev);
}

#[test]
fn an_open_route_found_later_rejects_every_sandboxed_action_until_a_restart_passes() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    // A new engine, with a route open: found by the proof the change brings.
    let mut leaking = up();
    leaking["id"] = json!("E2");
    leaking["open"] = json!(["net"]);
    engine.set(leaking.clone());
    let (_, ev) = run_goal(&mut k);
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].payload["by"], "policy");
    assert!(of_type(&ev, "action.executed").is_empty());
    assert_eq!(
        changes(&k).last().unwrap(),
        &("unsafe".to_owned(), "action".to_owned())
    );
    let s = status(&mut k).tool_sandbox.unwrap();
    assert_eq!(s.state, "unsafe");
    // Closed again, it stays unsafe: nothing is proven, every sandboxed
    // action is rejected with no hold.
    let mut closed = up();
    closed["id"] = json!("E2");
    engine.set(closed.clone());
    let probes = engine.probes();
    let (_, ev) = run_goal(&mut k);
    assert_eq!(of_type(&ev, "action.rejected").len(), 1);
    assert!(ev.iter().all(|e| e.payload.get("sandbox").is_none()));
    assert_eq!(engine.probes(), probes);
    // A restart whose proof passes clears it.
    drop(k);
    let mut k = open(dir.path(), &config(true), &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
    let (_, ev) = run_goal(&mut k);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    // And a restart whose proof finds it open again refuses to start.
    drop(k);
    engine.set(leaking);
    assert!(matches!(
        try_open(dir.path(), &config(true), &engine),
        Err(KernelError::ToolSandboxLeak(_))
    ));
}

// ---------------------------------------------------------------------------
// Pack load proves the sandbox when the pack grants a sandboxed tool, always
// succeeds, and reports the state.
// ---------------------------------------------------------------------------

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Packs `plain` (no sandboxed tool) and `boxed` (granted `boxed.run`) in
/// `root/packs`, and a configuration loading `plain` only.
fn two_packs(root: &Path) -> Value {
    for (name, tools) in [("plain", json!([])), ("boxed", json!(["boxed.run"]))] {
        let pack = json!({
            "format": 1, "name": name, "version": "1.0.0",
            "description": format!("The {name} test pack."),
            "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                        "instructions": "DOER", "tools": tools,
                        "output_schema": { "type": "object" } }]
        });
        write(
            &root.join("packs").join(name).join("pack.json"),
            &pack.to_string(),
        );
    }
    let mut cfg = config(true);
    let obj = cfg.as_object_mut().unwrap();
    obj.remove("pack");
    obj.remove("roles");
    obj.insert("packs".into(), json!(["plain"]));
    obj.insert("pack_dirs".into(), json!([root.join("packs")]));
    cfg
}

#[test]
fn loading_a_pack_that_grants_a_sandboxed_tool_proves_it_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &two_packs(dir.path()), &engine);
    assert!(engine.calls().is_empty(), "no loaded pack grants it");
    let r = ok(k.handle_human(HumanRequest::LoadPack {
        name: "boxed".into(),
    }));
    assert_eq!(r["tool_sandbox"]["state"], "proven");
    assert_eq!(changes(&k), [("proven".into(), "pack_load".into())]);
    assert_eq!(engine.probes(), 1);
}

#[test]
fn loading_a_pack_succeeds_without_an_engine_and_reports_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &two_packs(dir.path()), &engine);
    let r = ok(k.handle_human(HumanRequest::LoadPack {
        name: "boxed".into(),
    }));
    assert_eq!(r["tool_sandbox"]["state"], "unavailable");
    assert!(
        r["tool_sandbox"]["reason"]
            .as_str()
            .unwrap()
            .contains("not running")
    );
    let packs = ok(k.handle_human(HumanRequest::Packs));
    assert!(packs.to_string().contains("\"boxed\""), "{packs}");
}

#[test]
fn loading_a_pack_with_no_sandboxed_tool_calls_no_engine() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &two_packs(dir.path()), &engine);
    let r = ok(k.handle_human(HumanRequest::LoadPack {
        name: "plain".into(),
    }));
    assert!(r["tool_sandbox"].is_null());
    assert!(engine.calls().is_empty());
}

// ---------------------------------------------------------------------------
// A tool that classifies its own calls in the sandbox is held before it is
// classified, and classified only once a retry proves the sandbox.
// ---------------------------------------------------------------------------

/// `config(true)` with `boxed.run` declared to classify its own calls.
fn self_classifying(root: &Path) -> Value {
    let dir = root.join("tool");
    let mut decl: Value =
        serde_json::from_str(&std::fs::read_to_string(tool_dir().join("tool.json")).unwrap())
            .unwrap();
    decl["tools"][0]["class_from_arguments"] = json!(true);
    write(&dir.join("tool.json"), &decl.to_string());
    let mut cfg = config(true);
    cfg["tool_dirs"] = json!([dir]);
    cfg
}

#[test]
fn a_self_classifying_tool_is_held_before_classification_without_an_engine() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let cfg = self_classifying(dir.path());
    let mut k = open(dir.path(), &cfg, &engine);
    let (goal, ev) = run_goal(&mut k);
    let hold = hold_of(&ev).clone();
    assert_eq!(
        hold.caused_by,
        Some(first_of(&ev, "action.proposed").id),
        "held on the proposal"
    );
    assert!(
        hold.payload["question"]
            .as_str()
            .unwrap()
            .contains("before it is classified")
    );
    // Not rated up and escalated: not classified at all yet.
    for t in ["action.classified", "action.escalated", "action.approved"] {
        assert!(of_type(&ev, t).is_empty(), "{t}");
    }
    // A restart does not classify it or hold it again.
    drop(k);
    let mut k = open(dir.path(), &cfg, &engine);
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    assert!(of_type(&ev, "action.classified").is_empty());
    assert_eq!(
        ev.iter()
            .filter(|e| e.payload.get("sandbox").is_some())
            .count(),
        1
    );
    // Back up: retry proves it, the tool classifies, and the action runs.
    engine.set(up());
    answer(&mut k, &hold, "retry");
    let ev = goal_events(&k, goal);
    let classified = of_type(&ev, "action.classified");
    assert_eq!(classified.len(), 1);
    assert_eq!(classified[0].payload["class"], 1);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    let classify_runs = engine
        .calls()
        .iter()
        .filter(|c| c[0] == "run" && !c.iter().any(|a| a.contains("/sys/class/net")))
        .count();
    assert_eq!(classify_runs, 2, "one classify call, one execute call");
}

#[test]
fn a_self_classifying_tool_held_again_when_the_retry_finds_no_engine() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), down());
    let mut k = open(dir.path(), &self_classifying(dir.path()), &engine);
    let (goal, ev) = run_goal(&mut k);
    let first = hold_of(&ev).clone();
    answer(&mut k, &first, "retry");
    let ev = goal_events(&k, goal);
    assert_ne!(hold_of(&ev).id, first.id);
    assert!(of_type(&ev, "action.classified").is_empty());
    // Stop rejects it, unclassified, and the role is told.
    let second = hold_of(&ev).clone();
    answer(&mut k, &second, "stop");
    let ev = goal_events(&k, goal);
    assert_eq!(of_type(&ev, "action.rejected").len(), 1);
    assert!(of_type(&ev, "action.classified").is_empty());
    assert_eq!(of_type(&ev, "work.produced").len(), 1);
}

#[test]
fn a_self_classifying_tool_on_an_unsafe_sandbox_is_rejected_unclassified() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &self_classifying(dir.path()), &engine);
    let mut leaking = up();
    leaking["id"] = json!("E2");
    leaking["open"] = json!(["net"]);
    engine.set(leaking);
    let (_, ev) = run_goal(&mut k);
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].payload["by"], "policy");
    assert!(of_type(&ev, "action.classified").is_empty());
}

fn first_of<'a>(events: &'a [Event], t: &str) -> &'a Event {
    events.iter().find(|e| e.event_type == t).unwrap()
}

// ---------------------------------------------------------------------------
// An undo through a sandboxed tool, refused while the sandbox is not proven,
// says how long its window has left (P-31: the window does not wait).
// ---------------------------------------------------------------------------

/// `config(true)` with `boxed.run`'s undo window set to `window`.
fn with_undo_window(root: &Path, window: Value) -> Value {
    let dir = root.join("tool");
    let mut decl: Value =
        serde_json::from_str(&std::fs::read_to_string(tool_dir().join("tool.json")).unwrap())
            .unwrap();
    decl["tools"][0]["undo_window_s"] = window;
    write(&dir.join("tool.json"), &decl.to_string());
    let mut cfg = config(true);
    cfg["tool_dirs"] = json!([dir]);
    cfg
}

fn refused_undo(window: Value) -> String {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &with_undo_window(dir.path(), window), &engine);
    let (_, ev) = run_goal(&mut k);
    let proposed = first_of(&ev, "action.proposed").id;
    engine.set(down());
    match k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    }) {
        HumanResponse::Error { message } => message,
        other => panic!("the undo was not refused: {other:?}"),
    }
}

#[test]
fn a_refused_undo_says_how_long_its_window_has_left() {
    let message = refused_undo(json!(3600));
    assert!(
        message.contains("the tool sandbox is unavailable"),
        "{message}"
    );
    // Just under an hour left, and the time it closes.
    assert!(message.contains("closes in 59 min"), "{message}");
    assert!(
        message.contains("does not wait for the sandbox"),
        "{message}"
    );
    assert!(message.contains('Z'), "{message}");
}

#[test]
fn a_refused_undo_without_a_window_says_it_can_be_undone_later() {
    let message = refused_undo(Value::Null);
    assert!(message.contains("no undo window"), "{message}");
}

// ---------------------------------------------------------------------------
// #107: a proof removes containers an earlier run left only until a proof
// has succeeded in this run. After that a container of this kernel may be a
// call still running, and a later proof must leave it alone.
// ---------------------------------------------------------------------------

impl Engine {
    /// How many times a proof looked for containers an earlier run left.
    fn sweeps(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c[0] == "ps" && c.iter().any(|a| a.starts_with("label=byleave.kernel=")))
            .count()
    }
}

#[test]
fn a_proof_after_a_proven_one_removes_no_container() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(true), &engine);
    assert_eq!(
        engine.sweeps(),
        1,
        "the start's proof clears what an earlier run left"
    );
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "tool_sandbox.max_age_seconds".into(),
        value: json!(0),
        pack: None,
        global: true,
    }));
    std::thread::sleep(std::time::Duration::from_millis(20));
    run_goal(&mut k);
    assert_eq!(
        engine.probes(),
        2,
        "the call's gate proved the sandbox again"
    );
    assert_eq!(engine.sweeps(), 1, "{:?}", engine.calls());
    assert_eq!(engine.count("rm"), 0, "{:?}", engine.calls());
}

#[test]
fn the_first_proof_is_a_pack_load_when_none_ran_at_start_and_it_clears_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &two_packs(dir.path()), &engine);
    let load = |k: &mut Kernel| {
        ok(k.handle_human(HumanRequest::LoadPack {
            name: "boxed".into(),
        }))
    };
    assert_eq!(load(&mut k)["tool_sandbox"]["state"], "proven");
    assert_eq!(engine.sweeps(), 1, "the run's first proof clears leftovers");
    load(&mut k);
    assert_eq!(engine.probes(), 2);
    assert_eq!(engine.sweeps(), 1, "{:?}", engine.calls());
}

#[test]
fn proofs_clear_leftovers_until_one_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    // At start the image is missing: nothing is proven, so no call of this
    // run can be running yet, and the next proof still clears leftovers.
    let mut stopped = up();
    stopped["missing"] = json!([IMAGE]);
    engine.set(stopped);
    let mut k = open(dir.path(), &config(true), &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "unavailable");
    let first = engine.sweeps();
    engine.set(up());
    run_goal(&mut k);
    assert_eq!(
        engine.sweeps(),
        first + 1,
        "a proof before any success clears again"
    );
}
