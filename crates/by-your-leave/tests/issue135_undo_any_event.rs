//! Functional tests for issue #135 (D-120, P-33): `byleave undo` takes the
//! id of an action's `action.approved` or `action.executed` event as well as
//! its `action.proposed` one, resolved to the same action, both in the undo
//! and in the subject of the statement a device signs for it.
//!
//! Written from the brief alone, before the build. `byleave undo` runs as
//! the real program against a running kernel; the rules and the prepare
//! path drive the kernel in process through `handle_human` and
//! `handle_human_from`, the entries the human channel uses. Scripted models
//! and tools throughout; a scripted engine stands in for Docker in the one
//! sandboxed case, as in `p26_tool_sandbox_state`. A device's key is a
//! software key from `tests/keys`, as in `chat_b_exit_criteria`. Windows
//! only until the Linux sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test issue135_undo_any_event`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, EventId, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
        // The scripted engine, for the sandboxed case, is built only on
        // request.
        cmd.args(["--features", "by-your-leave-tool-scripted/scripted-engine"]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn options(container_engine: Option<PathBuf>) -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine,
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": {} } }).to_string()
}

// ---------------------------------------------------------------------------
// The fixture: one role, and scripted tools that put an action in each state
// an undo rule looks at. A goal's description names the tool its action
// uses.
// ---------------------------------------------------------------------------

/// Class 1, undoable at any time (no window), with a simulator.
const UNDOABLE: &str = "DO-UNDOABLE";
/// Class 1, undoable for one second.
const WINDOWED: &str = "DO-WINDOWED";
/// Class 1, declares no undo.
const FIXED: &str = "DO-FIXED";
/// Class 1, undoable, but its execution fails: approved, never executed.
const BROKEN: &str = "DO-BROKEN";
/// Class 2, undoable: escalates at the default threshold, so a human
/// approves it.
const ESCALATING: &str = "DO-ESCALATING";

fn tool_decl(name: &str, class: u8, undo: bool, window: Option<u64>) -> Value {
    json!({
        "name": name,
        "description": "a scripted test tool",
        "input_schema": { "type": "object" },
        "class": class,
        "class_from_arguments": false,
        "undo": if undo { json!("takes it back") } else { Value::Null },
        "undo_window_s": window,
        "cost_estimate_micros": 0,
        "simulator": true
    })
}

/// The configuration, with its scripted tools declared under `root/tools`.
fn config(root: &Path) -> Value {
    let tools = root.join("tools");
    write_file(
        &tools.join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [
                tool_decl("t.undoable", 1, true, None),
                tool_decl("t.windowed", 1, true, Some(1)),
                tool_decl("t.fixed", 1, false, None),
                tool_decl("t.broken", 1, true, None),
                tool_decl("t.escalating", 2, true, None),
            ]
        })
        .to_string(),
    );
    let rules = json!([
        { "when_contains": "Outcome:", "text": work(json!({ "summary": "done" })) },
        { "when_contains": UNDOABLE, "text": act("t.undoable") },
        { "when_contains": WINDOWED, "text": act("t.windowed") },
        { "when_contains": FIXED, "text": act("t.fixed") },
        { "when_contains": BROKEN, "text": act("t.broken") },
        { "when_contains": ESCALATING, "text": act("t.escalating") }
    ]);
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{
            "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
            "instructions": "DOER",
            "output_schema": { "type": "object" },
            "tools": ["t.undoable", "t.windowed", "t.fixed", "t.broken", "t.escalating"]
        }],
        "tool_dirs": [tools],
        "tool_settings": { "scripted": { "fail": { "t.broken": "simulated failure" } } }
    })
}

fn open(root: &Path) -> Kernel {
    Kernel::open(
        &root.join("data"),
        Config::parse(&config(root).to_string()).unwrap(),
        options(None),
    )
    .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn id_of(events: &[Event], event_type: &str) -> EventId {
    events
        .iter()
        .find(|e| e.event_type == event_type)
        .unwrap_or_else(|| {
            let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
            panic!("no {event_type} in {types:?}")
        })
        .id
}

fn undone_events(k: &Kernel) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.event_type == "action.undone")
        .collect()
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

