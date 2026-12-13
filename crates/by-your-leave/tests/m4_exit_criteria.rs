//! M4 exit criteria (`docs/ROADMAP.md`): a checker on a second model, the
//! revise loop, the clock and its deadlines, budgets, and a kernel that a
//! failing role, model or tool cannot stop. These run the real binaries, with
//! scripted models and tools. The run on local models is in
//! `model_contract.rs`, on request. Windows only until the Linux sandbox
//! exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, GoalId};
use by_your_leave::protocol::human::{EscalationView, HumanRequest, HumanResponse};
use by_your_leave::state::GoalStatus;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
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

fn scripted_binding(model: &str, rules: Value) -> Value {
    json!({
        "adapter": "scripted",
        "settings": { "model": model, "rules": rules },
        "price": { "input_micros_per_mtok": 1_000_000, "output_micros_per_mtok": 1_000_000 }
    })
}

fn tool(name: &str) -> Value {
    json!({
        "name": name,
        "description": format!("test tool {name}"),
        "input_schema": { "type": "object" },
        "class": 0,
        "class_from_arguments": false,
        "undo": null,
        "undo_window_s": null,
        "cost_estimate_micros": 0,
        "simulator": false
    })
}

/// A doer on `scripted-a` and, if `checker_rules` is given, a checker of it on
/// `scripted-b`. Scripted tools `t.ok`, `t.crash`, `t.hang`, `t.publish`.
fn config_json(root: &Path, doer_rules: Value, checker_rules: Option<Value>) -> Value {
    let tools = root.join("tools");
    std::fs::create_dir_all(tools.join("scripted")).unwrap();
    // Class 2, which escalates at the default threshold; class 3 is
    // rejected until approvals are signed (D-58).
    let mut publish = tool("t.publish");
    publish["class"] = json!(2);
    std::fs::write(
        tools.join("scripted").join("tool.json"),
        json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [tool("t.ok"), tool("t.crash"), tool("t.hang"), publish]
        })
        .to_string(),
    )
    .unwrap();
    let mut roles = vec![json!({
        "name": "doer",
        "subscribes": ["goal.submitted"],
        "model": "a",
        "instructions": "Do the goal.",
        "output_schema": {
            "type": "object",
            "properties": { "summary": { "type": "string" }, "draft": { "type": "string" } },
            "required": ["summary"]
        },
        "tools": ["t.ok", "t.crash", "t.hang", "t.publish"]
    })];
    let mut models = json!({ "a": scripted_binding("scripted-a", doer_rules) });
    if let Some(rules) = checker_rules {
        roles.push(json!({
            "name": "checker",
            "checks": "doer",
            "model": "b",
            "instructions": "Check the work."
        }));
        models["b"] = scripted_binding("scripted-b", rules);
    }
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models,
        "tool_dirs": [tools],
        "tool_settings": { "scripted": {
            "crash": { "t.crash": true },
            "sleep_ms": { "t.hang": 120000 }
        } },
        "roles": roles
    })
}

fn open_json(dir: &Path, cfg: Value) -> Kernel {
    Kernel::open(dir, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn work(summary: &str, draft: &str) -> String {
    json!({ "work": { "summary": summary, "draft": draft } }).to_string()
}

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": {} } }).to_string()
}

fn verdict(passed: bool, reasons: &[&str]) -> String {
    json!({ "work": { "passed": passed, "reasons": reasons } }).to_string()
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

/// The workflow's events, without the deadline timers each step sets, and
/// without what M8 adds to every workflow: each invocation's recorded input
/// and the sample of actions shown to the human (`m8_exit_criteria.rs`).
fn types(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .map(|e| e.event_type.as_str())
        .filter(|t| !["timer.set", "role.started", "review.sampled"].contains(t))
        .collect()
}

fn status(k: &Kernel, goal: GoalId) -> GoalStatus {
    k.state().goals[&goal].status.clone()
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn set_policy(k: &mut Kernel, key: &str, value: Value) {
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: key.into(),
        value,
        pack: None,
        global: false,
    }));
}

