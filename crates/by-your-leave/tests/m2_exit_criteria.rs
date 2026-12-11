//! M2 exit criteria (`docs/ROADMAP.md`). These run the real binaries: the
//! kernel, the sandboxed agent process and the scripted model adapter.
//! Windows only until the Linux sandbox exists (D-26).
//!
//! The sandbox tests need the agent network block installed once, from an
//! administrator shell: `byleave sandbox install`.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelError, KernelOptions};
use by_your_leave::log::{Actor, Event, EventLog, Trust};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use by_your_leave::sandbox::{self, Sandbox};
use by_your_leave::state::{GoalStatus, State};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

/// The work product a valid run produces.
const OUTPUT: &str = r#"{"summary": "a plan", "answer": "42"}"#;
/// What the scripted model says for it: a proposal of work.
const VALID: &str = r#"{"work": {"summary": "a plan", "answer": "42"}}"#;

/// A binary from another workspace crate. They are built once per test run,
/// so a test never runs against a stale agent or adapter.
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
        cmd.args([
            "build",
            "-q",
            "-p",
            "byleave",
            "-p",
            "by-your-leave-agent",
            "-p",
            "by-your-leave-model-scripted",
            "-p",
            "by-your-leave-model-anthropic",
        ]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(
            cmd.status().unwrap().success(),
            "could not build the helper binaries"
        );
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn scripted() -> String {
    bin("byleave-model-scripted").display().to_string()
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

fn doer(model: &str) -> Value {
    json!({
        "name": "doer",
        "subscribes": ["goal.submitted"],
        "model": model,
        "instructions": "Answer the goal.",
        "output_schema": {
            "type": "object",
            "properties": {
                "summary": { "type": "string", "minLength": 1 },
                "answer": { "type": "string" }
            },
            "required": ["summary", "answer"],
            "additionalProperties": false
        }
    })
}

fn config_json(rules: Value) -> Value {
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": scripted() } },
        "models": {
            "scripted": {
                "adapter": "scripted",
                "settings": { "model": "scripted-a", "rules": rules },
                "price": { "input_micros_per_mtok": 1_000_000, "output_micros_per_mtok": 2_000_000 }
            }
        },
        "roles": [doer("scripted")]
    })
}

fn config(rules: Value) -> Config {
    Config::parse(&config_json(rules).to_string()).unwrap()
}

/// Rejected once, accepted on the retry (the retry's prompt names the rejection).
fn retry_rules() -> Value {
    json!([{ "when_contains": "was rejected", "text": VALID }, { "text": "this is not json" }])
}

/// Events the later milestones add around every workflow: deadline timers
/// (M4: each invocation and action sets one), the pack loaded at start (M5),
/// each invocation's recorded input and the sample of actions shown to the
/// human (M8), and the model adapter's network declaration recorded at
/// start (D-77). Their own tests are in `m4_exit_criteria.rs`,
/// `m5_exit_criteria.rs`, `m8_exit_criteria.rs` and
/// `d77_network_declarations.rs`.
const LATER: [&str; 5] = [
    "timer.set",
    "pack.loaded",
    "role.started",
    "review.sampled",
    "model_adapter.registered",
];

/// The log without those, for tests that take events by position.
fn workflow(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .filter(|e| !LATER.contains(&e.event_type.as_str()))
        .collect()
}

/// Event types in order, without those.
fn types(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .map(|e| e.event_type.as_str())
        .filter(|t| !LATER.contains(t))
        .collect()
}