fn undo(k: &mut Kernel, id: impl ToString) -> HumanResponse {
    k.handle_human(HumanRequest::Undo {
        action: id.to_string(),
    })
}

/// One action's events, by the ids a person could pick from the log.
struct Action {
    goal: GoalId,
    proposed: EventId,
    approved: EventId,
    executed: Option<EventId>,
}

/// Run a goal whose description holds `marker` until the kernel is idle,
/// and return its action.
fn run_action(k: &mut Kernel, marker: &str, simulate: bool) -> Action {
    let goal = k.submit(&format!("Act: {marker}"), None, simulate).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    Action {
        goal,
        proposed: id_of(&ev, "action.proposed"),
        approved: id_of(&ev, "action.approved"),
        executed: ev
            .iter()
            .find(|e| e.event_type == "action.executed")
            .map(|e| e.id),
    }
}

/// Run the class 2 action, approved by the human, to its execution.
fn run_escalated_action(k: &mut Kernel) -> (Action, EventId) {
    let goal = k
        .submit(&format!("Act: {ESCALATING}"), None, false)
        .unwrap();
    k.run_until_idle().unwrap();
    // The event a human answers for an action is its `action.escalated`.
    let escalated = id_of(&goal_events(k, goal), "action.escalated");
    ok(k.handle_human(HumanRequest::Answer {
        escalation: escalated.to_string(),
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    let action = Action {
        goal,
        proposed: id_of(&ev, "action.proposed"),
        approved: id_of(&ev, "action.approved"),
        executed: Some(id_of(&ev, "action.executed")),
    };
    (action, escalated)
}

/// Exactly one `action.undone` in the log, and it is `action`'s.
fn assert_undone_once(k: &Kernel, action: &Action) {
    let undone = undone_events(k);
    assert_eq!(
        undone.len(),
        1,
        "expected exactly one action.undone, got {}",
        undone.len()
    );
    assert_eq!(
        undone[0].payload["action_event_id"],
        action.proposed.to_string(),
        "the undo is not for that action: {}",
        undone[0].payload
    );
    assert_eq!(
        undone[0].goal.map(|g| g.goal_id),
        Some(action.goal),
        "the undo is not in that action's goal"
    );
}

/// The rule the action is in refuses its undo by its `action.proposed` id
/// (which `expect` checks the fixture reached); given its approved or
/// executed id, the same refusal, word for word, and nothing undone.
fn assert_refused_alike(k: &mut Kernel, action: &Action, expect: &str) {
    let by_proposed = refused(undo(k, action.proposed));
    assert!(
        by_proposed.contains(expect),
        "the fixture did not reach the rule `{expect}`: {by_proposed}"
    );
    let mut others = vec![("action.approved", action.approved)];
    if let Some(executed) = action.executed {
        others.push(("action.executed", executed));
    }
    for (kind, id) in others {
        let response = undo(k, id);
        assert!(
            matches!(&response, HumanResponse::Error { message } if *message == by_proposed),
            "given its {kind} id, the undo should be refused exactly as by its \
             action.proposed id ({by_proposed:?}), got {response:?}"
        );
    }
    assert!(undone_events(k).is_empty(), "an undo was logged");
}

// ---------------------------------------------------------------------------
// Done when: `byleave undo`, the real program, against a running kernel.
// ---------------------------------------------------------------------------

/// A process this test started, stopped when the test ends however it
/// ends. The kernel's agents run in a job that closes with it.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_kernel(data: &Path, cfg: &Path) -> Killed {
    let kernel = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(data)
        .arg("--config")
        .arg(cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let kernel = Killed(kernel);
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    match human::request(data, request).unwrap() {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    }
}

fn goal_events_of(data: &Path, goal: &str) -> Vec<Value> {
    ask(data, HumanRequest::GoalEvents { goal: goal.into() })
        .as_array()
        .unwrap()
        .clone()
}

fn first_id(events: &[Value], event_type: &str) -> Option<String> {
    events
        .iter()
        .find(|e| e["event_type"] == event_type)
        .map(|e| e["id"].as_str().unwrap().to_owned())
}

/// A running kernel with one goal whose undoable action has executed and
/// whose role has handed in its work. Returns the kernel, the data folder,
/// the goal and its events.
fn running_kernel_with_an_executed_action(root: &Path) -> (Killed, PathBuf, String, Vec<Value>) {
    let cfg = root.join("byleave.json");
    write_file(&cfg, &config(root).to_string());
    let data = root.join("data");
    let kernel = start_kernel(&data, &cfg);
    let goal = ask(
        &data,
        HumanRequest::SubmitGoal {
            description: format!("Act: {UNDOABLE}"),
            project: None,
            simulate: false,
            pack: None,
        },
    )["goal"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = Instant::now();
    loop {
        let ev = goal_events_of(&data, &goal);
        if first_id(&ev, "action.executed").is_some() && first_id(&ev, "work.produced").is_some() {
            return (kernel, data, goal, ev);
        }
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the action did not execute: {:?}",
            ev.iter().map(|e| &e["event_type"]).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn byleave_undo(data: &Path, id: &str) -> std::process::Output {
    Command::new(bin("byleave"))
        .args(["undo", "--data"])
        .arg(data)
        .arg(id)
        .output()
        .unwrap()
}

fn assert_cli_undid_once(data: &Path, goal: &str, proposed: &str, out: &std::process::Output) {
    assert!(
        out.status.success(),
        "byleave undo failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("undone ("), "{stdout}");
    let ev = goal_events_of(data, goal);
    let undone: Vec<&Value> = ev
        .iter()
        .filter(|e| e["event_type"] == "action.undone")
        .collect();
    assert_eq!(undone.len(), 1, "expected exactly one action.undone");
    assert_eq!(undone[0]["payload"]["action_event_id"], proposed);
}

/// Done when: "`byleave undo` given the id of an action's `action.approved`
/// event undoes that action, exactly as when given its `action.proposed`
/// id: one `action.undone` event, for that action."
#[test]
fn byleave_undo_given_the_approved_id_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let (_kernel, data, goal, ev) = running_kernel_with_an_executed_action(dir.path());
    let proposed = first_id(&ev, "action.proposed").unwrap();
    let approved = first_id(&ev, "action.approved").unwrap();
    let out = byleave_undo(&data, &approved);
    assert_cli_undid_once(&data, &goal, &proposed, &out);
}

/// Done when: "The same with the id of the action's `action.executed`
/// event."
#[test]
fn byleave_undo_given_the_executed_id_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let (_kernel, data, goal, ev) = running_kernel_with_an_executed_action(dir.path());
    let proposed = first_id(&ev, "action.proposed").unwrap();
    let executed = first_id(&ev, "action.executed").unwrap();
    let out = byleave_undo(&data, &executed);
    assert_cli_undid_once(&data, &goal, &proposed, &out);
}

// ---------------------------------------------------------------------------
// What the user sees and does: the human channel's undo request takes the
// same ids.
// ---------------------------------------------------------------------------

/// Behavior: "The `action.proposed` id → works as today."
#[test]
fn undo_by_the_proposed_id_works_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    let result = ok(undo(&mut k, a.proposed));
    assert!(result["undone"].is_string(), "{result}");
    assert_undone_once(&k, &a);
}

/// Behavior: "The `action.approved` … id of an action → resolved to that
/// action" (policy approved it).
#[test]
fn undo_by_the_approved_id_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    let result = ok(undo(&mut k, a.approved));
    assert!(result["undone"].is_string(), "{result}");
    assert_undone_once(&k, &a);
}

/// Behavior: "The … `action.executed` id of an action → resolved to that
/// action".
#[test]
fn undo_by_the_executed_id_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    let result = ok(undo(&mut k, a.executed.unwrap()));
    assert!(result["undone"].is_string(), "{result}");
    assert_undone_once(&k, &a);
}

/// Behavior: "The `action.approved` … id of an action → resolved to that
/// action", where the human approved it after an escalation.
#[test]
fn undo_by_the_id_of_a_human_approval_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let (a, _) = run_escalated_action(&mut k);
    let result = ok(undo(&mut k, a.approved));
    assert!(result["undone"].is_string(), "{result}");
    assert_undone_once(&k, &a);
}

/// Resolving the id picks the action it belongs to, not another: with two
/// undoable actions in the log, the second one's approval undoes the second.
#[test]
fn undo_by_an_approved_id_undoes_its_own_action_among_several() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let _first = run_action(&mut k, UNDOABLE, false);
    let second = run_action(&mut k, UNDOABLE, false);
    ok(undo(&mut k, second.approved));
    assert_undone_once(&k, &second);
}

// ---------------------------------------------------------------------------
// Behavior: once resolved, every existing rule applies unchanged.
// ---------------------------------------------------------------------------

/// Behavior: "… then every existing rule applies unchanged: not executed".
#[test]
fn by_its_approved_id_an_action_not_executed_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, BROKEN, false);
    assert!(a.executed.is_none(), "the broken tool's action executed");
    assert_refused_alike(&mut k, &a, "not executed");
}

