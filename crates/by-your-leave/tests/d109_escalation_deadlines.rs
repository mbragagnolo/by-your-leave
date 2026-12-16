//! Functional tests for issue #70, the kernel's side (D-109): an escalation
//! left unanswered fails after 4 hours by default, and an action's
//! escalation, or a sandbox hold's (D-71), then fails its task instead of
//! letting its role go on. Each waiting escalation's view carries the time
//! its deadline fires. Written from the brief alone, before the build.
//! They run the real binaries, with scripted models and tools; a scripted
//! engine stands in for Docker. Windows only until the Linux sandbox exists
//! (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test d109_escalation_deadlines`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Command, Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use by_your_leave::state::GoalStatus;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::{Duration, Instant};

/// Four hours, the default deadline D-109 sets, in milliseconds.
const FOUR_HOURS_MS: i64 = 14_400 * 1000;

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
        let mut cmd = Process::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "byleave"]);
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-scripted",
        ] {
            cmd.args(["-p", p]);
        }
        // The scripted engine, for the sandbox hold, is built only on request.
        cmd.args(["--features", "by-your-leave-tool-scripted/scripted-engine"]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn options(engine: Option<PathBuf>) -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: engine,
    }
}

const PLANNER: &str = "PLANNER";
const WRITER: &str = "WRITER";

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn act(tool: &str, arguments: Value) -> String {
    json!({ "action": { "tool": tool, "arguments": arguments } }).to_string()
}

fn question() -> String {
    json!({ "question": { "text": "Which one?", "options": ["a", "b"] } }).to_string()
}

/// A scripted tool `t.publish` of class 2, which waits for the owner at the
/// default threshold.
fn publish_tool(root: &Path) -> PathBuf {
    let tools = root.join("tools");
    std::fs::create_dir_all(tools.join("scripted")).unwrap();
    std::fs::write(
        tools.join("scripted").join("tool.json"),
        json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [{
                "name": "t.publish", "description": "publishes", "input_schema": { "type": "object" },
                "class": 2, "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    )
    .unwrap();
    tools
}

/// A planner that plans one task, `publish`, for the writer. The writer's
/// first move is `first`; told any outcome, it hands in its work.
fn plan_roles(first: &str, tools: &[&str]) -> (Value, Value) {
    let plan = json!({ "items": [
        { "id": "publish", "role": "writer", "brief": "Publish the note" }
    ]});
    let rules = json!([
        { "when_contains": PLANNER, "text": work(plan) },
        { "when_contains": "Outcome:", "text": work(json!({ "summary": "went on after the outcome" })) },
        { "when_contains": WRITER, "text": first }
    ]);
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "m", "instructions": PLANNER },
        { "name": "writer", "model": "m", "instructions": WRITER, "tools": tools,
          "output_schema": { "type": "object", "required": ["summary"] } }
    ]);
    let models = json!({ "m": {
        "adapter": "scripted",
        "settings": { "model": "scripted-m", "rules": rules },
        "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
    } });
    (roles, models)
}

/// An installation with one pack whose planned task escalates `t.publish`
/// (or asks, with `first`), and the deadlines given.
fn config(root: &Path, first: &str, deadlines: Option<Value>) -> Value {
    let (roles, models) = plan_roles(first, &["t.publish"]);
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models,
        "tool_dirs": [publish_tool(root)],
        "roles": roles
    });
    if let Some(d) = deadlines {
        cfg["deadlines"] = d;
    }
    cfg
}

fn open(dir: &Path, cfg: &Value, engine: Option<PathBuf>) -> Kernel {
    Kernel::open(
        &dir.join("data"),
        Config::parse(&cfg.to_string()).unwrap(),
        options(engine),
    )
    .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn of_type<'a>(events: &'a [Event], t: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.event_type == t).collect()
}

fn types(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.event_type.as_str()).collect()
}

/// The deadline timer set for the escalation `escalation`.
fn deadline_of<'a>(events: &'a [Event], escalation: &Event) -> &'a Event {
    events
        .iter()
        .find(|e| {
            e.event_type == "timer.set"
                && e.payload["purpose"] == "escalation.deadline"
                && e.caused_by == Some(escalation.id)
        })
        .unwrap_or_else(|| panic!("no deadline for the escalation in {:?}", types(events)))
}