// ---------------------------------------------------------------------------
// 1. A doer on one model and a checker on another complete a fail, revise,
//    pass cycle. [FR-ROLE-7, FR-MOD-2, D-13]
// ---------------------------------------------------------------------------

#[test]
fn a_doer_and_a_checker_on_different_models_complete_a_fail_revise_pass_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let doer = json!([
        { "when_contains": "failed that work", "text": work("second try", "v2") },
        { "text": work("first try", "v1") }
    ]);
    let checker = json!([
        { "when_contains": "\"draft\": \"v2\"", "text": verdict(true, &[]) },
        { "text": verdict(false, &["the draft is too short"]) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config_json(dir.path(), doer, Some(checker)),
    );
    let goal = k.submit_goal("Write the draft").unwrap();
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, goal);
    assert_eq!(
        types(&ev),
        [
            "goal.submitted",
            "role.invoked",
            "model.called",
            "work.produced",
            "role.invoked",
            "model.called",
            "check.failed",
            "role.invoked",
            "model.called",
            "work.produced",
            "role.invoked",
            "model.called",
            "check.passed",
            "goal.completed"
        ]
    );
    // Doer and checker ran on different models.
    let models: Vec<&str> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .map(|e| e.payload["model"].as_str().unwrap())
        .collect();
    assert_eq!(
        models,
        ["scripted-a", "scripted-b", "scripted-a", "scripted-b"]
    );
    // The verdicts are the checker's own proposals.
    let failed = ev.iter().find(|e| e.event_type == "check.failed").unwrap();
    assert!(matches!(&failed.actor, Actor::Role { name, .. } if name == "checker"));
    assert_eq!(failed.payload["reason"], "the draft is too short");
    // The revision saw the failure; the second check saw the revision.
    let revise_request = model_request(&k, &ev, 2);
    assert!(revise_request.contains("the draft is too short"));
    assert!(model_request(&k, &ev, 3).contains("\\\"draft\\\": \\\"v2\\\""));
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    assert!(k.goal_finished(goal));
    // The result of a checked goal is the work that passed.
    let (_, output) = k.goal_result(goal).unwrap().unwrap();
    assert_eq!(output.unwrap()["draft"], "v2");
    // No warning: the models differ.
    assert!(k.state().warnings.is_empty());
}

/// The request of the `n`th model call in `events`, as text.
fn model_request(k: &Kernel, events: &[Event], n: usize) -> String {
    let call = events
        .iter()
        .filter(|e| e.event_type == "model.called")
        .nth(n)
        .unwrap();
    k.log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------
// 3. Binding doer and checker to the same model logs a warning. [FR-ROLE-7]
// ---------------------------------------------------------------------------

#[test]
fn binding_doer_and_checker_to_the_same_model_logs_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config_json(
        dir.path(),
        json!([{ "text": work("w", "v1") }]),
        Some(json!([{ "text": verdict(true, &[]) }])),
    );
    cfg["models"]["b"]["settings"]["model"] = json!("scripted-a");
    let data = dir.path().join("data");
    let k = open_json(&data, cfg.clone());
    let warnings: Vec<Event> = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "config.warning")
        .collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].payload["code"], "checker_same_model");
    assert!(
        warnings[0].payload["message"]
            .as_str()
            .unwrap()
            .contains("scripted-a")
    );
    drop(k);
    // Logged once, not at every start.
    let k = open_json(&data, cfg);
    let n = k
        .log()
        .read_all()
        .unwrap()
        .iter()
        .filter(|e| e.event_type == "config.warning")
        .count();
    assert_eq!(n, 1);
}

// ---------------------------------------------------------------------------
// 4. A role that never returns produces task.timed_out with no polling
//    anywhere. [FR-DSP-3, NFR-REL-2, invariant 11]
// ---------------------------------------------------------------------------

