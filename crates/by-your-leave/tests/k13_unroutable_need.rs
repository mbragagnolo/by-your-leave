//! Functional tests for issue #95 (K-13, D-112): a need the orchestrator
//! cannot route goes to the human as a question, instead of resuming the
//! task as not met; the role is not invoked again while the question waits.
//! Written from the brief alone, before the build. They run the real
//! binaries, with scripted models. Windows only until the Linux sandbox
//! exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test k13_unroutable_need`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Command as KernelCommand, Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, GoalId};
use by_your_leave::protocol::Step;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use by_your_leave::state::GoalStatus;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

// -- the installation -----------------------------------------------------------

const PLANNER: &str = "NOTES-PLANNER";
const WRITER: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";
/// What the writer needs, and cannot get itself.
const NEED_TEXT: &str = "NEED-CODE: the code of the archive's door";
/// The human's answer to the need.
const NOTE: &str = "ANSWER-NOTE: the code is 4711";
/// The error the orchestrator's model gives when it is unreachable.
const ORCH_DOWN: &str = "ORCH-DOWN: connection refused";

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn need(text: &str) -> String {
    json!({ "need": { "text": text } }).to_string()
}

fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

/// The orchestrator's model is unreachable.
fn orch_down() -> Value {
    json!([{ "error": ORCH_DOWN, "error_kind": "transport" }])
}

/// The orchestrator's model answers with text no routing can be read from:
/// each attempt is rejected.
fn orch_garbled() -> Value {
    json!([{ "text": "ORCH-GARBLED this is not a routing", "off_schema": true }])
}

/// The orchestrator answers that no pack can meet the need.
fn orch_routes_none() -> Value {
    json!([{ "text": route(json!([])) }])
}

/// The orchestrator routes the need to `errands`.
fn orch_routes_errands() -> Value {
    json!([{ "text": route(json!([
        { "pack": "errands", "description": "Find the code of the door" }
    ])) }])
}

/// The errands role finds the code.
fn errands_ok() -> Value {
    json!([{ "when_contains": ERRANDS, "text": work(json!({ "summary": "Saturday at ten" })) }])
}

/// How a test's installation differs from the usual one.
struct Setup {
    /// The orchestrator's model rules; none, no orchestrator.
    orch: Option<Value>,
    /// The orchestrator's model on a hosted adapter (D-108).
    orch_hosted: bool,
    /// The errands role's model rules.
    errands: Value,
    /// Merged into the installation's configuration.
    extra: Value,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            orch: Some(orch_down()),
            orch_hosted: false,
            errands: errands_ok(),
            extra: json!({}),
        }
    }
}

