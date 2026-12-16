//! Regression tests for issue #83: a fired `escalation.deadline` timer is
//! judged without regard to the goal's end, and its reason reads today's
//! setting instead of the deadline the timer was set for.
//!
//! Seen on a real installation: an action escalated with a 24-hour
//! deadline, the owner cancelled its goal, and after a restart under the
//! D-109 build the kernel logged, 2.5 days after the goal ended,
//!
//! ```text
//! 281 timer.fired     {"timer_id":"01a26657-3ca7-…"}
//! 282 action.rejected {"by":"policy","reason":"no answer from the human within 4 hours (D-109)"}
//! ```
//!
//! Expected: the goal is over, so the timer adds no `action.rejected`; and a
//! deadline that does reject gives the hours it was set for, not the
//! configuration's at the time it fires.
//!
//! They run the real binaries, with scripted models and tools, like the
//! D-109 tests. Windows only until the Linux sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test issue83_cancelled_goal_deadline`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Command, Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

const PLANNER: &str = "PLANNER";
const WRITER: &str = "WRITER";

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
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

/// An installation whose one planned task escalates `t.publish`, with the
/// deadlines given (none: the default).
fn config(root: &Path, deadlines: Option<Value>) -> Value {
    let plan = json!({ "items": [
        { "id": "publish", "role": "writer", "brief": "Publish the note" }
    ]});
    let first =
        json!({ "action": { "tool": "t.publish", "arguments": { "to": "the site" } } }).to_string();
    let rules = json!([
        { "when_contains": PLANNER, "text": work(plan) },
        { "when_contains": "Outcome:", "text": work(json!({ "summary": "went on after the outcome" })) },
        { "when_contains": WRITER, "text": first }
    ]);
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "m", "instructions": PLANNER },
        { "name": "writer", "model": "m", "instructions": WRITER, "tools": ["t.publish"],
          "output_schema": { "type": "object", "required": ["summary"] } }
    ]);
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "tool_dirs": [publish_tool(root)],
        "roles": roles
    });
    if let Some(d) = deadlines {
        cfg["deadlines"] = d;
    }
    cfg
}

fn open(dir: &Path, cfg: &Value) -> Kernel {
    Kernel::open(
        &dir.join("data"),
        Config::parse(&cfg.to_string()).unwrap(),
        options(),
    )
    .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn all_events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], t: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.event_type == t).collect()
}

fn types(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.event_type.as_str()).collect()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// Submit the goal and run until its action waits for the owner; the
/// escalation's deadline timer is then set.
fn escalated_goal(k: &mut Kernel) -> (GoalId, Event) {
    let goal = k.submit_goal("Publish a note").unwrap();
    k.run_until_idle().unwrap();
    let ev = all_events(k);
    let escalated = of_type(&ev, "action.escalated");
    assert_eq!(
        escalated.len(),
        1,
        "the action waits for the owner: {:?}",
        types(&ev)
    );
    let escalated = escalated[0];
    let set = ev
        .iter()
        .find(|e| {
            e.event_type == "timer.set"
                && e.payload["purpose"] == "escalation.deadline"
                && e.caused_by == Some(escalated.id)
        })
        .unwrap_or_else(|| panic!("no deadline for the escalation in {:?}", types(&ev)))
        .clone();
    (goal, set)
}