#[test]
fn a_role_that_never_returns_times_out_with_no_polling() {
    let dir = tempfile::tempdir().unwrap();
    // The first attempt's model never answers; the retry does.
    let doer = json!([
        { "when_contains": "did not finish within", "text": work("done", "v1") },
        { "sleep_ms": 600000, "text": work("never", "v0") }
    ]);
    let mut cfg = config_json(dir.path(), doer, None);
    cfg["deadlines"] = json!({ "invocation_s": 2 });
    let mut k = open_json(&dir.path().join("data"), cfg);
    let goal = k.submit_goal("Anything").unwrap();
    let started = Instant::now();
    k.run_until_idle().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(40),
        "{:?}",
        started.elapsed()
    );

    let ev = goal_events(&k, goal);
    let seen = types(&ev);
    assert!(timed_out_in_order(&seen), "{seen:?}");
    // The timeout is a timer from the clock: set with the invocation, fired
    // by the clock, and the timeout names that timer.
    let set = ev.iter().find(|e| e.event_type == "timer.set").unwrap();
    assert_eq!(set.payload["purpose"], "invocation.timeout");
    assert_eq!(set.caused_by, Some(ev[1].id));
    let fired = ev.iter().find(|e| e.event_type == "timer.fired").unwrap();
    let timed_out = ev
        .iter()
        .find(|e| e.event_type == "task.timed_out")
        .unwrap();
    assert_eq!(fired.caused_by, Some(set.id));
    assert_eq!(timed_out.caused_by, Some(fired.id));
    assert_eq!(timed_out.payload["timer_id"], set.payload["timer_id"]);
    // Nothing polled: the one wake-up from outside is the clock's timer.
    assert_eq!(k.metrics().snapshot().2, 1);
    assert!(matches!(status(&k, goal), GoalStatus::Produced { .. }));
}

/// The events of a goal whose first attempt never answers, in order: the
/// first attempt is ended by its timer and the retry hands in work. Whether
/// the first attempt's model request was logged before the deadline is the
/// machine's speed, not what is proved, so that one `model.called` may be
/// there or not (D-98); every other event must be, exactly.
fn timed_out_in_order(seen: &[&str]) -> bool {
    const AFTER: [&str; 6] = [
        "timer.fired",
        "task.timed_out",
        "role.output_rejected",
        "role.invoked",
        "model.called",
        "work.produced",
    ];
    let rest = match seen {
        ["goal.submitted", "role.invoked", "model.called", rest @ ..] => rest,
        ["goal.submitted", "role.invoked", rest @ ..] => rest,
        _ => return false,
    };
    rest == AFTER
}

/// D-98: the order check holds with the first attempt's `model.called`
/// present and with it absent, and with nothing else.
#[test]
fn the_timeout_order_does_not_depend_on_the_machines_speed() {
    let full = [
        "goal.submitted",
        "role.invoked",
        "model.called",
        "timer.fired",
        "task.timed_out",
        "role.output_rejected",
        "role.invoked",
        "model.called",
        "work.produced",
    ];
    assert!(timed_out_in_order(&full));
    let without: Vec<&str> = full
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 2)
        .map(|(_, t)| *t)
        .collect();
    assert!(timed_out_in_order(&without));
    // Any other event missing, or two out of order, fails it.
    for base in [&full[..], &without[..]] {
        for i in 0..base.len() {
            let mut missing = base.to_vec();
            let gone = missing.remove(i);
            let only_first_call = base.len() == full.len() && i == 2;
            if !only_first_call {
                assert!(!timed_out_in_order(&missing), "{gone} missing passed");
            }
        }
        for i in 0..base.len() - 1 {
            if base[i] == base[i + 1] {
                continue;
            }
            let mut swapped = base.to_vec();
            swapped.swap(i, i + 1);
            assert!(!timed_out_in_order(&swapped), "{swapped:?} passed");
        }
    }
}

// ---------------------------------------------------------------------------
// 5. A budget of zero refuses the next model call and logs why.
//    [FR-MOD-5, FR-POL-3, D-35]
// ---------------------------------------------------------------------------