/// Two packs: `notes`, whose planner plans one task for its writer, and
/// the writer's first move is a need; and `errands`, whose one role is
/// woken by its goals. Told the human's answer, the writer hands in "used
/// the answer"; told the need was met or not, "met" or "not met".
fn setup(root: &Path, s: &Setup) -> Value {
    let plan = json!({ "items": [
        { "id": "invite", "role": "writer", "brief": "Write the invitation" }
    ]});
    let notes_rules = json!([
        { "when_contains": PLANNER, "text": work(plan) },
        { "when_contains": "ANSWER-NOTE", "text": work(json!({ "summary": "used the answer" })) },
        { "when_contains": "It was met.", "text": work(json!({ "summary": "met" })) },
        { "when_contains": "It was not met.", "text": work(json!({ "summary": "not met" })) },
        { "when_contains": WRITER, "text": need(NEED_TEXT) }
    ]);
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes notes and invitations.",
            "roles": [
                { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
                  "model": "m", "instructions": PLANNER },
                { "name": "writer", "model": "m", "instructions": WRITER,
                  "output_schema": { "type": "object", "required": ["summary"] } }
            ]
        })
        .to_string(),
    );
    write_file(
        &root.join("packs").join("errands").join("pack.json"),
        &json!({
            "format": 1, "name": "errands", "version": "1.0.0",
            "description": "Runs errands and finds codes, keys and free time slots.",
            "roles": [{
                "name": "lister", "subscribes": ["goal.submitted"], "model": "e",
                "instructions": ERRANDS,
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let scripted = bin("byleave-model-scripted");
    let price = json!({ "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 });
    let mut cfg = json!({
        "packs": ["notes", "errands"],
        "pack_dirs": [root.join("packs")],
        "adapters": {
            "near": { "command": scripted, "network": ["localhost:1"] },
            "far": { "command": scripted }
        },
        "models": {
            "m": { "adapter": "near",
                   "settings": { "model": "scripted-m", "rules": notes_rules }, "price": price },
            "e": { "adapter": "near",
                   "settings": { "model": "scripted-e", "rules": s.errands }, "price": price }
        }
    });
    if let Some(rules) = &s.orch {
        cfg["models"]["o"] = json!({
            "adapter": if s.orch_hosted { "far" } else { "near" },
            "settings": { "model": "scripted-o", "rules": rules },
            "price": price
        });
        cfg["orchestrator"] = json!({ "model": "o", "instructions": ORCH });
    }
    for (k, v) in s.extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    cfg
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn write_config(root: &Path, name: &str, cfg: &Value) -> PathBuf {
    let path = root.join(name);
    write_file(&path, &cfg.to_string());
    path
}

fn open(root: &Path, cfg: &Value) -> Kernel {
    let path = write_config(root, "byleave.json", cfg);
    let config = Config::load(&path).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn submit(k: &mut Kernel) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: "Write the invitation to the archive".into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn refused(r: HumanResponse) -> bool {
    matches!(r, HumanResponse::Error { .. })
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], t: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.event_type == t).collect()
}

fn types(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.event_type.as_str()).collect()
}

/// The one `task.blocked` of the run: the writer's need.
fn blocked(ev: &[Event]) -> Event {
    let b = of_type(ev, "task.blocked");
    assert_eq!(b.len(), 1, "one need: {:?}", types(ev));
    b[0].clone()
}

/// The escalations raised about a need: those whose payload names it.
fn need_escalations(ev: &[Event]) -> Vec<&Event> {
    of_type(ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.payload.get("need").is_some())
        .collect()
}

/// The one escalation raised about the need, panicking with the log's
/// types if there is none.
fn the_need_escalation(ev: &[Event]) -> Event {
    let raised = need_escalations(ev);
    assert_eq!(
        raised.len(),
        1,
        "one escalation about the need: {:?}",
        types(ev)
    );
    raised[0].clone()
}

/// The writer's invocations for the task blocked on the need, after `seq`.
fn writer_invoked_after(ev: &[Event], task_blocked: &Event, seq: u64) -> Vec<Event> {
    let task = task_blocked.goal.unwrap().task_id;
    ev.iter()
        .filter(|e| {
            e.event_type == "role.invoked"
                && e.scope.as_str() == "notes"
                && e.seq > seq
                && e.goal.is_some_and(|g| g.task_id == task)
        })
        .cloned()
        .collect()
}

/// A goal whose writer has a need the orchestrator (with `orch`'s rules)
/// does not route: run until idle, with the escalation it raised.
fn waiting_need(root: &Path, s: &Setup) -> (Kernel, GoalId, Event, Event) {
    let mut k = open(root, &setup(root, s));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = blocked(&ev);
    let raised = the_need_escalation(&ev);
    (k, goal, b, raised)
}

fn answer(k: &mut Kernel, escalation: &Event, answer: &str, note: Option<&str>) -> HumanResponse {
    k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.to_string(),
        answer: answer.into(),
        note: note.map(str::to_owned),
    })
}

fn output_summary(k: &mut Kernel, goal: GoalId) -> Value {
    let r = ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }));
    r["output"]["summary"].clone()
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

/// Serve the kernel on its clock for `secs`, then shut it down.
fn serve_for(k: Kernel, secs: u64) -> Kernel {
    let commands = k.commands();
    let worker = std::thread::spawn(move || {
        let mut k = k;
        k.serve(|_| false).unwrap();
        k
    });
    std::thread::sleep(Duration::from_secs(secs));
    commands.send(KernelCommand::Shutdown).unwrap();
    worker.join().unwrap()
}

// -- when the need goes to the human ---------------------------------------------

/// Done when: "The orchestrator fails to route a need: its invocation fails
/// (... its model is unreachable ...). The kernel then raises an escalation
/// about the need. It does not log `task.resumed`, and it does not invoke the
/// role that had the need."
#[test]
fn an_unreachable_orchestrator_raises_a_need_escalation_and_does_not_resume_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = blocked(&ev);
    the_need_escalation(&ev);
    assert!(
        of_type(&ev, "task.resumed").is_empty(),
        "the task was resumed: {:?}",
        types(&ev)
    );
    assert!(
        writer_invoked_after(&ev, &b, b.seq).is_empty(),
        "the role with the need was invoked again: {:?}",
        types(&ev)
    );
    assert!(!k.goal_finished(goal), "the goal waits for the human");
}