/// Behavior: "… the tool declares no undo".
#[test]
fn by_its_approved_or_executed_id_an_action_whose_tool_declares_no_undo_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, FIXED, false);
    assert_refused_alike(&mut k, &a, "cannot undo");
}

/// Behavior: "… window closed".
#[test]
fn by_its_approved_or_executed_id_an_action_whose_window_closed_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, WINDOWED, false);
    // Wait, without polling, for the clock to close the window.
    k.serve(|k| {
        k.state()
            .timers
            .values()
            .any(|t| t.purpose == "undo.window" && t.fired.is_some())
    })
    .unwrap();
    assert_refused_alike(&mut k, &a, "window");
}

/// Behavior: "… kill switch engaged".
#[test]
fn by_its_approved_or_executed_id_an_undo_under_the_kill_switch_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    ok(k.handle_human(HumanRequest::EngageKillSwitch {
        reason: "stop everything".into(),
    }));
    assert_refused_alike(&mut k, &a, "kill switch");
}

/// Behavior: "… simulated".
#[test]
fn by_its_approved_or_executed_id_a_simulated_action_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, true);
    assert!(a.executed.is_some(), "the simulated action did not run");
    assert_refused_alike(&mut k, &a, "simulator");
}

/// Behavior: "An action already undone, given by its approved … id →
/// \"that action is already undone\", nothing logged."
#[test]
fn an_action_already_undone_given_by_its_approved_id_is_refused_and_nothing_logged() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    ok(undo(&mut k, a.proposed));
    let before = events(&k).len();
    let message = refused(undo(&mut k, a.approved));
    assert!(
        message.contains("that action is already undone"),
        "{message}"
    );
    assert_eq!(events(&k).len(), before, "the refusal logged something");
}