#[test]
fn a_budget_of_zero_refuses_the_next_model_call_and_logs_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open_json(
        &dir.path().join("data"),
        config_json(
            dir.path(),
            json!([
                { "when_contains": "Outcome:", "text": work("done", "v1") },
                { "when_contains": "goal-act", "text": act("t.ok") },
                { "text": work("done", "v1") }
            ]),
            Some(json!([{ "text": verdict(true, &[]) }])),
        ),
    );

    // Spend budget zero: the first call is refused, and the work waits for
    // the human with the reason (B-84). No model is called.
    set_policy(&mut k, "budget.spend_micros", json!(0));
    let zero = k.submit_goal("goal-spend").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, zero);
    assert_eq!(
        types(&ev),
        ["goal.submitted", "role.invoked", "escalation.raised"]
    );
    let held = ev
        .iter()
        .rfind(|e| e.event_type == "escalation.raised")
        .unwrap();
    let reason = held.payload["hold"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("model call refused") && reason.contains("spend budget"),
        "{reason}"
    );
    assert_eq!(held.payload["options"], json!(["continue", "stop"]));
    assert_eq!(k.metrics().snapshot().1, 0, "no model was called");
    assert!(!status(&k, zero).is_final());
    // `continue` is refused while the budget still refuses; `stop` ends it.
    let still = k.handle_human(answer(held, "continue"));
    assert!(
        matches!(&still, HumanResponse::Error { message } if message.contains("still refuses")),
        "{still:?}"
    );
    ok(k.handle_human(answer(held, "stop")));
    k.run_until_idle().unwrap();
    assert!(
        matches!(status(&k, zero), GoalStatus::Failed { reason } if reason.contains("stopped")),
        "{:?}",
        status(&k, zero)
    );

    // A call budget of one: the doer's call is made, the checker's is
    // refused and waits; raised, the work continues and the goal completes.
    set_policy(&mut k, "budget.spend_micros", json!(1_000_000));
    set_policy(&mut k, "budget.model_calls", json!(1));
    let one = k.submit_goal("goal-calls").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, one);
    assert_eq!(
        types(&ev),
        [
            "goal.submitted",
            "role.invoked",
            "model.called",
            "work.produced",
            "role.invoked",
            "escalation.raised"
        ]
    );
    let held = ev
        .iter()
        .rfind(|e| e.event_type == "escalation.raised")
        .unwrap();
    assert!(
        held.payload["hold"]["reason"]
            .as_str()
            .unwrap()
            .contains("1 model calls")
    );
    set_policy(&mut k, "budget.model_calls", json!(40));
    ok(k.handle_human(answer(held, "continue")));
    k.run_until_idle().unwrap();
    assert!(
        matches!(status(&k, one), GoalStatus::Completed { .. }),
        "{:?}",
        status(&k, one)
    );

    // An action budget of zero: the action is refused, and the work waits.
    set_policy(&mut k, "budget.actions", json!(0));
    let acts = k.submit_goal("goal-act").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, acts);
    let rejected = ev
        .iter()
        .find(|e| e.event_type == "action.rejected")
        .unwrap();
    assert!(
        rejected.payload["reason"]
            .as_str()
            .unwrap()
            .contains("0 actions")
    );
    assert!(!types(&ev).contains(&"action.executed"));
    let held = ev
        .iter()
        .rfind(|e| e.event_type == "escalation.raised")
        .unwrap();
    assert!(
        held.payload["hold"]["reason"]
            .as_str()
            .unwrap()
            .contains("0 actions")
    );
    let view = k.escalation_view(held.id).unwrap();
    assert_eq!(view.kind, "budget");

    // The budgets are policy, set by the human and logged.
    let changes = k
        .log()
        .read_all()
        .unwrap()
        .iter()
        .filter(|e| e.event_type == "policy.changed")
        .count();
    assert_eq!(changes, 5);
}

/// The human's answer to an escalation.
fn answer(escalation: &Event, answer: &str) -> HumanRequest {
    HumanRequest::Answer {
        escalation: escalation.id.to_string(),
        answer: answer.into(),
        note: None,
    }
}

// ---------------------------------------------------------------------------
// 6. A failing tool or model error does not stop the kernel. [NFR-REL-2]
// ---------------------------------------------------------------------------