/// Done when: "The orchestrator fails to route a need: its invocation fails
/// (its attempts are rejected ...). The kernel then raises an escalation
/// about the need. It does not log `task.resumed`, and it does not invoke the
/// role that had the need."
#[test]
fn an_orchestrator_whose_attempts_are_rejected_raises_a_need_escalation() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_garbled()),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = blocked(&ev);
    the_need_escalation(&ev);
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(
        writer_invoked_after(&ev, &b, b.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

/// Done when: "The orchestrator routes a need to no goals (an empty `goals`
/// list, "no pack can meet this need"): the same escalation is raised. The
/// task is not resumed, and the role is not invoked."
#[test]
fn a_need_routed_to_no_goals_raises_the_same_escalation_and_is_not_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_routes_none()),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = blocked(&ev);
    let raised = the_need_escalation(&ev);
    assert_eq!(
        raised.payload["options"],
        json!(["answer", "retry", "stop"])
    );
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(
        writer_invoked_after(&ev, &b, b.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

// -- the escalation ---------------------------------------------------------------

/// Done when: "`escalation.raised` version 5, by the kernel, in the blocked
/// task's scope (its pack) and goal context (the task's), with a new field
/// `need`: the id of the `task.blocked` event."
#[test]
fn the_need_escalation_is_version_5_by_the_kernel_in_the_task_s_scope_naming_the_need() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    assert_eq!(raised.schema_version, 5);
    assert_eq!(raised.actor, Actor::Kernel);
    assert_eq!(raised.scope.as_str(), "notes");
    assert_eq!(raised.goal, b.goal);
    assert!(b.goal.unwrap().task_id.is_some(), "the need is in a task");
    assert_eq!(raised.payload["need"], json!(b.id.to_string()));
}

/// Done when: "`options` is exactly `["answer", "retry", "stop"]`."
#[test]
fn the_need_escalation_offers_exactly_answer_retry_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    assert_eq!(
        raised.payload["options"],
        json!(["answer", "retry", "stop"])
    );
}

/// Done when: "`quoted` holds the need's text and the reason the routing
/// failed (D-96: words the kernel didn't write stay out of its own
/// `question`)."
#[test]
fn the_need_escalation_quotes_the_need_and_why_routing_failed_outside_its_question() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    let quoted: Vec<String> = raised.payload["quoted"]
        .as_array()
        .unwrap_or_else(|| panic!("no `quoted`: {}", raised.payload))
        .iter()
        .map(|q| q.as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(
        quoted.iter().any(|q| q.contains(NEED_TEXT)),
        "the need's text is not quoted: {quoted:?}"
    );
    assert!(
        quoted.iter().any(|q| q.contains(ORCH_DOWN)),
        "the reason the routing failed is not quoted: {quoted:?}"
    );
    let question = raised.payload["question"].as_str().unwrap();
    assert!(!question.is_empty());
    assert!(!question.contains(NEED_TEXT), "{question}");
    assert!(!question.contains(ORCH_DOWN), "{question}");
}

/// Done when: "`quoted` holds the need's text and the reason the routing
/// failed", for a need routed to no goals ("no pack can meet this need").
#[test]
fn a_need_routed_to_no_goals_quotes_no_pack_can_meet_this_need() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_routes_none()),
        ..Setup::default()
    };
    let (_k, _goal, _b, raised) = waiting_need(dir.path(), &s);
    let quoted = raised.payload["quoted"].to_string();
    assert!(quoted.contains(NEED_TEXT), "{quoted}");
    assert!(quoted.contains("no pack can meet this need"), "{quoted}");
}

/// Done when: "In the escalation reads (`byleave escalations`, the human
/// channel's escalation view, the dashboard), its `kind` is `need`." The
/// human channel's reads: the status (which the dashboard shows) and the
/// list of escalations.
#[test]
fn the_human_channel_s_escalation_reads_give_the_need_escalation_kind_need() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    let id = raised.id.to_string();
    let listed = ok(k.handle_human(HumanRequest::Escalations));
    let view = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .unwrap_or_else(|| panic!("not listed: {listed}"))
        .clone();
    assert_eq!(view["kind"], "need", "{view}");
    let status = ok(k.handle_human(HumanRequest::Status));
    let view = status["escalations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .unwrap_or_else(|| panic!("not in the status: {status}"))
        .clone();
    assert_eq!(view["kind"], "need", "{view}");
    assert_eq!(view["options"], json!(["answer", "retry", "stop"]));
}