/// Behavior: "An action already undone, given by its … executed id →
/// \"that action is already undone\", nothing logged."
#[test]
fn an_action_already_undone_given_by_its_executed_id_is_refused_and_nothing_logged() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    ok(undo(&mut k, a.proposed));
    let before = events(&k).len();
    let message = refused(undo(&mut k, a.executed.unwrap()));
    assert!(
        message.contains("that action is already undone"),
        "{message}"
    );
    assert_eq!(events(&k).len(), before, "the refusal logged something");
}

/// Behavior: "The id of an event that belongs to no action (for example
/// `goal.submitted`) → refused with \"no action with that id\", nothing
/// logged."
#[test]
fn the_id_of_an_event_of_no_action_is_refused_and_nothing_logged() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let a = run_action(&mut k, UNDOABLE, false);
    let submitted = id_of(&goal_events(&k, a.goal), "goal.submitted");
    let before = events(&k).len();
    let message = refused(undo(&mut k, submitted));
    assert!(message.contains("no action with that id"), "{message}");
    assert_eq!(events(&k).len(), before, "the refusal logged something");
}

/// Behavior: "Any other event of an action (`action.classified`,
/// `action.escalated`, `observation.recorded`, …) → refused as today
/// [default]: D-120 names only these two."
#[test]
fn any_other_event_of_an_action_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let (a, escalated) = run_escalated_action(&mut k);
    let ev = goal_events(&k, a.goal);
    for (kind, id) in [
        ("action.classified", id_of(&ev, "action.classified")),
        ("action.escalated", escalated),
        ("observation.recorded", id_of(&ev, "observation.recorded")),
    ] {
        let response = undo(&mut k, id);
        assert!(
            matches!(&response, HumanResponse::Error { message }
                if message.contains("no action with that id")),
            "given its {kind} id, the undo should be refused with \"no action with that \
             id\", got {response:?}"
        );
    }
    assert!(undone_events(&k).is_empty(), "an undo was logged");
}