#[test]
fn a_failing_tool_or_model_does_not_stop_the_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let doer = json!([
        { "when_contains": "goal-model-crash", "crash": true },
        { "when_contains": "Outcome:", "text": work("carried on", "v1") },
        { "when_contains": "goal-tool-crash", "text": act("t.crash") },
        { "when_contains": "goal-tool-hang", "text": act("t.hang") },
        { "text": work("fine", "v1") }
    ]);
    let mut cfg = config_json(dir.path(), doer, None);
    cfg["deadlines"] = json!({ "action_s": 2 });
    let mut k = open_json(&dir.path().join("data"), cfg);
    let model_crash = k.submit_goal("goal-model-crash").unwrap();
    let tool_crash = k.submit_goal("goal-tool-crash").unwrap();
    let tool_hang = k.submit_goal("goal-tool-hang").unwrap();
    let healthy = k.submit_goal("goal-healthy").unwrap();
    let started = Instant::now();
    k.run_until_idle().expect("the kernel kept running");
    assert!(started.elapsed() < Duration::from_secs(60));

    // A model that dies: logged, retried, then the goal fails on its own.
    let ev = goal_events(&k, model_crash);
    let called = ev.iter().find(|e| e.event_type == "model.called").unwrap();
    assert!(
        called.payload["error"]
            .as_str()
            .unwrap()
            .contains("without a reply")
    );
    assert!(matches!(status(&k, model_crash), GoalStatus::Failed { .. }));

    // A tool that dies: the action failed, and the role carried on.
    let ev = goal_events(&k, tool_crash);
    assert!(types(&ev).contains(&"action.failed"));
    assert!(matches!(
        status(&k, tool_crash),
        GoalStatus::Produced { .. }
    ));

    // A tool that hangs: stopped at its deadline by the clock.
    let ev = goal_events(&k, tool_hang);
    let t = types(&ev);
    let pos = |x: &str| t.iter().position(|y| *y == x).unwrap();
    assert!(pos("timer.fired") < pos("task.timed_out"));
    assert!(pos("task.timed_out") < pos("action.failed"));
    let failed = ev.iter().find(|e| e.event_type == "action.failed").unwrap();
    assert!(
        failed.payload["error"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
    assert!(matches!(status(&k, tool_hang), GoalStatus::Produced { .. }));

    // And the rest of the work went on.
    assert!(matches!(status(&k, healthy), GoalStatus::Produced { .. }));
}

// ---------------------------------------------------------------------------
// D-36: three failed checks go to the human; an unanswered escalation is
// rejected at its deadline; timers survive a restart.
// ---------------------------------------------------------------------------

#[test]
fn work_that_keeps_failing_its_check_goes_to_the_human() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open_json(
        &dir.path().join("data"),
        config_json(
            dir.path(),
            json!([{ "text": work("try", "v1") }]),
            Some(json!([{ "text": verdict(false, &["still wrong"]) }])),
        ),
    );
    let approve = k.submit_goal("goal-approve").unwrap();
    let reject = k.submit_goal("goal-reject").unwrap();
    k.run_until_idle().unwrap();

    for g in [approve, reject] {
        let ev = goal_events(&k, g);
        let failed = types(&ev).iter().filter(|t| **t == "check.failed").count();
        assert_eq!(failed, 3, "three checks, then the human");
        assert_eq!(types(&ev).last(), Some(&"escalation.raised"));
        assert_eq!(ev.last().unwrap().actor, Actor::Kernel);
    }
    let waiting: Vec<EscalationView> =
        serde_json::from_value(ok(k.handle_human(HumanRequest::Escalations))).unwrap();
    assert_eq!(waiting.len(), 2);
    assert!(waiting.iter().all(|v| v.kind == "review"
        && !v.question.contains("still wrong")
        && v.quoted.iter().any(|q| q.contains("still wrong"))));
    for (view, answer) in waiting.iter().zip(["approve", "reject"]) {
        ok(k.handle_human(HumanRequest::Answer {
            escalation: view.id.clone(),
            answer: answer.into(),
            note: None,
        }));
    }
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, approve), GoalStatus::Completed { .. }));
    assert!(matches!(status(&k, reject), GoalStatus::Failed { .. }));
}

