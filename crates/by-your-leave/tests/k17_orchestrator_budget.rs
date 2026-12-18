//! Functional tests for issue #114 (K-17, D-116): the orchestrator has a
//! budget of its own, set with `policy set … --pack orchestrator`, counting
//! only its own use within a root goal; when it runs out, the existing budget
//! hold asks the owner to raise it and answer `continue`.
//! Written from the brief alone, before the build. They run the real
//! binaries, with scripted models. Windows only until the Linux sandbox
//! exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test k17_orchestrator_budget`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, EventLog, GoalId, NewEvent, Scope};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, RootBudgets};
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
const CLERK: &str = "NOTES-CLERK";
const WRITER: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";
/// The writer's first need, and the code an errand finds for it.
const NEED_ONE: &str = "NEED-ONE: the code of the archive's door";
const CODE_ONE: &str = "CODE-ONE is 1234";
/// The writer's second need, once the first was met, and its code.
const NEED_TWO: &str = "NEED-TWO: the code of the archive's safe";
const CODE_TWO: &str = "CODE-TWO is 4711";
/// What the writer hands in once it has what it needed.
const DONE_ONE: &str = "used the code";
const DONE_BOTH: &str = "used both codes";

/// The policy keys of a pack's budget per root goal, which the
/// orchestrator takes too.
const BUDGET_KEYS: [&str; 3] = [
    "budget.model_calls",
    "budget.spend_micros",
    "budget.actions",
];
/// The daily budget keys.
const DAY_KEYS: [&str; 3] = [
    "budget.day.model_calls",
    "budget.day.spend_micros",
    "budget.day.actions",
];

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn need(text: &str) -> String {
    json!({ "need": { "text": text } }).to_string()
}

fn route(pack: &str, description: &str) -> String {
    work(json!({ "goals": [{ "pack": pack, "description": description }] }))
}

/// How a test's installation differs from the usual one.
struct Setup {
    /// Whether the installation has an orchestrator.
    orch: bool,
    /// How many chores the planner plans before the writer's item: each
    /// is one model call of the `clerk` role.
    chores: usize,
    /// Whether the writer, its first need met, has a second one.
    second_need: bool,
    /// The price of the notes pack's model, per million input tokens.
    notes_input_price: u64,
    /// Merged into the installation's configuration.
    extra: Value,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            orch: true,
            chores: 0,
            second_need: true,
            notes_input_price: 0,
            extra: json!({}),
        }
    }
}