/// #83, the stray rejection: "When an escalation's goal ends before the
/// escalation is answered (the goal is cancelled, say), its deadline timer
/// stays set. When it fires, the kernel still logs `action.rejected` by
/// policy for that goal's action, however late."
///
/// Expected: "the timer is dropped, or fires with no further event, because
/// the goal is over." Verification: "A goal cancelled while its action
/// waits: once the deadline passes, no `action.rejected`."
#[test]
fn a_cancelled_goal_s_escalation_deadline_does_not_reject_its_action() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path(), Some(json!({ "escalation_s": 3 })));
    let mut k = open(dir.path(), &cfg);
    let (goal, set) = escalated_goal(&mut k);
    let fires_at = set.payload["fires_at_ms"].as_i64().unwrap();

    // The owner cancels the goal while its action still waits.
    ok(k.handle_human(HumanRequest::CancelGoal {
        goal: goal.to_string(),
        reason: "not needed any more".into(),
    }));
    assert!(k.goal_finished(goal), "the cancelled goal is over");
    let ev = all_events(&k);
    assert!(
        of_type(&ev, "action.rejected").is_empty(),
        "nothing rejected the action before its deadline: {:?}",
        types(&ev)
    );

    // Serve past the deadline, then stop: the timer has come due by then,
    // and a shutdown is handled after it.
    let commands = k.commands();
    let worker = std::thread::spawn(move || {
        let mut k = k;
        k.serve(|_| false).unwrap();
        k
    });
    std::thread::sleep(Duration::from_secs(8));
    assert!(
        now_ms() > fires_at + 2000,
        "the test stopped before the deadline came due"
    );
    commands.send(Command::Shutdown).unwrap();
    let k = worker.join().unwrap();

    let ev = all_events(&k);
    let rejected: Vec<&Event> = of_type(&ev, "action.rejected");
    assert!(
        rejected.is_empty(),
        "the cancelled goal's deadline still rejected its action: {:?}; events {:?}",
        rejected.iter().map(|e| &e.payload).collect::<Vec<_>>(),
        types(&ev)
    );
}

/// The length the deadline is set for in the test below, in seconds:
/// 0.0025 hours.
const SET_S: i64 = 9;

/// #83, the wrong hours: "The reason reads today's setting, not the
/// timer's ... A timer set under another value (24 hours before D-109, or
/// before the owner changed `deadlines.escalation_s`) is logged with the
/// wrong hours."
///
/// Expected (Verification): "A deadline set under one `escalation_s` and
/// fired after a restart under another: the reason gives the hours it was
/// set for." The reason's format is D-109's, unchanged: "no answer from the
/// human within <hours> hours (D-109)".
#[test]
fn a_deadline_fired_after_a_restart_under_another_setting_gives_the_hours_it_was_set_for() {
    let dir = tempfile::tempdir().unwrap();
    // Set under 9 s.
    let cfg = config(dir.path(), Some(json!({ "escalation_s": SET_S })));
    let mut k = open(dir.path(), &cfg);
    let (_goal, set) = escalated_goal(&mut k);
    let after = set.payload["fires_at_ms"].as_i64().unwrap() - set.time_ms;
    assert!(
        ((SET_S * 1000) - 1000..=(SET_S * 1000) + 1000).contains(&after),
        "the deadline was set {after} ms ahead, not {SET_S} s"
    );
    let set_id = set.id;

    // The kernel stops, and starts again with no `escalation_s`: the
    // default, 4 hours, is today's setting.
    drop(k);
    let cfg = config(dir.path(), None);
    let k = open(dir.path(), &cfg);

    // The timer survives the restart and fires: serve until the action is
    // rejected, for at most a minute and a half.
    let worker = std::thread::spawn(move || {
        let mut k = k;
        k.serve(|k| {
            k.log()
                .read_all()
                .unwrap()
                .iter()
                .any(|e| e.event_type == "action.rejected")
        })
        .unwrap();
        k
    });
    let started = Instant::now();
    while !worker.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the deadline did not fire after the restart"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let k = worker.join().unwrap();

    let ev = all_events(&k);
    let fired = of_type(&ev, "timer.fired")
        .into_iter()
        .find(|f| f.caused_by == Some(set_id) || f.payload["timer_id"] == set.payload["timer_id"])
        .unwrap_or_else(|| panic!("the deadline's timer did not fire: {:?}", types(&ev)));
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1, "{:?}", types(&ev));
    assert!(rejected[0].seq > fired.seq);
    assert_eq!(rejected[0].payload["by"], "policy");
    let reason = rejected[0].payload["reason"].as_str().unwrap();
    assert_eq!(
        reason, "no answer from the human within 0.0025 hours (D-109)",
        "the reason gives today's setting, not the {SET_S} s the timer was set for"
    );
}