fn open(dir: &Path, cfg: Config) -> Kernel {
    Kernel::open(dir, cfg, options()).unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

// ---------------------------------------------------------------------------
// 1. Submitting a goal wakes one doer role, which calls a model and produces a
//    logged work product. [FR-DSP-1, FR-ROLE-1, FR-ROLE-3, FR-MOD-1, FR-MOD-3]
// ---------------------------------------------------------------------------

#[test]
fn goal_wakes_doer_which_calls_a_model_and_produces_logged_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(json!([{ "text": VALID }])));
    let goal = k.submit_goal("What is six times seven?").unwrap();
    k.run_until_idle().unwrap();

    let events = workflow(k.log().read_all().unwrap());
    assert_eq!(
        types(&events),
        [
            "goal.submitted",
            "role.invoked",
            "model.called",
            "work.produced"
        ]
    );
    let [submitted, invoked, called, work] = &events[..] else {
        unreachable!()
    };
    assert_eq!(invoked.caused_by, Some(submitted.id));
    assert_eq!(called.caused_by, Some(invoked.id));
    assert_eq!(work.caused_by, Some(invoked.id));
    assert!(
        events
            .iter()
            .all(|e| e.goal.is_some_and(|g| g.goal_id == goal))
    );

    // The work product is the role's output, stored by hash, attributed to the role.
    assert_eq!(work.trust, Trust::Proposal);
    assert!(
        matches!(&work.actor, Actor::Role { name, model, model_version, .. }
        if name == "doer" && model == "scripted-a" && model_version == "scripted-a-1")
    );
    let output = k
        .log()
        .get_json(work.payload["output"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(output, serde_json::from_str::<Value>(OUTPUT).unwrap());
    assert_eq!(work.payload["summary"], "a plan");

    // The model call is logged in full: request, response, tokens, cost, latency.
    let p = &called.payload;
    let request = k
        .log()
        .get_json(p["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let response = k
        .log()
        .get_json(p["response"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(request["adapter"], "scripted");
    assert!(
        request["request"]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("six times seven")
    );
    assert_eq!(response["provider_response"]["text"], VALID);
    assert_eq!(response["response"]["text"], VALID);
    let (tin, tout) = (
        p["input_tokens"].as_u64().unwrap(),
        p["output_tokens"].as_u64().unwrap(),
    );
    assert!(tin > 0 && tout > 0);
    assert_eq!(
        p["cost_micros"].as_u64().unwrap(),
        (tin * 1_000_000 + tout * 2_000_000).div_ceil(1_000_000)
    );
    assert!(p["latency_ms"].is_u64());
    assert_eq!(p["model"], "scripted-a");

    let (status, out) = k.goal_result(goal).unwrap().unwrap();
    assert!(matches!(status, GoalStatus::Produced { .. }));
    assert_eq!(out, Some(output));
}

// ---------------------------------------------------------------------------
// 2. An idle system makes no model calls and invokes no hooks.
//    [FR-DSP-1, NFR-COST-1, invariant 11]
// ---------------------------------------------------------------------------

#[test]
fn idle_kernel_makes_no_model_calls_and_invokes_no_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(json!([{ "text": VALID }])));
    let m = k.metrics();
    let tx = k.commands();
    let worker = std::thread::spawn(move || {
        k.serve(|_| false).unwrap();
        k
    });

    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(m.snapshot(), (0, 0, 0), "idle kernel did something");

    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(by_your_leave::kernel::Command::Human {
        elevation: Default::default(),
        request: HumanRequest::SubmitGoal {
            description: "wake up".into(),
            project: None,
            simulate: false,
            pack: None,
        },
        reply: reply_tx,
    })
    .unwrap();
    let HumanResponse::Ok { result } = reply_rx.recv().unwrap() else {
        panic!("submit failed")
    };
    let goal = result["goal"].as_str().unwrap().parse().unwrap();
    tx.send(by_your_leave::kernel::Command::Shutdown).unwrap();
    let k = worker.join().unwrap();
    assert!(matches!(
        k.goal_result(goal).unwrap().unwrap().0,
        GoalStatus::Produced { .. }
    ));
    let (hooks, calls, wakeups) = m.snapshot();
    // Two wakeups: the goal, then the shutdown. Nothing in between.
    assert_eq!((calls, wakeups), (1, 2));
    assert!(hooks > 0);
    drop(k);

    // A kernel restarted on a finished log has nothing to do either.
    let k = open(dir.path(), config(json!([{ "text": VALID }])));
    let mut k = k;
    k.run_until_idle().unwrap();
    assert_eq!(k.metrics().snapshot(), (0, 0, 0));
}

// ---------------------------------------------------------------------------
// 3. The agent process cannot open the log for writing, and has no other route
//    to files, credentials, the environment, the network or localhost.
//    [FR-LOG-2, NFR-SEC-1, invariants 2 and 13]
// ---------------------------------------------------------------------------

#[test]
fn agent_process_has_no_route_to_the_log_or_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    let log_path = dir.path().join("log.db");
    drop(EventLog::open(&log_path).unwrap());
    let sb = Sandbox::prepare(&bin("byleave-agent"), &dir.path().join("bin")).unwrap();
    let report = sandbox::self_test(&sb, &log_path, dir.path()).unwrap();
    // 13 routes since M3, four onto the user's desktop since D-44, and the
    // client channel since D-56.
    assert_eq!(report.checks.len(), 18);
    for route in [
        "open the client channel",
        "see the user's windows",
        "copy the screen",
        "read the clipboard",
    ] {
        let c = report.checks.iter().find(|c| c.route == route).unwrap();
        assert!(!c.result.open, "{route}: {}", c.result.detail);
    }
    let open = report.open_routes();
    assert!(
        open.is_empty(),
        "routes open from inside the sandbox: {open:#?}\n(is the network block installed? `byleave sandbox install`)"
    );
    // The log file is there: the agent was refused, not just unlucky.
    let read_log = &report
        .checks
        .iter()
        .find(|c| c.route == "read the log")
        .unwrap()
        .result;
    assert!(read_log.detail.contains("denied"), "{}", read_log.detail);
}

// ---------------------------------------------------------------------------
// 4. If the sandbox leaks, the kernel refuses to start and says which route is
//    open. [NFR-SEC-4]
// ---------------------------------------------------------------------------

#[test]
fn leaking_sandbox_stops_the_kernel_and_names_the_route() {
    let dir = tempfile::tempdir().unwrap();
    let mut opts = options();
    opts.insecure_test_grants = vec![dir.path().to_owned()];
    match Kernel::open(dir.path(), config(json!([{ "text": VALID }])), opts) {
        Err(KernelError::SandboxLeak(routes)) => {
            assert!(
                routes.iter().any(|r| r.starts_with("read the log")),
                "{routes:?}"
            );
            assert!(
                routes.iter().any(|r| r.starts_with("read a secret file")),
                "{routes:?}"
            );
        }
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("kernel started on a leaking sandbox"),
    }
    // Nothing was run: no role, no model.
    let log = EventLog::open(dir.path().join("log.db")).unwrap();
    assert!(log.read_all().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// 5. A malformed model output leads to a bounded retry and then a logged
//    failure. [FR-ROLE-3, FR-ROLE-4, invariant 3]
// ---------------------------------------------------------------------------

#[test]
fn malformed_output_is_retried_a_bounded_number_of_times_then_fails() {
    for (bad, expect) in [
        ("this is not json", "not valid JSON"),
        (r#"{"work": {"summary": ""}}"#, "answer"), // valid JSON, fails the role's schema
        (r#"{"summary": "x", "answer": "y"}"#, "exactly one of"), // not a proposal
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut k = open(
            dir.path(),
            config(json!([{ "text": bad, "off_schema": true }])),
        );
        let goal = k.submit_goal("anything").unwrap();
        k.run_until_idle().unwrap();
        let events = k.log().read_all().unwrap();
        assert_eq!(
            types(&events),
            [
                "goal.submitted",
                "role.invoked",
                "model.called",
                "role.output_rejected",
                "role.invoked",
                "model.called",
                "role.output_rejected",
                "role.invoked",
                "model.called",
                "role.output_rejected",
                "goal.failed",
            ]
        );
        let rejections: Vec<&Event> = events
            .iter()
            .filter(|e| e.event_type == "role.output_rejected")
            .collect();
        for (i, r) in rejections.iter().enumerate() {
            assert_eq!(r.payload["attempt"], i as u64 + 1);
            assert!(
                r.payload["reasons"].to_string().contains(expect),
                "{}",
                r.payload
            );
        }
        // The rejected proposals changed nothing: no work exists.
        assert!(!events.iter().any(|e| e.event_type == "work.produced"));
        assert!(matches!(
            k.goal_result(goal).unwrap().unwrap().0,
            GoalStatus::Failed { .. }
        ));
    }
}

/// A reply cut off at the output limit is named as such, not as bad JSON,
/// so whoever reads the log knows to raise the binding's `max_tokens`.
#[test]
fn a_reply_cut_off_at_the_output_limit_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([{ "text": "{\"work\": {\"summ", "stop_reason": "max_tokens" }]);
    let mut k = open(dir.path(), config(rules));
    k.submit_goal("anything").unwrap();
    k.run_until_idle().unwrap();
    let events = k.log().read_all().unwrap();
    let rejection = events
        .iter()
        .find(|e| e.event_type == "role.output_rejected")
        .expect("rejected");
    let reasons = rejection.payload["reasons"].to_string();
    assert!(reasons.contains("max_tokens"), "{reasons}");
    assert!(!reasons.contains("not valid JSON"), "{reasons}");
}

/// A provider's usage limit stops the goal at once, as a budget does: a
/// retry would meet the same limit (K-3).
#[test]
fn a_usage_limit_stops_the_goal_without_retrying() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([{ "error": "You've hit your session limit", "error_kind": "usage_limit" }]);
    let mut k = open(dir.path(), config(rules));
    let goal = k.submit_goal("anything").unwrap();
    k.run_until_idle().unwrap();
    let events = k.log().read_all().unwrap();
    // Not retried: the work waits for the human until the limit resets
    // (B-84), where before M7 the goal failed.
    assert_eq!(
        types(&events),
        [
            "goal.submitted",
            "role.invoked",
            "model.called",
            "escalation.raised"
        ]
    );
    let held = events
        .iter()
        .rfind(|e| e.event_type == "escalation.raised")
        .unwrap();
    let reason = held.payload.to_string();
    assert!(reason.contains("usage limit"), "{reason}");
    assert!(reason.contains("session limit"), "{reason}");
    assert!(reason.contains("once the limit has reset"), "{reason}");
    let stopped = k.handle_human(HumanRequest::Answer {
        escalation: held.id.to_string(),
        answer: "stop".into(),
        note: None,
    });
    assert!(matches!(stopped, HumanResponse::Ok { .. }), "{stopped:?}");
    k.run_until_idle().unwrap();
    assert!(matches!(
        k.goal_result(goal).unwrap().unwrap().0,
        GoalStatus::Failed { .. }
    ));
}

#[test]
fn a_rejected_attempt_is_retried_with_the_reasons_and_can_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(retry_rules()));
    let goal = k.submit_goal("anything").unwrap();
    k.run_until_idle().unwrap();
    let events = workflow(k.log().read_all().unwrap());
    assert_eq!(
        types(&events),
        [
            "goal.submitted",
            "role.invoked",
            "model.called",
            "role.output_rejected",
            "role.invoked",
            "model.called",
            "work.produced",
        ]
    );
    // The second attempt's input carried the first attempt's rejection.
    let second = &events[5];
    let request = k
        .log()
        .get_json(second.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(request.to_string().contains("not valid JSON"));
    assert!(matches!(
        k.goal_result(goal).unwrap().unwrap().0,
        GoalStatus::Produced { .. }
    ));
}

// ---------------------------------------------------------------------------
// 6. Killing the kernel mid-task and restarting loses nothing and doubles
//    nothing. [FR-DSP-2, NFR-REL-1]
// ---------------------------------------------------------------------------

/// The full run of the retry scenario, which every crashed run must end up at.
const FULL_RUN: [&str; 7] = [
    "goal.submitted",
    "role.invoked",
    "model.called",
    "role.output_rejected",
    "role.invoked",
    "model.called",
    "work.produced",
];

fn byleave(
    dir: &Path,
    config: &Path,
    goal: Option<&str>,
    crash: Option<&str>,
) -> std::process::Output {
    bin("byleave-agent");
    let mut cmd = Command::new(bin("byleave"));
    cmd.arg("run")
        .arg("--data")
        .arg(dir)
        .arg("--config")
        .arg(config)
        .arg("--until-idle");
    if let Some(g) = goal {
        cmd.arg("--goal").arg(g);
    }
    match crash {
        Some(c) => cmd.env("BYLEAVE_TEST_CRASH", c),
        None => cmd.env_remove("BYLEAVE_TEST_CRASH"),
    };
    cmd.output().unwrap()
}

#[test]
fn killing_the_kernel_at_any_step_loses_nothing_and_doubles_nothing() {
    let mut points = Vec::new();
    let mut seen: HashMap<&str, u32> = HashMap::new();
    for t in FULL_RUN {
        let n = seen.entry(t).or_default();
        *n += 1;
        points.push(format!("before:{t}:{n}"));
        points.push(format!("after:{t}:{n}"));
    }

    // Each point needs two kernel starts; run the points side by side.
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = points
            .iter()
            .map(|p| scope.spawn(move || crash_and_resume(p)))
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().unwrap().err())
            .collect()
    });
    assert!(failures.is_empty(), "{failures:#?}");
}