/// Two packs: `notes`, whose planner plans `chores` chores for its clerk
/// and then one item for its writer, whose first move is a need; and
/// `errands`, whose one role finds codes. The orchestrator routes each need
/// to `errands`.
fn setup(root: &Path, s: &Setup) -> Value {
    let chores: Vec<String> = (1..=s.chores).map(|i| format!("c{i}")).collect();
    let mut items: Vec<Value> = chores
        .iter()
        .map(|c| json!({ "id": c, "role": "clerk", "brief": format!("Chore {c}") }))
        .collect();
    items.push(json!({
        "id": "invite", "role": "writer", "brief": "Write the invitation", "after": chores
    }));
    let after_first = if s.second_need {
        need(NEED_TWO)
    } else {
        work(json!({ "summary": DONE_ONE }))
    };
    let notes_rules = json!([
        { "when_contains": PLANNER, "text": work(json!({ "items": items })) },
        { "when_contains": CLERK, "text": work(json!({ "summary": "chore done" })) },
        { "when_contains": "CODE-TWO", "text": work(json!({ "summary": DONE_BOTH })) },
        { "when_contains": "CODE-ONE", "text": after_first },
        { "when_contains": "It was not met.", "text": work(json!({ "summary": "not met" })) },
        { "when_contains": WRITER, "text": need(NEED_ONE) }
    ]);
    let errands_rules = json!([
        { "when_contains": "SECOND-ERRAND", "text": work(json!({ "summary": CODE_TWO })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": CODE_ONE })) }
    ]);
    let orch_rules = json!([
        { "when_contains": "NEED-TWO", "text": route("errands", "SECOND-ERRAND: find the safe's code") },
        { "when_contains": ORCH, "text": route("errands", "FIRST-ERRAND: find the door's code") }
    ]);
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes notes and invitations.",
            "roles": [
                { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
                  "model": "m", "instructions": PLANNER },
                { "name": "clerk", "model": "m", "instructions": CLERK,
                  "output_schema": { "type": "object", "required": ["summary"] } },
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
    let free = json!({ "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 });
    let notes_price = json!({
        "input_micros_per_mtok": s.notes_input_price, "output_micros_per_mtok": 0
    });
    let mut cfg = json!({
        "packs": ["notes", "errands"],
        "pack_dirs": [root.join("packs")],
        "adapters": { "near": { "command": scripted, "network": ["localhost:1"] } },
        "models": {
            "m": { "adapter": "near",
                   "settings": { "model": "scripted-m", "rules": notes_rules },
                   "price": notes_price },
            "e": { "adapter": "near",
                   "settings": { "model": "scripted-e", "rules": errands_rules }, "price": free }
        },
        "max_invocations_per_goal": 1000,
        "max_parallel": 8
    });
    if s.orch {
        cfg["models"]["o"] = json!({
            "adapter": "near",
            "settings": { "model": "scripted-o", "rules": orch_rules },
            "price": free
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

fn write_config(root: &Path, cfg: &Value) -> PathBuf {
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn open(root: &Path, cfg: &Value) -> Kernel {
    let path = write_config(root, cfg);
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

/// The message of a refused request, panicking if it was not refused.
fn refusal(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("the request was not refused: {other:?}"),
    }
}

fn set_policy(k: &mut Kernel, key: &str, value: Value, pack: &str) -> HumanResponse {
    k.handle_human(HumanRequest::SetPolicy {
        key: key.into(),
        value,
        pack: Some(pack.into()),
        global: false,
    })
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

/// The budget holds raised: escalations with a `hold`.
fn holds(ev: &[Event]) -> Vec<&Event> {
    of_type(ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.payload.get("hold").is_some())
        .collect()
}

/// The budget holds raised on the orchestrator's work.
fn orchestrator_holds(ev: &[Event]) -> Vec<&Event> {
    holds(ev)
        .into_iter()
        .filter(|e| e.payload["hold"]["role"] == "orchestrator")
        .collect()
}

/// The goals the orchestrator routed to `errands` after `seq`.
fn routed_after(ev: &[Event], seq: u64) -> Vec<&Event> {
    of_type(ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.scope.as_str() == "errands" && e.seq > seq)
        .collect()
}

/// The orchestrator's invocations after `seq`.
fn orchestrator_invoked_after(ev: &[Event], seq: u64) -> Vec<&Event> {
    of_type(ev, "role.invoked")
        .into_iter()
        .filter(|e| e.scope.as_str() == "orchestrator" && e.seq > seq)
        .collect()
}

/// The writer's need with this text.
fn the_need<'a>(ev: &'a [Event], text: &str) -> &'a Event {
    of_type(ev, "task.blocked")
        .into_iter()
        .find(|e| e.payload.to_string().contains(text))
        .unwrap_or_else(|| panic!("no need {text:?}: {:?}", types(ev)))
}

/// The writer's invocations in the task blocked on `blocked`, after `seq`.
fn writer_invoked_after(ev: &[Event], blocked: &Event, seq: u64) -> usize {
    let task = blocked.goal.unwrap().task_id;
    ev.iter()
        .filter(|e| {
            e.event_type == "role.invoked"
                && e.scope.as_str() == "notes"
                && e.seq > seq
                && e.goal.is_some_and(|g| g.task_id == task)
        })
        .count()
}

fn answer(k: &mut Kernel, escalation: &Event, answer: &str) -> HumanResponse {
    k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.to_string(),
        answer: answer.into(),
        note: None,
    })
}

fn output_summary(k: &mut Kernel, goal: GoalId) -> Value {
    let r = ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }));
    r["output"]["summary"].clone()
}

/// An installation whose orchestrator's own budget is one model call: its
/// first routing spends it, and the writer's second need is held for the
/// human. Run until idle, with the hold.
fn orchestrator_held(root: &Path) -> (Kernel, GoalId, Event) {
    let mut k = open(root, &setup(root, &Setup::default()));
    ok(set_policy(
        &mut k,
        "budget.model_calls",
        json!(1),
        "orchestrator",
    ));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let held = orchestrator_holds(&ev);
    assert_eq!(held.len(), 1, "one orchestrator hold: {:?}", types(&ev));
    let held = held[0].clone();
    (k, goal, held)
}

// -- policy set --pack orchestrator --------------------------------------------

/// Done when: "With an orchestrator configured, `byleave policy set
/// budget.model_calls N --pack orchestrator` succeeds and is logged as a
/// `policy.changed` in the `orchestrator` scope; the same holds for
/// `budget.spend_micros` and `budget.actions`." One key.
fn setting_a_budget_key_for_the_orchestrator_is_logged_in_its_scope(key: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    let r = ok(set_policy(&mut k, key, json!(200), "orchestrator"));
    assert_eq!(r["changed"], json!(true), "{r}");
    let ev = events(&k);
    let changed = of_type(&ev, "policy.changed");
    assert_eq!(changed.len(), 1, "{:?}", types(&ev));
    let c = changed[0];
    assert_eq!(c.scope.as_str(), "orchestrator");
    assert_eq!(c.actor, Actor::Human);
    assert_eq!(c.payload["key"], json!(key), "{}", c.payload);
    assert_eq!(c.payload["new"], json!(200), "{}", c.payload);
}

#[test]
fn policy_set_budget_model_calls_for_the_orchestrator_is_logged_in_its_scope() {
    setting_a_budget_key_for_the_orchestrator_is_logged_in_its_scope("budget.model_calls");
}

#[test]
fn policy_set_budget_spend_micros_for_the_orchestrator_is_logged_in_its_scope() {
    setting_a_budget_key_for_the_orchestrator_is_logged_in_its_scope("budget.spend_micros");
}

#[test]
fn policy_set_budget_actions_for_the_orchestrator_is_logged_in_its_scope() {
    setting_a_budget_key_for_the_orchestrator_is_logged_in_its_scope("budget.actions");
}

/// Behavior: "`--pack orchestrator` takes the per-pack budget keys …, and
/// the daily ones (`day.*`), which `day_refusal` already checks in the
/// orchestrator's scope. [default]"
#[test]
fn policy_set_the_daily_budget_keys_for_the_orchestrator_is_logged_in_its_scope() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    for key in DAY_KEYS {
        let r = ok(set_policy(&mut k, key, json!(300), "orchestrator"));
        assert_eq!(r["changed"], json!(true), "{key}: {r}");
    }
    let ev = events(&k);
    for key in DAY_KEYS {
        assert!(
            of_type(&ev, "policy.changed")
                .iter()
                .any(|c| c.scope.as_str() == "orchestrator" && c.payload["key"] == json!(key)),
            "no policy.changed for {key} in the orchestrator's scope: {:?}",
            types(&ev)
        );
    }
}

/// Behavior: "Any other per-pack key with `--pack orchestrator`
/// (`threshold`, a tool's `cumulative.`/`rate.` key) is refused, and the
/// error names the keys the orchestrator takes. [default]" One key.
fn another_per_pack_key_for_the_orchestrator_is_refused_naming_its_keys(key: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    let before = events(&k).len();
    let message = refusal(set_policy(&mut k, key, json!(1), "orchestrator"));
    for taken in BUDGET_KEYS {
        assert!(
            message.contains(taken),
            "the error does not name `{taken}`: {message}"
        );
    }
    assert!(
        message.contains("budget.day"),
        "the error does not name the daily keys: {message}"
    );
    assert_eq!(events(&k).len(), before, "something was logged");
}

#[test]
fn policy_set_threshold_for_the_orchestrator_is_refused_naming_the_keys_it_takes() {
    another_per_pack_key_for_the_orchestrator_is_refused_naming_its_keys("threshold");
}

#[test]
fn policy_set_a_tool_s_cumulative_key_for_the_orchestrator_is_refused_naming_its_keys() {
    another_per_pack_key_for_the_orchestrator_is_refused_naming_its_keys(
        "cumulative.workspace.write",
    );
}

#[test]
fn policy_set_a_tool_s_rate_key_for_the_orchestrator_is_refused_naming_its_keys() {
    another_per_pack_key_for_the_orchestrator_is_refused_naming_its_keys("rate.workspace.write");
}

/// Behavior: "`--pack orchestrator` with no orchestrator configured is
/// refused, and the error says no orchestrator is configured. [default]"
#[test]
fn policy_set_for_the_orchestrator_with_none_configured_is_refused_saying_so() {
    let dir = tempfile::tempdir().unwrap();
    let none = Setup {
        orch: false,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &none));
    let before = events(&k).len();
    let message = refusal(set_policy(
        &mut k,
        "budget.model_calls",
        json!(200),
        "orchestrator",
    ));
    assert!(
        message.contains("orchestrator") && message.contains("configured"),
        "the error does not say no orchestrator is configured: {message}"
    );
    assert_eq!(events(&k).len(), before, "something was logged");
}

// -- what the orchestrator's budget counts ----------------------------------------

/// Done when: "An orchestrator model call is refused only when the
/// orchestrator's own use within that root goal reaches the orchestrator's
/// budget. A goal whose roles have used 120 model calls, with the pack's
/// budget raised to 800, still gets its need routed while the orchestrator
/// itself has made fewer than 40 calls in that goal."
/// The planner, 118 chores and the writer make the 120 calls; the
/// orchestrator's budget is the default.
#[test]
fn a_goal_whose_roles_used_120_calls_still_gets_its_need_routed_by_the_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        chores: 118,
        second_need: false,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    for pack in ["notes", "errands"] {
        ok(set_policy(&mut k, "budget.model_calls", json!(800), pack));
    }
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = the_need(&ev, NEED_ONE);
    let before_need = ev
        .iter()
        .filter(|e| e.event_type == "model.called" && e.seq < b.seq)
        .count();
    assert_eq!(before_need, 120, "the roles' calls before the need");
    assert!(
        orchestrator_holds(&ev).is_empty(),
        "the orchestrator was held: {:?}",
        holds(&ev)
            .iter()
            .map(|h| h.payload.to_string())
            .collect::<Vec<_>>()
    );
    let routed = routed_after(&ev, b.seq);
    assert_eq!(routed.len(), 1, "the need was not routed: {:?}", types(&ev));
    assert_eq!(routed[0].payload["parent"], json!(goal.to_string()));
}

/// Done when: "An orchestrator model call is refused only when the
/// orchestrator's own use within that root goal reaches the orchestrator's
/// budget." With a budget of one call, its first routing is made (the
/// goal's roles have used more than one), its second is held.
#[test]
fn the_orchestrator_routes_until_its_own_calls_reach_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _goal, held) = orchestrator_held(dir.path());
    let ev = events(&k);
    let first = the_need(&ev, NEED_ONE);
    let second = the_need(&ev, NEED_TWO);
    assert_eq!(
        routed_after(&ev, first.seq)
            .iter()
            .filter(|g| g.seq < second.seq)
            .count(),
        1,
        "the first need was not routed: {:?}",
        types(&ev)
    );
    assert!(
        held.seq > second.seq,
        "the hold came before the second need"
    );
    assert!(
        routed_after(&ev, second.seq).is_empty(),
        "the second need was routed past the budget: {:?}",
        types(&ev)
    );
}