/// Run the kernel on its clock until `stop` holds, for at most a minute and
/// a half: every deadline here is seconds long.
fn serve_until(k: Kernel, stop: impl FnMut(&Kernel) -> bool + Send + 'static) -> Kernel {
    let worker = std::thread::spawn(move || {
        let mut k = k;
        k.serve(stop).unwrap();
        k
    });
    let started = Instant::now();
    loop {
        if worker.is_finished() {
            return worker.join().unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the kernel did not get there: the deadlines did not fire"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A goal whose one task escalates `t.publish`, with a deadline of 3 s, and
/// nobody answers: served until the goal ends.
fn unanswered_action(dir: &Path) -> (Kernel, GoalId) {
    let first = act("t.publish", json!({ "to": "the site" }));
    let cfg = config(dir, &first, Some(json!({ "escalation_s": 3 })));
    let mut k = open(dir, &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    assert_eq!(
        of_type(&ev, "action.escalated").len(),
        1,
        "the action waits for the owner: {:?}",
        types(&ev)
    );
    let k = serve_until(k, move |k| k.goal_finished(goal));
    (k, goal)
}

/// The one `action.rejected` of a goal, and the task its action was in.
fn rejected_action(ev: &[Event]) -> &Event {
    let rejected = of_type(ev, "action.rejected");
    assert_eq!(rejected.len(), 1, "{:?}", types(ev));
    rejected[0]
}

// -- the default deadline, and the settings that change it --------------------

/// Done when: "With no `deadlines.escalation_s` in the configuration or the
/// pack, an escalation's `timer.set` fires 14,400 s (4 hours) after it is
/// set."
#[test]
fn with_no_setting_an_escalation_s_timer_fires_four_hours_after_it_is_set() {
    let dir = tempfile::tempdir().unwrap();
    let first = act("t.publish", json!({ "to": "the site" }));
    let cfg = config(dir.path(), &first, None);
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let escalated = of_type(&ev, "action.escalated")[0];
    let set = deadline_of(&ev, escalated);
    let after = set.payload["fires_at_ms"].as_i64().unwrap() - set.time_ms;
    assert!(
        (FOUR_HOURS_MS - 1000..=FOUR_HOURS_MS + 1000).contains(&after),
        "the deadline fires {after} ms after it is set, not 4 hours"
    );
}

/// Behavior: "An installation that sets `deadlines.escalation_s` → its value
/// is used, not 4 hours."
#[test]
fn an_installation_s_escalation_s_is_used_not_four_hours() {
    let dir = tempfile::tempdir().unwrap();
    let first = act("t.publish", json!({ "to": "the site" }));
    let cfg = config(dir.path(), &first, Some(json!({ "escalation_s": 600 })));
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let set = deadline_of(&ev, of_type(&ev, "action.escalated")[0]);
    let after = set.payload["fires_at_ms"].as_i64().unwrap() - set.time_ms;
    assert!(
        (599_000..=601_000).contains(&after),
        "the deadline fires {after} ms after it is set, not the installation's 600 s"
    );
}

/// Behavior: "A pack's tighter `deadlines.escalation_s` → that value is used,
/// not 4 hours (unchanged rule)."
#[test]
fn a_pack_s_tighter_escalation_s_is_used_not_four_hours() {
    let dir = tempfile::tempdir().unwrap();
    let first = act("t.publish", json!({ "to": "the site" }));
    let (roles, models) = plan_roles(&first, &["t.publish"]);
    let pack_dir = dir.path().join("packs").join("notes");
    std::fs::create_dir_all(&pack_dir).unwrap();
    std::fs::write(
        pack_dir.join("pack.json"),
        json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Publishes notes.",
            "roles": roles,
            "deadlines": { "escalation_s": 900 }
        })
        .to_string(),
    )
    .unwrap();
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": [dir.path().join("packs")],
        "tool_dirs": [publish_tool(dir.path())],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models
    });
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let set = deadline_of(&ev, of_type(&ev, "action.escalated")[0]);
    let after = set.payload["fires_at_ms"].as_i64().unwrap() - set.time_ms;
    assert!(
        (899_000..=901_000).contains(&after),
        "the deadline fires {after} ms after it is set, not the pack's 900 s"
    );
}

// -- the time an escalation fails, in its view ---------------------------------

/// Done when: "Each waiting escalation's card ... shows the time it fails if
/// unanswered. That time is the `fires_at_ms` of the escalation's
/// `timer.set`." The kernel's side: `EscalationView` gains `fails_at_ms`,
/// and the status read carries it.
#[test]
fn the_status_read_gives_each_waiting_escalation_the_fires_at_ms_of_its_timer() {
    let dir = tempfile::tempdir().unwrap();
    let first = act("t.publish", json!({ "to": "the site" }));
    let cfg = config(dir.path(), &first, None);
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let escalated = of_type(&ev, "action.escalated")[0];
    let fires_at = deadline_of(&ev, escalated).payload["fires_at_ms"].clone();
    assert!(fires_at.is_i64(), "{fires_at}");

    let status = ok(k.handle_human(HumanRequest::Status));
    let views = status["escalations"].as_array().unwrap();
    assert_eq!(views.len(), 1, "{status}");
    assert_eq!(views[0]["id"], escalated.id.to_string());
    assert_eq!(views[0]["fails_at_ms"], fires_at, "{}", views[0]);
    // The list of escalations is the same view.
    let listed = ok(k.handle_human(HumanRequest::Escalations));
    assert_eq!(listed[0]["fails_at_ms"], fires_at, "{}", listed[0]);
}