// -- answer -------------------------------------------------------------------------

/// Done when: "`answer`, with a note: The task resumes: `task.resumed`
/// version 3, with `met: true`, `outcomes: []`, and a new field `answer`
/// holding the note." Behavior: "`answer` and `stop` are given in one
/// request."
#[test]
fn answer_with_a_note_resumes_the_task_met_with_the_note_as_its_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    ok(answer(&mut k, &raised, "answer", Some(NOTE)));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let resumed = of_type(&ev, "task.resumed");
    assert_eq!(resumed.len(), 1, "{:?}", types(&ev));
    let r = resumed[0];
    assert_eq!(r.schema_version, 3);
    assert_eq!(r.scope.as_str(), "notes");
    assert_eq!(r.goal, b.goal);
    assert_eq!(r.payload["met"], json!(true), "{}", r.payload);
    assert_eq!(r.payload["outcomes"], json!([]), "{}", r.payload);
    assert_eq!(r.payload["answer"], json!(NOTE), "{}", r.payload);
}

/// Done when: "The role is invoked again. Its history's need step
/// (`Step::Need`) carries the answer". [default] settled on the issue: the
/// role's model is shown the answer with the need, so what it hands in can
/// use it.
#[test]
fn answer_with_a_note_invokes_the_role_again_and_it_is_given_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    ok(answer(&mut k, &raised, "answer", Some(NOTE)));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert_eq!(
        writer_invoked_after(&ev, &b, raised.seq).len(),
        1,
        "the role is invoked again once: {:?}",
        types(&ev)
    );
    assert!(k.goal_finished(goal), "{:?}", types(&ev));
    assert_eq!(output_summary(&mut k, goal), "used the answer");
}

/// Done when: "Its history's need step (`Step::Need`) carries the answer in
/// a new field `answer`, which is left out when there is none." The step as
/// the protocol carries it to the role.
#[test]
fn the_need_step_carries_the_answer_and_leaves_it_out_when_there_is_none() {
    let with = json!({
        "kind": "need", "text": NEED_TEXT, "met": true, "outcomes": [], "answer": NOTE
    });
    let step: Step = serde_json::from_value(with).unwrap();
    let back = serde_json::to_value(&step).unwrap();
    assert_eq!(back["answer"], json!(NOTE), "{back}");

    let without = json!({ "kind": "need", "text": NEED_TEXT, "met": false, "outcomes": [] });
    let step: Step = serde_json::from_value(without).unwrap();
    let back = serde_json::to_value(&step).unwrap();
    assert!(back.get("answer").is_none(), "{back}");
}

/// Done when: "`answer` with no note, or an empty one, is refused: the
/// request fails, and nothing is logged." No note.
#[test]
fn answer_with_no_note_is_refused_and_nothing_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    let before = events(&k).len();
    assert!(refused(answer(&mut k, &raised, "answer", None)));
    assert_eq!(events(&k).len(), before, "something was logged");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(!k.goal_finished(goal));
}

/// Done when: "`answer` with no note, or an empty one, is refused: the
/// request fails, and nothing is logged." An empty note.
#[test]
fn answer_with_an_empty_note_is_refused_and_nothing_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    let before = events(&k).len();
    assert!(refused(answer(&mut k, &raised, "answer", Some(""))));
    assert_eq!(events(&k).len(), before, "something was logged");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(!k.goal_finished(goal));
}

// -- retry ----------------------------------------------------------------------------

/// The orchestrator's invocations after `seq`.
fn orchestrator_invoked_after(ev: &[Event], seq: u64) -> Vec<Event> {
    ev.iter()
        .filter(|e| {
            e.event_type == "role.invoked" && e.scope.as_str() == "orchestrator" && e.seq > seq
        })
        .cloned()
        .collect()
}