/// Behavior: "What the orchestrator's budget counts: the model calls,
/// spend and actions of events in the `orchestrator` scope within one root
/// goal. The other packs' use under that root does not count toward it."
/// The notes pack's model is dear: its roles spend more than the default
/// spend budget (the orchestrator's) before the need; the orchestrator's
/// model is free.
#[test]
fn the_other_packs_spend_under_the_root_does_not_count_toward_the_orchestrator_s_budget() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        second_need: false,
        notes_input_price: 10_000_000_000,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    ok(set_policy(
        &mut k,
        "budget.spend_micros",
        json!(1_000_000_000_000_000u64),
        "notes",
    ));
    submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = the_need(&ev, NEED_ONE);
    let spent: u64 = ev
        .iter()
        .filter(|e| e.event_type == "model.called" && e.seq < b.seq)
        .map(|e| e.payload["cost_micros"].as_u64().unwrap_or(0))
        .sum();
    assert!(
        spent >= 1_000_000,
        "the roles spent only {spent} micros before the need"
    );
    assert!(
        orchestrator_holds(&ev).is_empty(),
        "the orchestrator was held: {:?}",
        types(&ev)
    );
    assert_eq!(routed_after(&ev, b.seq).len(), 1, "{:?}", types(&ev));
}

/// Behavior: "The orchestrator's use still counts toward the root goal's
/// total, so a pack's budget, which checks the whole root goal's use, sees
/// it as today. [default]" The notes pack's budget is four calls: the
/// planner, the writer, the orchestrator and the errand reach it, so the
/// writer's next invocation is held. Without the orchestrator's call, the
/// goal would have used three.
#[test]
fn the_orchestrator_s_calls_still_count_toward_a_pack_s_budget() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        second_need: false,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    ok(set_policy(&mut k, "budget.model_calls", json!(4), "notes"));
    let goal = submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = the_need(&ev, NEED_ONE);
    assert_eq!(routed_after(&ev, b.seq).len(), 1, "{:?}", types(&ev));
    let writer_held: Vec<&Event> = holds(&ev)
        .into_iter()
        .filter(|h| h.scope.as_str() == "notes" && h.payload["hold"]["role"] == "writer")
        .collect();
    assert_eq!(
        writer_held.len(),
        1,
        "the writer was not held by the pack's budget: {:?}",
        types(&ev)
    );
    assert!(!k.goal_finished(goal), "{:?}", types(&ev));
}