fn crash_and_resume(point: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    std::fs::write(&cfg_path, config_json(retry_rules()).to_string()).unwrap();
    let data = dir.path().join("data");

    let crashed = byleave(&data, &cfg_path, Some("anything"), Some(point));
    if crashed.status.success() {
        return Err(format!("{point}: the kernel did not crash"));
    }
    let resumed = byleave(&data, &cfg_path, None, None);
    if !resumed.status.success() {
        return Err(format!(
            "{point}: restart failed: {}",
            String::from_utf8_lossy(&resumed.stderr)
        ));
    }

    let log = EventLog::open(data.join("log.db")).unwrap();
    let events = log.read_all().unwrap();
    if point == "before:goal.submitted:1" {
        // Killed before the goal was recorded: there is nothing to resume.
        return if types(&events).is_empty() {
            Ok(())
        } else {
            Err(format!("{point}: {:?}", types(&events)))
        };
    }
    if types(&events) != FULL_RUN {
        // An empty log means the first run failed before its planned crash:
        // say why, rather than leave only the empty list.
        return Err(format!(
            "{point}: {:?}\n  first run: {}\n  restart: {}",
            types(&events),
            String::from_utf8_lossy(&crashed.stderr).trim(),
            String::from_utf8_lossy(&resumed.stderr).trim()
        ));
    }
    // No event has the same cause and type twice: nothing was doubled.
    let mut keys = HashSet::new();
    for e in &events {
        if !keys.insert((e.caused_by, e.event_type.clone())) {
            return Err(format!("{point}: doubled {}", e.event_type));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 7. Deleting the projections and replaying the log restores the same state.
//    [FR-LOG-7]
// ---------------------------------------------------------------------------

#[test]
fn replaying_the_log_restores_the_same_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(retry_rules()));
    k.submit_goal("first").unwrap();
    k.run_until_idle().unwrap();
    k.submit_goal("second").unwrap();
    k.run_until_idle().unwrap();
    let live: State = k.state().clone();
    assert_eq!(live.goals.len(), 2);
    assert_eq!(live.invocations.len(), 4);

    let replayed = State::replay(&k.log().read_all().unwrap());
    assert_eq!(replayed, live);
    drop(k);

    // The projection lives only in memory: a restart throws it away and
    // rebuilds it from the log.
    let k = open(dir.path(), config(retry_rules()));
    assert_eq!(*k.state(), live);
}

// ---------------------------------------------------------------------------
// Requirements without an exit criterion of their own.
// ---------------------------------------------------------------------------

/// FR-LOG-5: a payload stored twice is stored once.
#[test]
fn a_payload_stored_twice_is_stored_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut log = EventLog::open(dir.path().join("log.db")).unwrap();
    let a = log.put_json(&json!({ "b": 1, "a": [1, 2] })).unwrap();
    let b = log.put_json(&json!({ "a": [1, 2], "b": 1 })).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.len(), 64);
    drop(log);
    let conn = rusqlite::Connection::open(dir.path().join("log.db")).unwrap();
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    let tamper = conn.execute("UPDATE blobs SET bytes = x'00'", []);
    assert!(tamper.unwrap_err().to_string().contains("append-only"));
}