// -- an action left unanswered fails its task ----------------------------------

/// Done when: "An action's escalation unanswered past its deadline produces
/// `action.rejected` (`by: policy`), then `task.failed` for its task."
#[test]
fn an_unanswered_action_is_rejected_by_policy_then_its_task_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = unanswered_action(dir.path());
    let ev = goal_events(&k, goal);
    let escalated = of_type(&ev, "action.escalated")[0];
    let task = escalated
        .goal
        .unwrap()
        .task_id
        .expect("the action is in a task");
    let rejected = rejected_action(&ev);
    assert_eq!(rejected.payload["by"], "policy");
    let fired = of_type(&ev, "timer.fired")
        .into_iter()
        .find(|f| Some(f.id) == rejected.caused_by)
        .expect("the rejection follows the deadline's timer");
    assert!(fired.seq > escalated.seq);
    let failed: Vec<&Event> = of_type(&ev, "task.failed")
        .into_iter()
        .filter(|f| f.goal.unwrap().task_id == Some(task))
        .collect();
    assert_eq!(
        failed.len(),
        1,
        "the action's task fails once: {:?}",
        types(&ev)
    );
    assert!(
        failed[0].seq > rejected.seq,
        "task.failed comes after action.rejected"
    );
    // The task did not complete instead.
    assert!(
        !of_type(&ev, "task.completed")
            .iter()
            .any(|c| c.goal.unwrap().task_id == Some(task)),
        "{:?}",
        types(&ev)
    );
}

/// Done when: "That role is not invoked again for that task."
#[test]
fn after_an_unanswered_action_its_role_is_not_invoked_again_for_that_task() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = unanswered_action(dir.path());
    let ev = goal_events(&k, goal);
    let escalated = of_type(&ev, "action.escalated")[0];
    let task = escalated
        .goal
        .unwrap()
        .task_id
        .expect("the action is in a task");
    let rejected = rejected_action(&ev);
    let again: Vec<&Event> = of_type(&ev, "role.invoked")
        .into_iter()
        .filter(|i| i.seq > rejected.seq && i.goal.unwrap().task_id == Some(task))
        .collect();
    assert!(
        again.is_empty(),
        "the role was invoked again for its task: {:?}",
        types(&ev)
    );
    assert!(
        !of_type(&ev, "work.produced")
            .iter()
            .any(|w| w.seq > rejected.seq && w.goal.unwrap().task_id == Some(task)),
        "the task handed in work after its action was rejected"
    );
}

/// Done when: "The reason logged at such a deadline names the hours and
/// D-109, for example 'no answer from the human within 4 hours (D-109)'."
#[test]
fn the_reason_logged_at_the_deadline_names_the_hours_and_d_109() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = unanswered_action(dir.path());
    let ev = goal_events(&k, goal);
    let reason = rejected_action(&ev).payload["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("no answer from the human within") && reason.contains("hours (D-109)"),
        "{reason}"
    );
    assert!(!reason.contains("D-36"), "{reason}");
}

/// Behavior: "A failed task or budget hold left unanswered → the goal stops,
/// as today. So an action never answered ends its goal after two deadlines:
/// its own, then the failed task's."
#[test]
fn an_action_never_answered_ends_its_goal_after_two_deadlines() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = unanswered_action(dir.path());
    let ev = goal_events(&k, goal);
    let rejected = rejected_action(&ev);
    // The failed task's question, raised after the rejection, with a
    // deadline of its own that fired too.
    let asked: Vec<&Event> = of_type(&ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.seq > rejected.seq)
        .collect();
    assert_eq!(asked.len(), 1, "the owner is asked about the failed task");
    let second = deadline_of(&ev, asked[0]);
    assert!(
        of_type(&ev, "timer.fired")
            .iter()
            .any(|f| f.caused_by == Some(second.id)),
        "the failed task's deadline fired: {:?}",
        types(&ev)
    );
    assert!(
        matches!(k.state().goals[&goal].status, GoalStatus::Failed { .. }),
        "{:?}",
        k.state().goals[&goal].status
    );
    assert_eq!(of_type(&ev, "goal.failed").len(), 1);
}