/// Behavior: "`--pack orchestrator` takes … the daily ones (`day.*`), which
/// `day_refusal` already checks in the orchestrator's scope." Behavior:
/// "The daily budgets … apply to the orchestrator's calls as today." A
/// daily budget of no calls for the orchestrator holds its first one.
#[test]
fn the_orchestrator_s_daily_budget_set_with_pack_orchestrator_holds_its_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::default()));
    ok(set_policy(
        &mut k,
        "budget.day.model_calls",
        json!(0),
        "orchestrator",
    ));
    submit(&mut k);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = the_need(&ev, NEED_ONE);
    assert_eq!(orchestrator_holds(&ev).len(), 1, "{:?}", types(&ev));
    assert!(routed_after(&ev, b.seq).is_empty(), "{:?}", types(&ev));
}

/// Behavior: "The daily budgets, the open root's budgets (D-80) and a model
/// client's budgets apply to the orchestrator's calls as today." An open
/// root with a budget of two calls: the planner and the writer of a goal
/// filed under it use them, so the orchestrator's call for the writer's
/// need is held.
#[test]
fn an_open_root_s_budget_still_applies_to_the_orchestrator_s_calls() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        second_need: false,
        ..Setup::default()
    };
    let mut k = open(dir.path(), &setup(dir.path(), &s));
    let root = ok(k.handle_human(HumanRequest::OpenRoot {
        description: "The archive".into(),
        budgets: Some(RootBudgets {
            spend_micros: None,
            model_calls: Some(2),
            actions: None,
        }),
    }));
    ok(k.handle_human(HumanRequest::FileGoal {
        under: root["goal"].as_str().unwrap().to_owned(),
        description: "Write the invitation to the archive".into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    }));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let b = the_need(&ev, NEED_ONE);
    assert_eq!(orchestrator_holds(&ev).len(), 1, "{:?}", types(&ev));
    assert!(routed_after(&ev, b.seq).is_empty(), "{:?}", types(&ev));
}