/// Done when: "`retry`: the orchestrator is invoked again for the same
/// need: `role.invoked` in the `orchestrator` scope, with the need's goal
/// context." Behavior: "`retry` makes no model call until the
/// orchestrator's next invocation."
#[test]
fn retry_invokes_the_orchestrator_again_with_the_need_s_goal_context() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    let calls_before = of_type(&events(&k), "model.called").len();
    ok(answer(&mut k, &raised, "retry", None));
    assert_eq!(
        of_type(&events(&k), "model.called").len(),
        calls_before,
        "answering `retry` made a model call itself"
    );
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let again = orchestrator_invoked_after(&ev, raised.seq);
    assert!(!again.is_empty(), "{:?}", types(&ev));
    assert_eq!(again[0].goal, b.goal);
    assert!(
        ev.iter().any(|e| e.event_type == "model.called"
            && e.scope.as_str() == "orchestrator"
            && e.seq > again[0].seq),
        "the orchestrator's next invocation calls its model: {:?}",
        types(&ev)
    );
}

/// Done when: "`retry`: ... If it fails or routes none again, a new need
/// escalation is raised."
#[test]
fn a_retry_that_fails_again_raises_a_new_need_escalation() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    ok(answer(&mut k, &raised, "retry", None));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let raised_again: Vec<&Event> = need_escalations(&ev)
        .into_iter()
        .filter(|e| e.seq > raised.seq)
        .collect();
    assert_eq!(raised_again.len(), 1, "{:?}", types(&ev));
    assert_eq!(raised_again[0].payload["need"], json!(b.id.to_string()));
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(
        writer_invoked_after(&ev, &b, b.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

/// Done when: "`retry`: ... If it then routes goals, they're submitted and
/// the need is settled as any routed need is, when they finish." The owner
/// mends the orchestrator's model and restarts the kernel, then retries.
#[test]
fn a_retry_that_routes_goals_submits_them_and_settles_the_need_when_they_finish() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    drop(k);
    let mended = Setup {
        orch: Some(orch_routes_errands()),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &mended));
    ok(answer(&mut k, &raised, "retry", None));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let sub = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.scope.as_str() == "errands")
        .unwrap_or_else(|| panic!("no goal routed to errands: {:?}", types(&ev)));
    assert!(sub.seq > raised.seq);
    assert_eq!(sub.payload["parent"], json!(goal.to_string()));
    let resumed = of_type(&ev, "task.resumed");
    assert_eq!(resumed.len(), 1, "{:?}", types(&ev));
    assert_eq!(
        resumed[0].payload["met"],
        json!(true),
        "{}",
        resumed[0].payload
    );
    assert_eq!(resumed[0].payload["outcomes"][0]["pack"], "errands");
    assert_eq!(
        resumed[0].payload["outcomes"][0]["summary"],
        "Saturday at ten"
    );
    assert!(k.goal_finished(goal));
    assert_eq!(output_summary(&mut k, goal), "met");
}

// -- stop -------------------------------------------------------------------------------