/// FR-ROLE-2: the same history gives byte-identical role input.
#[test]
fn the_same_history_gives_identical_role_input() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(json!([{ "text": VALID }])));
    k.submit_goal("identical").unwrap();
    k.submit_goal("identical").unwrap();
    k.run_until_idle().unwrap();
    let requests: Vec<String> = k
        .log()
        .read_all()
        .unwrap()
        .iter()
        .filter(|e| e.event_type == "model.called")
        .map(|e| e.payload["request"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0], requests[1]);
}

/// FR-MOD-4: a role's model is chosen by configuration alone.
#[test]
fn swapping_a_roles_model_in_configuration_changes_the_model_called() {
    let mut cfg = config_json(json!([{ "text": VALID }]));
    let mut b = cfg["models"]["scripted"].clone();
    b["settings"]["model"] = json!("scripted-b");
    cfg["models"]["other"] = b;
    cfg["roles"] = json!([doer("other")]);
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), Config::parse(&cfg.to_string()).unwrap());
    k.submit_goal("x").unwrap();
    k.run_until_idle().unwrap();
    let called = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .find(|e| e.event_type == "model.called")
        .unwrap();
    assert_eq!(called.payload["model"], "scripted-b");
    assert_eq!(called.payload["model_version"], "scripted-b-1");
}