#[test]
fn an_escalation_unanswered_by_its_deadline_is_rejected_even_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let doer = json!([
        { "when_contains": "Outcome:", "text": work("gave up on publishing", "v1") },
        { "when_contains": "goal-publish", "text": act("t.publish") },
        { "text": r#"{"question": {"text": "Which one?", "options": ["a", "b"]}}"# }
    ]);
    let mut cfg = config_json(dir.path(), doer, None);
    cfg["deadlines"] = json!({ "escalation_s": 3 });

    // Both escalate, then the kernel stops before anyone answers.
    let mut k = open_json(&data, cfg.clone());
    let publish = k.submit_goal("goal-publish").unwrap();
    let question = k.submit_goal("goal-question").unwrap();
    k.run_until_idle().unwrap();
    assert_eq!(k.state().pending_escalations().len(), 2);
    drop(k);

    // A new kernel re-arms the deadlines from the log, and they fire.
    let mut k = open_json(&data, cfg);
    let worker = std::thread::spawn(move || {
        k.serve(|k| k.goal_finished(publish) && k.goal_finished(question))
            .unwrap();
        k
    });
    let started = Instant::now();
    let k = loop {
        if worker.is_finished() {
            break worker.join().unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "deadlines did not fire"
        );
        std::thread::sleep(Duration::from_millis(100));
    };

    let ev = goal_events(&k, publish);
    let rejected = ev
        .iter()
        .find(|e| e.event_type == "action.rejected")
        .unwrap();
    assert_eq!(rejected.payload["by"], "policy");
    assert!(
        rejected.payload["reason"]
            .as_str()
            .unwrap()
            .contains("no answer")
    );
    let fired = ev.iter().find(|e| e.event_type == "timer.fired").unwrap();
    assert_eq!(rejected.caused_by, Some(fired.id));
    // D-109: the action's line of work fails, rather than its role going on.
    // This action is in no task, so the goal fails.
    assert!(
        matches!(status(&k, publish), GoalStatus::Failed { reason } if reason.contains("no answer"))
    );
    assert!(!types(&ev).contains(&"work.produced"));

    let ev = goal_events(&k, question);
    assert!(
        matches!(status(&k, question), GoalStatus::Failed { reason } if reason.contains("no answer"))
    );
    assert!(types(&ev).contains(&"timer.fired"));
}

// ---------------------------------------------------------------------------
// D-37: a service an adapter needs starts with the kernel, only if a role
// uses that adapter, and stops with it, children included.
// ---------------------------------------------------------------------------

/// Process ids whose command line contains `marker`.
fn processes_with(marker: &str) -> Vec<u32> {
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!(
                "Get-CimInstance Win32_Process | Where-Object {{ $_.CommandLine -like '*{marker}*' -and $_.Name -ne 'powershell.exe' }} | ForEach-Object {{ $_.ProcessId }}"
            ),
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

#[test]
fn a_needed_service_starts_with_the_kernel_and_stops_with_it() {
    let dir = tempfile::tempdir().unwrap();
    // A stand-in for a model server: a shell that starts a long-running child.
    let marker = format!("127.0.{}.{}", std::process::id() % 250, 7);
    let mut cfg = config_json(dir.path(), json!([{ "text": work("w", "v1") }]), None);
    cfg["services"] = json!({
        "server": { "command": "cmd.exe", "args": ["/c", "ping", "-n", "600", marker], "env": { "SERVER_MODE": "test" } }
    });
    cfg["adapters"]["scripted"]["needs"] = json!(["server"]);
    let k = open_json(&dir.path().join("data"), cfg.clone());
    let started = k.services_started();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, "server");
    let running = processes_with(&marker);
    assert!(
        running.len() >= 2,
        "the service and its child run: {running:?}"
    );
    drop(k);
    assert!(
        processes_with(&marker).is_empty(),
        "the service and its child stop with the kernel"
    );

    // No role uses an adapter that needs it: not started.
    cfg["adapters"]["other"] =
        json!({ "command": bin("byleave-model-scripted"), "needs": ["server"] });
    cfg["adapters"]["scripted"]["needs"] = json!([]);
    let k = open_json(&dir.path().join("data2"), cfg);
    assert!(k.services_started().is_empty());
    assert!(processes_with(&marker).is_empty());
}