// -- the hold -------------------------------------------------------------------

/// Done when: "When the orchestrator's own budget is reached, the work is
/// held for the human (`escalation.raised` with `hold`, options `continue`
/// and `stop`)". Behavior: "the hold is the existing `escalation.raised`
/// version 2. [default]"
#[test]
fn the_orchestrator_s_own_budget_reached_holds_the_work_with_continue_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, held) = orchestrator_held(dir.path());
    assert_eq!(held.schema_version, 2);
    assert_eq!(held.actor, Actor::Kernel);
    assert_eq!(held.payload["options"], json!(["continue", "stop"]));
    assert!(!k.goal_finished(goal), "the goal waits for the human");
}

/// Done when: "… and the question names `--pack orchestrator` as the place
/// to raise it, not the goal's pack."
#[test]
fn the_orchestrator_hold_s_question_names_pack_orchestrator_not_the_goal_s_pack() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, held) = orchestrator_held(dir.path());
    let question = held.payload["question"].as_str().unwrap_or_default();
    assert!(
        question.contains("--pack orchestrator"),
        "the question does not name `--pack orchestrator`: {question}"
    );
    assert!(
        !question.contains("--pack notes"),
        "the question names the goal's pack: {question}"
    );
}

/// Done when: "After the owner raises the orchestrator's budget with
/// `policy set … --pack orchestrator`, answering `continue` is accepted,
/// the orchestrator is invoked again".
#[test]
fn after_raising_the_orchestrator_s_budget_continue_is_accepted_and_it_is_invoked_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, held) = orchestrator_held(dir.path());
    ok(set_policy(
        &mut k,
        "budget.model_calls",
        json!(5),
        "orchestrator",
    ));
    ok(answer(&mut k, &held, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let again = orchestrator_invoked_after(&ev, held.seq);
    assert!(
        !again.is_empty(),
        "the orchestrator was not invoked again: {:?}",
        types(&ev)
    );
    let second = the_need(&ev, NEED_TWO);
    assert_eq!(again[0].goal, second.goal);
}

/// Done when: "… and the need is routed: the role that raised it is no
/// longer blocked."
#[test]
fn after_raising_the_orchestrator_s_budget_continue_routes_the_need_and_unblocks_the_role() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, held) = orchestrator_held(dir.path());
    ok(set_policy(
        &mut k,
        "budget.model_calls",
        json!(5),
        "orchestrator",
    ));
    ok(answer(&mut k, &held, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let second = the_need(&ev, NEED_TWO);
    assert_eq!(
        routed_after(&ev, held.seq).len(),
        1,
        "the need was not routed: {:?}",
        types(&ev)
    );
    let resumed: Vec<&Event> = of_type(&ev, "task.resumed")
        .into_iter()
        .filter(|r| r.payload["blocked"] == json!(second.id.to_string()))
        .collect();
    assert_eq!(resumed.len(), 1, "{:?}", types(&ev));
    assert_eq!(
        resumed[0].payload["met"],
        json!(true),
        "{}",
        resumed[0].payload
    );
    assert_eq!(writer_invoked_after(&ev, second, held.seq), 1);
    assert!(k.goal_finished(goal), "{:?}", types(&ev));
    assert_eq!(output_summary(&mut k, goal), DONE_BOTH);
}

/// Done when: "Answering `continue` before raising it is still refused with
/// "the budget still refuses: …", as for any budget hold."
#[test]
fn continue_before_raising_the_orchestrator_s_budget_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, held) = orchestrator_held(dir.path());
    let before = events(&k).len();
    let message = refusal(answer(&mut k, &held, "continue"));
    assert!(
        message.contains("the budget still refuses"),
        "not refused by the budget: {message}"
    );
    assert_eq!(events(&k).len(), before, "something was logged");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        orchestrator_invoked_after(&ev, held.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
    assert!(!k.goal_finished(goal));
}