/// Done when: "`stop`: the goal stops, as with the `stop` answer to a failed
/// task. The note, if any, is the reason." Behavior: "`answer` and `stop`
/// are given in one request."
#[test]
fn stop_stops_the_goal_with_the_note_as_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, b, raised) = waiting_need(dir.path(), &Setup::default());
    ok(answer(
        &mut k,
        &raised,
        "stop",
        Some("STOP-NOTE: not worth it"),
    ));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let failed = of_type(&ev, "goal.failed");
    assert_eq!(failed.len(), 1, "{:?}", types(&ev));
    assert!(
        failed[0].payload["reason"]
            .as_str()
            .unwrap()
            .contains("STOP-NOTE: not worth it"),
        "{}",
        failed[0].payload
    );
    assert!(matches!(
        k.state().goals[&goal].status,
        GoalStatus::Failed { .. }
    ));
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(
        writer_invoked_after(&ev, &b, raised.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

// -- deadlines ----------------------------------------------------------------------------

/// Done when: "No answer by the escalation deadline
/// (`deadlines.escalation_s`): the task fails, as for an unanswered role
/// question. The human is then asked about the failed task, as today."
#[test]
fn an_unanswered_need_question_fails_its_task_and_the_human_is_asked_about_it() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        extra: json!({ "deadlines": { "escalation_s": 3, "need_s": 600 } }),
        ..Setup::default()
    };
    let (k, goal, b, raised) = waiting_need(dir.path(), &s);
    let k = serve_until(k, move |k| k.goal_finished(goal));
    let ev = events(&k);
    let task = b.goal.unwrap().task_id;
    let failed: Vec<&Event> = of_type(&ev, "task.failed")
        .into_iter()
        .filter(|f| f.goal.unwrap().task_id == task && f.seq > raised.seq)
        .collect();
    assert_eq!(failed.len(), 1, "the task fails once: {:?}", types(&ev));
    let asked: Vec<&Event> = of_type(&ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.seq > failed[0].seq && e.payload.get("need").is_none())
        .collect();
    assert_eq!(
        asked.len(),
        1,
        "the human is asked about the failed task: {:?}",
        types(&ev)
    );
    let options = asked[0].payload["options"].to_string();
    for o in ["retry", "skip", "stop"] {
        assert!(options.contains(o), "{options}");
    }
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert!(
        writer_invoked_after(&ev, &b, raised.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

/// A need whose own deadline (`need_s`, 10 s) passes while its question
/// waits (escalation deadline `escalation_s`): served until it times out.
fn need_timed_out(root: &Path, escalation_s: u64) -> (Kernel, GoalId, Event, Event) {
    let s = Setup {
        extra: json!({
            "deadlines": { "escalation_s": escalation_s, "need_s": 10 },
            "max_attempts": 1
        }),
        ..Setup::default()
    };
    let (k, goal, b, raised) = waiting_need(root, &s);
    let k = serve_until(k, |k| {
        k.log()
            .read_all()
            .unwrap()
            .iter()
            .any(|e| e.event_type == "task.timed_out")
    });
    (k, goal, b, raised)
}

/// Done when: "A need already settled (its own deadline `deadlines.need_s`
/// passed first ...): its question can no longer be answered. An answer is
/// refused."
#[test]
fn a_need_settled_by_its_own_deadline_refuses_an_answer_to_its_question() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, _b, raised) = need_timed_out(dir.path(), 600);
    let before = events(&k).len();
    assert!(refused(answer(&mut k, &raised, "answer", Some(NOTE))));
    assert_eq!(events(&k).len(), before, "something was logged");
    let ev = events(&k);
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
}

/// Done when: "A need already settled (its own deadline `deadlines.need_s`
/// passed first ...): ... When its escalation deadline fires, it does
/// nothing more."
#[test]
fn a_need_settled_by_its_own_deadline_is_left_alone_when_its_question_s_deadline_fires() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _goal, b, raised) = need_timed_out(dir.path(), 16);
    let task = b.goal.unwrap().task_id;
    let failed_before = of_type(&events(&k), "task.failed")
        .iter()
        .filter(|f| f.goal.unwrap().task_id == task)
        .count();
    let ev = events(&k);
    let set = ev
        .iter()
        .find(|e| {
            e.event_type == "timer.set"
                && e.payload["purpose"] == "escalation.deadline"
                && e.caused_by == Some(raised.id)
        })
        .unwrap_or_else(|| panic!("no deadline for the need's question: {:?}", types(&ev)))
        .clone();
    // Serve until two seconds past the question's deadline.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let wait_ms = (set.payload["fires_at_ms"].as_i64().unwrap() - now_ms).max(0) + 2000;
    let k = serve_for(k, (wait_ms as u64).div_ceil(1000));
    let ev = events(&k);
    let fired: Vec<&Event> = of_type(&ev, "timer.fired")
        .into_iter()
        .filter(|f| f.caused_by == Some(set.id))
        .collect();
    for f in &fired {
        let caused: Vec<&str> = ev
            .iter()
            .filter(|e| e.caused_by == Some(f.id))
            .map(|e| e.event_type.as_str())
            .collect();
        assert!(
            caused.is_empty(),
            "the settled need's deadline did something: {caused:?}"
        );
    }
    let failed_after = of_type(&ev, "task.failed")
        .iter()
        .filter(|f| f.goal.unwrap().task_id == task)
        .count();
    assert_eq!(failed_after, failed_before, "{:?}", types(&ev));
    assert!(of_type(&ev, "task.resumed").is_empty(), "{:?}", types(&ev));
    assert_eq!(need_escalations(&ev).len(), 1, "{:?}", types(&ev));
}

/// Done when: "A need already settled (... or the goal finished): its
/// question can no longer be answered. An answer is refused."
#[test]
fn a_need_whose_goal_finished_refuses_an_answer_to_its_question() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    ok(k.handle_human(HumanRequest::CancelGoal {
        goal: goal.to_string(),
        reason: "no longer wanted".into(),
    }));
    k.run_until_idle().unwrap();
    assert!(k.goal_finished(goal));
    let before = events(&k).len();
    assert!(refused(answer(&mut k, &raised, "answer", Some(NOTE))));
    assert_eq!(events(&k).len(), before, "something was logged");
}