/// Behavior: "Not an event id at all → \"not an action id\", as today."
#[test]
fn not_an_event_id_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path());
    let _ = run_action(&mut k, UNDOABLE, false);
    let message = refused(undo(&mut k, "not-an-id"));
    assert!(message.contains("not an action id"), "{message}");
    assert!(undone_events(&k).is_empty(), "an undo was logged");
}

// ---------------------------------------------------------------------------
// Behavior: "… sandbox not proven", through a sandboxed tool, with the
// scripted engine standing in for Docker (as in `p26_tool_sandbox_state`).
// ---------------------------------------------------------------------------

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
}

/// One role that proposes `boxed.run` (class 1, undoable, in the tool
/// sandbox) once per goal, then finishes on any outcome.
fn sandboxed_config() -> Value {
    let tool_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container/tool");
    let act = json!({ "action": { "tool": "boxed.run", "arguments": { "steps": [] } } });
    let done = work(json!({ "summary": "done" }));
    let rules = json!([
        { "when_contains": "Outcome:", "text": done },
        { "text": act.to_string() }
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
                    "instructions": "DOER", "tools": ["boxed.run"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tool_dir],
        "tool_sandbox": { "boxed": { "image": "byleave-test-boxed:1" } }
    })
}

/// Behavior: "… sandbox not proven".
#[test]
fn by_its_approved_or_executed_id_an_undo_without_a_proven_sandbox_is_refused_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(
        dir.path(),
        json!({ "up": true, "id": "E1", "version": "29.1.2", "kernel": "6.6" }),
    );
    let mut k = Kernel::open(
        &dir.path().join("data"),
        Config::parse(&sandboxed_config().to_string()).unwrap(),
        options(Some(engine.program())),
    )
    .unwrap_or_else(|e| panic!("kernel did not open: {e}"));
    let goal = k.submit("Do the steps", None, false).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let a = Action {
        goal,
        proposed: id_of(&ev, "action.proposed"),
        approved: id_of(&ev, "action.approved"),
        executed: Some(id_of(&ev, "action.executed")),
    };
    engine.set(json!({ "up": false }));
    assert_refused_alike(&mut k, &a, "sandbox");
}

// ---------------------------------------------------------------------------
// Done when: the prepare path, once a device is enrolled (D-65).
// ---------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A device: its name and a software key standing in for its Windows Hello
/// key.
struct Device {
    name: &'static str,
    key: SigningKey<Sha256>,
    public: String,
}

fn device_a() -> Device {
    let private = rsa::PrivateKey::from_pkcs8_der(include_bytes!("keys/device_a.der")).unwrap();
    let public = rsa::PublicKey::from(&private).to_public_key_der().unwrap();
    Device {
        name: "laptop",
        key: SigningKey::<Sha256>::new(private),
        public: hex(public.as_bytes()),
    }
}

impl Device {
    fn sign(&self, statement: &str) -> String {
        hex(&self.key.sign(statement.as_bytes()).to_bytes())
    }
}

struct Prepared {
    challenge: String,
    statement: String,
}

fn prepare_as(
    k: &mut Kernel,
    elevation: Elevation,
    request: HumanRequest,
    device: &str,
) -> Prepared {
    let result = ok(k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: device.into(),
        },
    ));
    Prepared {
        challenge: result["challenge"].as_str().unwrap().into(),
        statement: result["statement"].as_str().unwrap().into(),
    }
}