/// Behavior: "`stop` on an orchestrator budget hold stops the goal, as
/// today. [default]"
#[test]
fn stop_on_an_orchestrator_budget_hold_stops_the_goal() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, held) = orchestrator_held(dir.path());
    ok(answer(&mut k, &held, "stop"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert_eq!(of_type(&ev, "goal.failed").len(), 1, "{:?}", types(&ev));
    assert!(
        matches!(k.state().goals[&goal].status, GoalStatus::Failed { .. }),
        "{:?}",
        types(&ev)
    );
    assert!(routed_after(&ev, held.seq).is_empty(), "{:?}", types(&ev));
    let second = the_need(&ev, NEED_TWO);
    assert_eq!(writer_invoked_after(&ev, second, held.seq), 0);
}

// -- a hold from before this change --------------------------------------------------

/// Done when: "A hold already in the log from before this change (an
/// orchestrator hold raised on the whole goal's usage) is cleared by
/// `continue` once the orchestrator's own use is under its budget, with no
/// restart and no other answer."
///
/// The log from before: the goal's roles used 41 calls (the planner, 39
/// chores, the writer), then the writer's need was blocked and the
/// orchestrator invoked and started for it; the kernel stopped there. What
/// the kernel before this change then logged is appended as it logged it
/// (seen on that kernel with this same installation): the orchestrator's
/// first model call refused by the goal's 41 calls against the
/// orchestrator's 40, held for the human. The kernel is then opened on that
/// log, as after an upgrade, and `continue` is answered with no policy
/// changed.
#[test]
fn a_hold_from_before_on_the_whole_goal_s_use_is_cleared_by_continue() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        chores: 39,
        second_need: false,
        ..Setup::default()
    };
    let cfg = setup(dir.path(), &s);
    let cfg_path = write_config(dir.path(), &cfg);
    let data = dir.path().join("data");
    // The pack's budget is raised, so that its roles are not held.
    {
        let mut k = open(dir.path(), &cfg);
        ok(set_policy(
            &mut k,
            "budget.model_calls",
            json!(800),
            "notes",
        ));
    }
    let killed = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(&data)
        .arg("--config")
        .arg(&cfg_path)
        .args([
            "--pack",
            "notes",
            "--goal",
            "Write the invitation to the archive",
        ])
        .args(["--until-idle"])
        .env("BYLEAVE_TEST_CRASH", "after:role.started:42")
        .stdout(std::fs::File::create(dir.path().join("killed.out")).unwrap())
        .stderr(std::fs::File::create(dir.path().join("killed.err")).unwrap())
        .spawn()
        .unwrap();
    let mut p = Stopped(killed);
    let deadline = Instant::now() + Duration::from_secs(300);
    while p.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the kernel did not stop");
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(p);
    let held = {
        let mut log = EventLog::open(data.join("log.db")).unwrap();
        let ev = log.read_all().unwrap();
        the_need(&ev, NEED_ONE);
        assert_eq!(
            of_type(&ev, "model.called").len(),
            41,
            "the goal's calls before the orchestrator's: {:?}",
            types(&ev)
        );
        let invoked = orchestrator_invoked_after(&ev, 0);
        assert_eq!(invoked.len(), 1, "{:?}", types(&ev));
        let invoked = invoked[0].clone();
        assert_eq!(
            ev.last().unwrap().event_type,
            "role.started",
            "the kernel did not stop as the orchestrator started: {:?}",
            types(&ev)
        );
        let mut raised = NewEvent::new(
            "escalation.raised",
            Scope::pack("orchestrator").unwrap(),
            Actor::Kernel,
            json!({
                "question": "A budget stopped the work of `orchestrator`: model call refused: \
                             the budget of 40 model calls is reached. It waits for you. Raise \
                             the budget (`byleave policy set KEY VALUE --pack notes` for the \
                             pack's, `--global` for the daily ones every pack shares), then \
                             answer `continue`; or answer `stop` to stop the goal.",
                "options": ["continue", "stop"],
                "hold": {
                    "role": "orchestrator",
                    "reason": "model call refused: the budget of 40 model calls is reached"
                },
            }),
        )
        .schema_version(2)
        .caused_by(invoked.id);
        raised.goal = invoked.goal;
        log.append(raised).unwrap()
    };
    let mut k = open(dir.path(), &cfg);
    k.run_until_idle().unwrap();
    let before = events(&k);
    assert!(
        routed_after(&before, 0).is_empty(),
        "the kernel routed the need before the hold was answered: {:?}",
        types(&before)
    );
    ok(answer(&mut k, &held, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        !orchestrator_invoked_after(&ev, held.seq).is_empty(),
        "the orchestrator was not invoked again: {:?}",
        types(&ev)
    );
    assert_eq!(
        routed_after(&ev, held.seq).len(),
        1,
        "the need was not routed: {:?}",
        types(&ev)
    );
}