// -- the invocation cap ----------------------------------------------------------------

/// Done when: "The orchestrator's invocations still count against
/// `max_invocations_per_goal`, failed ones included (unchanged)." With a cap
/// of 2 and one attempt per invocation, the writer's invocation and the
/// orchestrator's failed one use the task's two: a retry may not invoke the
/// orchestrator a third time.
#[test]
fn the_orchestrator_s_failed_invocations_count_so_a_retry_past_the_cap_does_not_invoke_it() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        extra: json!({ "max_invocations_per_goal": 2, "max_attempts": 1 }),
        ..Setup::default()
    };
    let (mut k, _goal, b, raised) = waiting_need(dir.path(), &s);
    let _ = answer(&mut k, &raised, "retry", None);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        orchestrator_invoked_after(&ev, raised.seq).is_empty(),
        "the orchestrator was invoked past the cap: {:?}",
        types(&ev)
    );
    let task = b.goal.unwrap().task_id;
    let in_task = of_type(&ev, "role.invoked")
        .iter()
        .filter(|e| e.goal.is_some_and(|g| g.task_id == task))
        .count();
    assert!(in_task <= 2, "{in_task} invocations past a cap of 2");
}

// -- a restart -------------------------------------------------------------------------------

/// Done when: "A waiting need question survives a kernel restart, and is
/// answered after it as before it."
#[test]
fn a_waiting_need_question_survives_a_restart_and_is_answered_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    drop(k);
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    let listed = ok(k.handle_human(HumanRequest::Escalations));
    let view = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == raised.id.to_string())
        .unwrap_or_else(|| panic!("the question did not survive: {listed}"))
        .clone();
    assert_eq!(view["kind"], "need");
    ok(answer(&mut k, &raised, "answer", Some(NOTE)));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let resumed = of_type(&ev, "task.resumed");
    assert_eq!(resumed.len(), 1, "{:?}", types(&ev));
    assert_eq!(resumed[0].payload["answer"], json!(NOTE));
    assert!(k.goal_finished(goal));
    assert_eq!(output_summary(&mut k, goal), "used the answer");
}

// -- the command line -----------------------------------------------------------------------

/// A process this test started, stopped by its own handle when dropped.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Run `byleave` with `args` to its end (at most a minute), its output in
/// files under `out`: the exit status and stdout.
fn byleave(out: &Path, name: &str, args: &[&std::ffi::OsStr]) -> (bool, String) {
    let stdout = out.join(format!("{name}.out"));
    let stderr = out.join(format!("{name}.err"));
    let child = Command::new(bin("byleave"))
        .args(args)
        .stdout(std::fs::File::create(&stdout).unwrap())
        .stderr(std::fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let mut p = Stopped(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = p.0.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "`byleave {name}` did not end");
        std::thread::sleep(Duration::from_millis(100));
    };
    (
        status.success(),
        std::fs::read_to_string(&stdout).unwrap_or_default(),
    )
}