/// FR-ROLE-1: a role is added by configuration alone.
#[test]
fn a_second_role_is_added_by_configuration_alone() {
    let mut cfg = config_json(json!([{ "text": VALID }]));
    let mut second = doer("scripted");
    second["name"] = json!("reviewer");
    cfg["roles"].as_array_mut().unwrap().push(second);
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), Config::parse(&cfg.to_string()).unwrap());
    k.submit_goal("x").unwrap();
    k.run_until_idle().unwrap();
    let roles: HashSet<String> = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "work.produced")
        .filter_map(|e| match e.actor {
            Actor::Role { name, .. } => Some(name),
            _ => None,
        })
        .collect();
    assert_eq!(
        roles,
        HashSet::from(["doer".to_owned(), "reviewer".to_owned()])
    );
}

/// A model adapter that fails leads to a rejected attempt, not a stopped kernel.
#[test]
fn a_failing_model_call_is_logged_and_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), config(json!([{ "error": "simulated outage" }])));
    k.submit_goal("x").unwrap();
    k.run_until_idle().unwrap();
    let events = k.log().read_all().unwrap();
    let called = events
        .iter()
        .find(|e| e.event_type == "model.called")
        .unwrap();
    assert!(
        called.payload["error"]
            .as_str()
            .unwrap()
            .contains("simulated outage")
    );
    let rejected = events
        .iter()
        .find(|e| e.event_type == "role.output_rejected")
        .unwrap();
    assert!(
        rejected.payload["reasons"]
            .to_string()
            .contains("simulated outage")
    );
}

/// Only one kernel may run on a data folder.
#[test]
fn a_second_kernel_on_the_same_folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let _first = open(dir.path(), config(json!([{ "text": VALID }])));
    match Kernel::open(dir.path(), config(json!([{ "text": VALID }])), options()) {
        Err(KernelError::Locked(_)) => {}
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("two kernels on one folder"),
    }
}