// -- the command line -------------------------------------------------------------------

/// A process this test started, stopped by its own handle when dropped.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Run `byleave` with `args` to its end (at most a minute), its output in
/// files under `out`: the exit status, stdout and stderr.
fn byleave(out: &Path, name: &str, args: &[&std::ffi::OsStr]) -> (bool, String, String) {
    let stdout = out.join(format!("{name}.out"));
    let stderr = out.join(format!("{name}.err"));
    let child = Command::new(bin("byleave"))
        .args(args)
        .stdin(Stdio::null())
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
        std::fs::read_to_string(&stderr).unwrap_or_default(),
    )
}

/// The kernel of the installation in `root`, run by `byleave run` until
/// dropped, once its human channel answers.
fn run_kernel(root: &Path) -> Stopped {
    let data = root.join("data");
    let kernel = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(&data)
        .arg("--config")
        .arg(root.join("byleave.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let kernel = Stopped(kernel);
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(&data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

/// `byleave policy --data D set KEY VALUE --pack orchestrator`.
fn cli_set_orchestrator(root: &Path, key: &str, value: &str) -> (bool, String, String) {
    let data = root.join("data");
    byleave(
        root,
        &format!("set-{key}"),
        &[
            "policy".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
            "set".as_ref(),
            key.as_ref(),
            value.as_ref(),
            "--pack".as_ref(),
            "orchestrator".as_ref(),
        ],
    )
}

/// Done when: "With an orchestrator configured, `byleave policy set
/// budget.model_calls N --pack orchestrator` succeeds and is logged as a
/// `policy.changed` in the `orchestrator` scope", by the command line.
#[test]
fn byleave_policy_set_pack_orchestrator_succeeds_and_is_logged_in_its_scope() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &setup(dir.path(), &Setup::default()));
    let kernel = run_kernel(dir.path());
    let (ok, out, err) = cli_set_orchestrator(dir.path(), "budget.model_calls", "200");
    drop(kernel);
    assert!(ok, "{out}{err}");
    let log = EventLog::open(dir.path().join("data").join("log.db")).unwrap();
    let ev = log.read_all().unwrap();
    assert!(
        of_type(&ev, "policy.changed")
            .iter()
            .any(|c| c.scope.as_str() == "orchestrator"
                && c.payload["key"] == "budget.model_calls"
                && c.payload["new"] == json!(200)),
        "{:?}",
        types(&ev)
    );
}

/// `byleave policy`'s output, from the running kernel of `root`.
fn cli_policy(root: &Path) -> String {
    let data = root.join("data");
    let (read, text, err) = byleave(
        root,
        "policy",
        &["policy".as_ref(), "--data".as_ref(), data.as_os_str()],
    );
    assert!(read, "{text}{err}");
    text
}

/// The budgets line `byleave policy` shows for the orchestrator, as for a
/// pack: the first line naming `budget.model_calls` after the one naming
/// `orchestrator`.
fn orchestrator_budgets_line(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("`orchestrator`"))
        .unwrap_or_else(|| panic!("no line for the orchestrator:\n{text}"));
    lines[at + 1..]
        .iter()
        .take_while(|l| !l.contains("pack `"))
        .find(|l| l.contains("(budget.model_calls)"))
        .unwrap_or_else(|| panic!("no budgets for the orchestrator:\n{text}"))
        .to_string()
}

/// Behavior: "`byleave policy` (the policy read) shows the orchestrator's
/// rows as it shows a pack's. [default]" Behavior: "Its budget: the
/// `orchestrator` scope's policy row for the key, else
/// `policy::default_value` (40 model calls, the default spend, 40 actions),
/// as a pack without its own value gets today. [default]" Nothing set.
#[test]
fn byleave_policy_shows_the_orchestrator_s_default_budgets_as_a_pack_s() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &setup(dir.path(), &Setup::default()));
    let kernel = run_kernel(dir.path());
    let text = cli_policy(dir.path());
    drop(kernel);
    let budgets = orchestrator_budgets_line(&text);
    assert!(
        budgets.contains("40 model calls (budget.model_calls)"),
        "{budgets}"
    );
    assert!(budgets.contains("40 actions (budget.actions)"), "{budgets}");
    assert!(
        budgets.contains("(budget.spend_micros = 1000000)"),
        "{budgets}"
    );
}