/// Behavior: "An action answered before its deadline → the timer does
/// nothing, as today."
#[test]
fn an_action_answered_before_its_deadline_is_untouched_by_the_timer() {
    let dir = tempfile::tempdir().unwrap();
    let first = act("t.publish", json!({ "to": "the site" }));
    let cfg = config(dir.path(), &first, Some(json!({ "escalation_s": 3 })));
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let escalated = of_type(&ev, "action.escalated")[0].clone();
    ok(k.handle_human(HumanRequest::Answer {
        escalation: escalated.id.to_string(),
        answer: "approve".into(),
        note: None,
    }));
    // Serve past the deadline, then stop: the timer has come due by then,
    // and a shutdown is handled after it.
    let commands = k.commands();
    let worker = std::thread::spawn(move || {
        let mut k = k;
        k.serve(|_| false).unwrap();
        k
    });
    std::thread::sleep(Duration::from_secs(8));
    commands.send(Command::Shutdown).unwrap();
    let k = worker.join().unwrap();
    let ev = goal_events(&k, goal);
    assert!(
        k.goal_finished(goal),
        "the approved action's goal ends on its work"
    );
    assert!(
        of_type(&ev, "action.rejected").is_empty(),
        "{:?}",
        types(&ev)
    );
    assert!(of_type(&ev, "task.failed").is_empty(), "{:?}", types(&ev));
    assert_eq!(of_type(&ev, "action.executed").len(), 1, "{:?}", types(&ev));
    assert!(!matches!(
        k.state().goals[&goal].status,
        GoalStatus::Failed { .. }
    ));
}

/// Behavior: "A question's escalation unanswered → its task fails, as
/// today."
#[test]
fn an_unanswered_question_fails_its_task_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), &question(), Some(json!({ "escalation_s": 3 })));
    let mut k = open(dir.path(), &cfg, None);
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let k = serve_until(k, move |k| k.goal_finished(goal));
    let ev = goal_events(&k, goal);
    let raised = of_type(&ev, "escalation.raised")[0];
    let task = raised
        .goal
        .unwrap()
        .task_id
        .expect("the question is in a task");
    assert!(
        of_type(&ev, "task.failed")
            .iter()
            .any(|f| f.goal.unwrap().task_id == Some(task) && f.seq > raised.seq),
        "{:?}",
        types(&ev)
    );
    assert!(of_type(&ev, "action.rejected").is_empty());
}

// -- a sandbox hold left unanswered (D-71) -------------------------------------

/// A scripted engine, down: the tool sandbox is unavailable, so an approved
/// sandboxed action is held for the owner (D-71).
fn engine_down(root: &Path) -> PathBuf {
    let dir = root.join("engine");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(bin("byleave-engine-scripted"), dir.join("docker.exe")).unwrap();
    std::fs::write(dir.join("engine.json"), json!({ "up": false }).to_string()).unwrap();
    dir.join("docker.exe")
}

/// Done when: "The same holds for a sandbox hold's escalation (D-71):
/// unanswered, its action is rejected and its task fails."
#[test]
fn an_unanswered_sandbox_hold_rejects_its_action_and_fails_its_task() {
    let dir = tempfile::tempdir().unwrap();
    // `boxed.run` is class 1: policy approves it, and the sandbox holds it.
    let first = act("boxed.run", json!({ "steps": [] }));
    let (roles, models) = plan_roles(&first, &["boxed.run"]);
    let cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models,
        "roles": roles,
        "tool_dirs": [Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container/tool")],
        "tool_sandbox": { "boxed": { "image": "byleave-test-boxed:1" } },
        "deadlines": { "escalation_s": 3 }
    });
    let mut k = open(dir.path(), &cfg, Some(engine_down(dir.path())));
    let goal = k.submit_goal("Run the steps").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let hold = of_type(&ev, "escalation.raised")
        .into_iter()
        .find(|e| e.payload.get("sandbox").is_some())
        .unwrap_or_else(|| panic!("no sandbox hold in {:?}", types(&ev)))
        .clone();
    let task = hold.goal.unwrap().task_id.expect("the action is in a task");

    let k = serve_until(k, move |k| k.goal_finished(goal));
    let ev = goal_events(&k, goal);
    let rejected = rejected_action(&ev);
    assert_eq!(rejected.payload["by"], "policy");
    assert!(rejected.seq > hold.seq);
    assert!(
        of_type(&ev, "task.failed")
            .iter()
            .any(|f| f.goal.unwrap().task_id == Some(task) && f.seq > rejected.seq),
        "the held action's task fails: {:?}",
        types(&ev)
    );
    assert!(
        !of_type(&ev, "role.invoked")
            .iter()
            .any(|i| i.seq > rejected.seq && i.goal.unwrap().task_id == Some(task)),
        "the role was invoked again for its task: {:?}",
        types(&ev)
    );
}