fn send_signed(k: &mut Kernel, elevation: Elevation, p: &Prepared, d: &Device) -> HumanResponse {
    k.handle_human_from(
        elevation,
        HumanRequest::Signed {
            challenge: p.challenge.clone(),
            signature: d.sign(&p.statement),
        },
    )
}

/// Enrol the first device, from an elevated caller with User Account
/// Control prompting, signed by its own key.
fn enrol_first(k: &mut Kernel, d: &Device) {
    let enrol = HumanRequest::EnrolDevice {
        name: d.name.into(),
        public_key: d.public.clone(),
        recover: false,
    };
    let p = prepare_as(k, Elevation::Prompted, enrol, d.name);
    ok(send_signed(k, Elevation::Prompted, &p, d));
}

/// The subject of the statement prepared for undoing `id`.
fn undo_subject(k: &mut Kernel, id: EventId, d: &Device) -> Value {
    let p = prepare_as(
        k,
        Elevation::No,
        HumanRequest::Undo {
            action: id.to_string(),
        },
        d.name,
    );
    let statement: Value = serde_json::from_str(&p.statement).unwrap();
    statement["subject"].clone()
}

/// An enrolled device and an executed undoable action.
fn enrolled_with_an_action(root: &Path) -> (Kernel, Device, Action) {
    let mut k = open(root);
    let d = device_a();
    let a = run_action(&mut k, UNDOABLE, false);
    enrol_first(&mut k, &d);
    (k, d, a)
}

/// What the subject must name: the `action.proposed` event's id and hash.
fn assert_names_the_proposal(k: &Kernel, subject: &Value, a: &Action, kind: &str) {
    let proposal = k.log().get(a.proposed).unwrap().unwrap();
    assert_eq!(
        subject["event"],
        a.proposed.to_string(),
        "given its {kind} id, the subject does not name the action.proposed event: {subject}"
    );
    assert_eq!(
        subject["hash"],
        json!(proposal.hash),
        "given its {kind} id, the subject does not carry the action.proposed event's hash: \
         {subject}"
    );
}

/// Done when: "Once a device is enrolled …, preparing an undo given the
/// `action.approved` … id gives the same subject as when given the
/// `action.proposed` id: the `action.proposed` event's id and hash."
#[test]
fn preparing_an_undo_by_the_approved_id_gives_the_proposals_subject() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, d, a) = enrolled_with_an_action(dir.path());
    let by_proposed = undo_subject(&mut k, a.proposed, &d);
    assert_names_the_proposal(&k, &by_proposed, &a, "action.proposed");
    let by_approved = undo_subject(&mut k, a.approved, &d);
    assert_names_the_proposal(&k, &by_approved, &a, "action.approved");
    assert_eq!(by_approved, by_proposed);
}

/// Done when: "… preparing an undo given the … `action.executed` id gives
/// the same subject as when given the `action.proposed` id".
#[test]
fn preparing_an_undo_by_the_executed_id_gives_the_proposals_subject() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, d, a) = enrolled_with_an_action(dir.path());
    let by_proposed = undo_subject(&mut k, a.proposed, &d);
    let by_executed = undo_subject(&mut k, a.executed.unwrap(), &d);
    assert_names_the_proposal(&k, &by_executed, &a, "action.executed");
    assert_eq!(by_executed, by_proposed);
}

/// What the user sees and does: "The human channel's `undo` request … and
/// its `prepare` path take the same ids": an undo prepared by the executed
/// id, signed and sent, undoes that action once.
#[test]
fn a_signed_undo_prepared_by_the_executed_id_undoes_that_action() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, d, a) = enrolled_with_an_action(dir.path());
    let p = prepare_as(
        &mut k,
        Elevation::No,
        HumanRequest::Undo {
            action: a.executed.unwrap().to_string(),
        },
        d.name,
    );
    ok(send_signed(&mut k, Elevation::No, &p, &d));
    assert_undone_once(&k, &a);
}