/// Behavior: "`byleave policy` (the policy read) shows the orchestrator's
/// rows as it shows a pack's. [default]" A value the owner set.
#[test]
fn byleave_policy_shows_the_orchestrator_s_budget_the_owner_set() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &setup(dir.path(), &Setup::default()));
    let kernel = run_kernel(dir.path());
    let (set, out, err) = cli_set_orchestrator(dir.path(), "budget.model_calls", "200");
    assert!(set, "{out}{err}");
    let text = cli_policy(dir.path());
    drop(kernel);
    let budgets = orchestrator_budgets_line(&text);
    assert!(
        budgets.contains("200 model calls (budget.model_calls)"),
        "{budgets}"
    );
}

/// What the user sees and does: "They run `byleave policy --data D set
/// budget.model_calls 200 --pack orchestrator`, then `byleave answer <id>
/// continue`, and the goal goes on."
#[test]
fn by_the_command_line_raising_the_orchestrator_s_budget_and_continuing_lets_the_goal_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, held) = orchestrator_held(dir.path());
    drop(k);
    let kernel = run_kernel(dir.path());
    let data = dir.path().join("data");
    let (set, out, err) = cli_set_orchestrator(dir.path(), "budget.model_calls", "200");
    assert!(set, "{out}{err}");
    let id = held.id.to_string();
    let (answered, out, err) = byleave(
        dir.path(),
        "answer",
        &[
            "answer".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
            id.as_ref(),
            "continue".as_ref(),
        ],
    );
    assert!(answered, "{out}{err}");
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let r = human::request(
            &data,
            HumanRequest::GoalResult {
                goal: goal.to_string(),
            },
        )
        .unwrap();
        let HumanResponse::Ok { result } = r else {
            panic!("the goal's result was refused: {r:?}");
        };
        if result["output"]["summary"] == DONE_BOTH {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the goal did not go on: {result}"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    drop(kernel);
}