/// Done when: "In the escalation reads (`byleave escalations`, ...), its
/// `kind` is `need`."
#[test]
fn byleave_escalations_lists_the_need_escalation_as_kind_need() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _goal, _b, raised) = waiting_need(dir.path(), &Setup::default());
    drop(k);
    let data = dir.path().join("data");
    let cfg = dir.path().join("byleave.json");
    let kernel = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(&data)
        .arg("--config")
        .arg(&cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _kernel = Stopped(kernel);
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(&data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    let (ok, text) = byleave(
        dir.path(),
        "escalations",
        &["escalations".as_ref(), "--data".as_ref(), data.as_os_str()],
    );
    assert!(ok, "{text}");
    let line = format!("escalation {} (need)", raised.id);
    assert!(text.contains(&line), "no {line:?} in:\n{text}");
}

// -- unchanged: still resumed at once as not met (D-48) --------------------------------------

/// The one `task.resumed` of a run: not met, with a reason; no escalation
/// about the need was raised.
fn resumed_not_met(ev: &[Event]) -> Event {
    let resumed = of_type(ev, "task.resumed");
    assert_eq!(resumed.len(), 1, "{:?}", types(ev));
    assert_eq!(
        resumed[0].payload["met"],
        json!(false),
        "{}",
        resumed[0].payload
    );
    assert!(
        resumed[0].payload["reason"]
            .as_str()
            .is_some_and(|r| !r.is_empty()),
        "{}",
        resumed[0].payload
    );
    assert!(need_escalations(ev).is_empty(), "{:?}", types(ev));
    resumed[0].clone()
}

/// Behavior: "These cases are unchanged, still resuming at once as not met
/// with their reason (D-48): no orchestrator is configured". A need is
/// blocked, the kernel is killed before it is routed, and it starts again
/// with no orchestrator configured.
#[test]
fn unchanged_with_no_orchestrator_configured_a_need_resumes_at_once_as_not_met() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let cfg = write_config(
        dir.path(),
        "byleave.json",
        &setup(dir.path(), &Setup::default()),
    );
    let killed = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(&data)
        .arg("--config")
        .arg(&cfg)
        .args([
            "--pack",
            "notes",
            "--goal",
            "Write the invitation to the archive",
        ])
        .args(["--until-idle"])
        .env("BYLEAVE_TEST_CRASH", "after:task.blocked:1")
        .stdout(std::fs::File::create(dir.path().join("killed.out")).unwrap())
        .stderr(std::fs::File::create(dir.path().join("killed.err")).unwrap())
        .spawn()
        .unwrap();
    let mut p = Stopped(killed);
    let deadline = Instant::now() + Duration::from_secs(300);
    while p.0.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "the kernel did not stop: {}\n{}",
            std::fs::read_to_string(dir.path().join("killed.out")).unwrap_or_default(),
            std::fs::read_to_string(dir.path().join("killed.err")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(p);
    let none = Setup {
        orch: None,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &none));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    blocked(&ev);
    let r = resumed_not_met(&ev);
    assert!(
        r.payload["reason"]
            .as_str()
            .unwrap()
            .contains("no orchestrator"),
        "{}",
        r.payload
    );
}

/// Behavior: "unchanged ...: a sensitive pack's need with a hosted
/// orchestrator (D-108)".
#[test]
fn unchanged_a_sensitive_pack_s_need_with_a_hosted_orchestrator_resumes_as_not_met() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_routes_errands()),
        orch_hosted: true,
        extra: json!({ "sensitive_packs": ["notes"] }),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    resumed_not_met(&ev);
    assert!(
        orchestrator_invoked_after(&ev, 0).is_empty(),
        "{:?}",
        types(&ev)
    );
    assert_eq!(output_summary(&mut k, goal), "not met");
}

/// Behavior: "unchanged ...: a tree at its depth limit". With a limit of 1,
/// the writer's need is routed to `errands` (depth 1), whose role has a
/// need of its own: routing that one would make depth 2.
#[test]
fn unchanged_a_need_in_a_tree_at_its_depth_limit_resumes_as_not_met() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_routes_errands()),
        errands: json!([
            { "when_contains": "It was not met.", "text": work(json!({ "summary": "errand not met" })) },
            { "when_contains": ERRANDS, "text": need("NEED-ERRAND: a second errand") }
        ]),
        extra: json!({ "max_goal_depth": 1 }),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let errands_need = of_type(&ev, "task.blocked")
        .into_iter()
        .find(|e| e.scope.as_str() == "errands")
        .unwrap_or_else(|| panic!("the errand had no need: {:?}", types(&ev)))
        .clone();
    let resumed: Vec<&Event> = of_type(&ev, "task.resumed")
        .into_iter()
        .filter(|e| e.payload["blocked"] == json!(errands_need.id.to_string()))
        .collect();
    assert_eq!(resumed.len(), 1, "{:?}", types(&ev));
    assert_eq!(
        resumed[0].payload["met"],
        json!(false),
        "{}",
        resumed[0].payload
    );
    assert!(
        resumed[0].payload["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("depth limit"),
        "{}",
        resumed[0].payload
    );
    assert!(need_escalations(&ev).is_empty(), "{:?}", types(&ev));
}

/// Behavior: "unchanged ...: a routed goal that failed".
#[test]
fn unchanged_a_need_whose_routed_goal_failed_resumes_as_not_met() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        orch: Some(orch_routes_errands()),
        errands: json!([{ "error": "ERRANDS-DOWN: simulated failure" }]),
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        of_type(&ev, "goal.submitted")
            .iter()
            .any(|e| e.scope.as_str() == "errands"),
        "the need was routed: {:?}",
        types(&ev)
    );
    resumed_not_met(&ev);
    assert_eq!(output_summary(&mut k, goal), "not met");
}
