//! Functional tests for issue #137 (D-122, P-42 parts 1 to 3): the kernel
//! holds a task for the human when its role keeps repeating the same step
//! (same tool, same arguments, same observation), as it holds a task whose
//! budget runs out. The limit is the policy key `repeat_limit`, 3 by
//! default. Written from the brief alone, before the build. They run the
//! real binaries, with a scripted model and scripted tools (the workspace
//! tool for the one line about an observation that changes). Windows only
//! until the Linux sandbox exists (D-26).
//!
//! The scripted model answers by the step the role is at: the role's prompt
//! numbers its steps so far ("\n4. Action `…"), so a rule that looks for
//! the latest number gives the role's next move.
//!
//! Run alone: `cargo test -p by-your-leave --test d122_repeat_hold`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, EventLog, GoalId};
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
            "by-your-leave-tool-workspace",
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

// -- the installation ---------------------------------------------------------

const PACK: &str = "loops";
const ROLE: &str = "looper";
const PLANNER: &str = "INSTRUCTIONS-PLANNER-LOOPS";
const LOOPER: &str = "INSTRUCTIONS-LOOPER-LOOPS";
/// The brief of a plan's first and second items, when it has two.
const BRIEF_ONE: &str = "Look at the notes";
const BRIEF_TWO: &str = "Look at the notes again";
/// The summary of the work the role hands in. A later task is given the
/// earlier one's result, so its prompt carries this and the earlier's does
/// not.
const HANDED_IN: &str = "HANDED-IN-BY-AN-EARLIER-TASK";
/// What the scripted `t.look` and `t.other` always return, whatever the
/// arguments: an unchanged result.
const UNCHANGED: &str = "the notes are as they were";

fn act(tool: &str, arguments: Value) -> String {
    json!({ "action": { "tool": tool, "arguments": arguments } }).to_string()
}

fn work(summary: &str) -> String {
    json!({ "work": { "summary": summary } }).to_string()
}

/// Step A: read the notes. Its result never changes.
fn a() -> String {
    act("t.look", json!({ "path": "notes.md" }))
}

/// Step B: another tool, its result unchanged too.
fn b() -> String {
    act("t.other", json!({ "path": "notes.md" }))
}

/// A step that is new: `t.look` on a path of its own, same result.
fn new_look(n: usize) -> String {
    act("t.look", json!({ "path": format!("other-{n}.md") }))
}

/// An action that fails when run.
fn broken() -> String {
    act("t.broken", json!({ "path": "notes.md" }))
}

/// An action the policy rejects: class 3, rejected until approvals are
/// signed by an owner device (D-58), and none is enrolled here.
fn irreversible() -> String {
    act("t.erase", json!({ "path": "notes.md" }))
}

/// An action that waits for the owner: class 2, at the default threshold.
fn publish() -> String {
    act("t.publish", json!({ "to": "the site" }))
}

/// A write through the workspace tool, the same each time.
fn write_note() -> String {
    act(
        "workspace.write",
        json!({ "path": "note.md", "content": "hello" }),
    )
}

/// What the role does once it has made all its moves.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    /// It hands in its work.
    Work,
    /// It makes its last move again, forever.
    Repeat,
}

/// The rules for a role whose instructions are `marker`: `moves[i]` is its
/// move after `i` steps; after all of them, `then`.
fn moves_rules(marker: &str, moves: &[String], then: Then) -> Vec<Value> {
    let n = moves.len();
    let mut rules = Vec::new();
    for i in (1..=n).rev() {
        let text = if i < n {
            moves[i].clone()
        } else if then == Then::Work {
            work(HANDED_IN)
        } else {
            moves[n - 1].clone()
        };
        rules.push(json!({ "when_contains": format!("\n{i}. Action `"), "text": text }));
    }
    rules.push(json!({ "when_contains": marker, "text": moves[0] }));
    rules
}

/// How a test's installation differs from the usual one: a planner that
/// plans one task for `looper`, who makes `moves` and then `then`.
struct Setup {
    moves: Vec<String>,
    then: Then,
    /// Whether a planner plans the work. Without one, `looper` subscribes
    /// to `goal.submitted` and works on the goal itself.
    planned: bool,
    /// A second plan item for `looper`, after the first, in which it makes
    /// step A forever: told apart by the first's result in its prompt.
    second: bool,
    /// The pack's own `limits`.
    limits: Option<Value>,
    /// A git working tree for the workspace tool, granted to `looper`.
    workspace: Option<PathBuf>,
    /// `deadlines.escalation_s`.
    deadline_s: Option<u64>,
}

impl Setup {
    fn new(moves: Vec<String>, then: Then) -> Self {
        Self {
            moves,
            then,
            planned: true,
            second: false,
            limits: None,
            workspace: None,
            deadline_s: None,
        }
    }

    /// A role that makes step A forever.
    fn forever_a() -> Self {
        Self::new(vec![a()], Then::Repeat)
    }
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Scripted tools: `t.look` and `t.other` (class 0, the same result
/// whatever the arguments), `t.broken` (class 0, fails), `t.erase`
/// (class 3, which the policy rejects) and `t.publish` (class 2, waits for
/// the owner at the default threshold).
fn scripted_tools(root: &Path) -> PathBuf {
    let tools = root.join("tools");
    let tool = |name: &str, class: u8| {
        json!({
            "name": name, "description": name, "input_schema": { "type": "object" },
            "class": class, "class_from_arguments": false, "undo": null,
            "undo_window_s": null, "cost_estimate_micros": 0, "simulator": false
        })
    };
    write_file(
        &tools.join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [
                tool("t.look", 0), tool("t.other", 0), tool("t.broken", 0),
                tool("t.erase", 3), tool("t.publish", 2)
            ]
        })
        .to_string(),
    );
    tools
}

/// Write the pack and the tools under `root`; the installation's
/// configuration.
fn setup(root: &Path, s: &Setup) -> Value {
    let mut tools = vec!["t.look", "t.other", "t.broken", "t.erase", "t.publish"];
    if s.workspace.is_some() {
        tools.push("workspace.write");
    }
    let mut looper = json!({
        "name": ROLE, "model": "m", "instructions": LOOPER, "tools": tools,
        "output_schema": { "type": "object", "required": ["summary"] }
    });
    let mut rules = Vec::new();
    let mut roles = Vec::new();
    if s.planned {
        let mut items = vec![json!({ "id": "first", "role": ROLE, "brief": BRIEF_ONE })];
        if s.second {
            items.push(json!({ "id": "second", "role": ROLE, "brief": BRIEF_TWO,
                               "after": ["first"] }));
        }
        rules.push(json!({ "when_contains": PLANNER,
                           "text": json!({ "work": { "items": items } }).to_string() }));
        let planner = json!({
            "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
            "model": "m", "instructions": PLANNER
        });
        roles.push(planner);
    } else {
        looper["subscribes"] = json!(["goal.submitted"]);
    }
    if s.second {
        // The second task makes A forever; its prompt carries the first's
        // result, the first's does not.
        rules.push(json!({ "when_contains": HANDED_IN, "text": a() }));
    }
    rules.extend(moves_rules(LOOPER, &s.moves, s.then));
    roles.push(looper);
    let mut pack = json!({
        "format": 1, "name": PACK, "version": "1.0.0",
        "description": "Keeps looking at the notes.",
        "roles": roles
    });
    if let Some(l) = &s.limits {
        pack["limits"] = l.clone();
    }
    write_file(
        &root.join("packs").join(PACK).join("pack.json"),
        &pack.to_string(),
    );
    let mut tool_dirs = vec![json!(scripted_tools(root))];
    let mut tool_settings = json!({ "scripted": {
        "results": {
            "t.look": { "text": UNCHANGED },
            "t.other": { "text": UNCHANGED }
        },
        "fail": { "t.broken": "the notes are locked" }
    } });
    if let Some(ws) = &s.workspace {
        tool_dirs.push(json!(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")
        ));
        tool_settings["workspace"] = json!({ "root": ws });
    }
    let mut cfg = json!({
        "packs": [PACK],
        "pack_dirs": [root.join("packs")],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "tool_dirs": tool_dirs,
        "tool_settings": tool_settings,
        "max_invocations_per_goal": 200
    });
    if let Some(d) = s.deadline_s {
        cfg["deadlines"] = json!({ "escalation_s": d });
    }
    cfg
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

/// Open the kernel of `s`, submit a goal and run until idle.
fn run(root: &Path, s: &Setup) -> (Kernel, GoalId) {
    let mut k = open(root, &setup(root, s));
    let goal = k.submit_goal("Keep the notes").unwrap();
    k.run_until_idle().unwrap();
    (k, goal)
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn set_policy(k: &mut Kernel, key: &str, value: Value) -> HumanResponse {
    k.handle_human(HumanRequest::SetPolicy {
        key: key.into(),
        value,
        pack: Some(PACK.into()),
        global: false,
    })
}

fn answer(k: &mut Kernel, escalation: &Event, answer: &str) -> HumanResponse {
    k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.to_string(),
        answer: answer.into(),
        note: None,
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

/// The holds raised: escalations whose options are `continue` and `stop`.
fn holds(ev: &[Event]) -> Vec<&Event> {
    of_type(ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.payload["options"] == json!(["continue", "stop"]))
        .collect()
}

/// The observations recorded: the steps.
fn observations(ev: &[Event]) -> Vec<&Event> {
    of_type(ev, "observation.recorded")
}

/// `looper`'s invocations.
fn looper_invoked(ev: &[Event]) -> Vec<&Event> {
    of_type(ev, "role.invoked")
        .into_iter()
        .filter(|e| e.payload["role"] == ROLE)
        .collect()
}

fn after<'a>(xs: &[&'a Event], seq: u64) -> Vec<&'a Event> {
    xs.iter().copied().filter(|e| e.seq > seq).collect()
}

fn before<'a>(xs: &[&'a Event], seq: u64) -> Vec<&'a Event> {
    xs.iter().copied().filter(|e| e.seq < seq).collect()
}

/// What the role proposed, in order: each action's tool and arguments.
fn proposed(ev: &[Event]) -> Vec<String> {
    of_type(ev, "action.proposed")
        .iter()
        .map(|e| format!("{} {}", e.payload["tool"], e.payload["arguments"]))
        .collect()
}

/// The one hold raised, after exactly `steps` steps, with no step and no
/// invocation of `looper` after the last of them.
fn held_after(ev: &[Event], steps: usize) -> Event {
    let h = holds(ev);
    let obs = observations(ev);
    assert_eq!(
        h.len(),
        1,
        "one hold, after {steps} steps; {} steps were recorded: {:?}",
        obs.len(),
        types(ev)
    );
    let held = h[0];
    assert_eq!(
        before(&obs, held.seq).len(),
        steps,
        "the steps before the hold; the role proposed {:#?}",
        proposed(ev)
    );
    assert!(
        after(&obs, held.seq).is_empty(),
        "a step after the hold: {:?}",
        types(ev)
    );
    let last = before(&obs, held.seq).last().unwrap().seq;
    assert!(
        after(&looper_invoked(ev), last).is_empty(),
        "the role was invoked after its last step: {:?}",
        types(ev)
    );
    held.clone()
}

/// The escalations waiting, as the human channel lists them.
fn waiting(k: &mut Kernel) -> Vec<Value> {
    ok(k.handle_human(HumanRequest::Escalations))
        .as_array()
        .unwrap()
        .clone()
}

/// The waiting escalation `id`, as listed.
fn listed(k: &mut Kernel, id: &Event) -> Value {
    waiting(k)
        .into_iter()
        .find(|v| v["id"] == json!(id.id.to_string()))
        .unwrap_or_else(|| panic!("the hold is not listed as waiting"))
}

/// The whole numbers a text names.
fn numbers(text: &str) -> Vec<u64> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// A goal held by the default limit: A made four times in a row.
fn held(root: &Path) -> (Kernel, GoalId, Event) {
    let (k, goal) = run(root, &Setup::forever_a());
    let held = held_after(&events(&k), 4);
    (k, goal, held)
}

// -- the default limit ------------------------------------------------------------

/// Done when: "With the default limit of 3: a role that proposes the same
/// action (same tool, same arguments) and gets the same observation for a
/// 4th time in a row (3 repeats of the first) is not invoked again."
#[test]
fn a_role_that_makes_the_same_step_a_4th_time_in_a_row_is_not_invoked_again() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = run(dir.path(), &Setup::forever_a());
    let ev = events(&k);
    held_after(&ev, 4);
    assert_eq!(
        looper_invoked(&ev).len(),
        4,
        "one invocation per step, none after the 4th: {:?}",
        types(&ev)
    );
    assert!(!k.goal_finished(goal), "the goal waits for the human");
}

/// Done when: "Instead the task is held: an escalation with options
/// `continue` and `stop`."
#[test]
fn the_task_is_held_by_an_escalation_with_continue_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, held) = held(dir.path());
    assert_eq!(held.payload["options"], json!(["continue", "stop"]));
    let ev = events(&k);
    let obs = observations(&ev);
    assert_eq!(
        held.goal.map(|g| g.task_id),
        obs[0].goal.map(|g| g.task_id),
        "the hold is not on the task"
    );
    assert_eq!(held.goal.unwrap().goal_id, goal);
}

// -- continue, stop, no answer ------------------------------------------------------

/// Done when: "Answering `continue` invokes the role again". Build notes:
/// "`continue` on this hold is always accepted".
#[test]
fn continue_on_the_hold_is_accepted_and_invokes_the_role_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, held) = held(dir.path());
    ok(answer(&mut k, &held, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        !after(&looper_invoked(&ev), held.seq).is_empty(),
        "the role was not invoked again: {:?}",
        types(&ev)
    );
}

/// Done when: "… and the count starts over: it is held again only after 3
/// more repeats in a row."
#[test]
fn after_continue_the_task_is_held_again_only_after_3_more_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _goal, first) = held(dir.path());
    ok(answer(&mut k, &first, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let h = holds(&ev);
    assert_eq!(h.len(), 2, "held again: {:?}", types(&ev));
    let second = h[1];
    let obs = observations(&ev);
    let between: Vec<&Event> = after(&obs, first.seq)
        .into_iter()
        .filter(|o| o.seq < second.seq)
        .collect();
    assert_eq!(between.len(), 3, "the steps between the holds");
    assert!(after(&obs, second.seq).is_empty(), "{:?}", types(&ev));
    assert_eq!(
        after(&looper_invoked(&ev), first.seq).len(),
        3,
        "the invocations after `continue`: {:?}",
        types(&ev)
    );
}

/// Done when: "Answering `stop` stops the goal, as `stop` on a budget hold
/// does."
#[test]
fn stop_on_the_hold_stops_the_goal() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, held) = held(dir.path());
    ok(answer(&mut k, &held, "stop"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        matches!(k.state().goals[&goal].status, GoalStatus::Failed { .. }),
        "{:?}",
        types(&ev)
    );
    assert_eq!(of_type(&ev, "goal.failed").len(), 1, "{:?}", types(&ev));
    assert!(
        after(&looper_invoked(&ev), held.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

/// Run the kernel on its clock until `stop` holds, for at most a minute and
/// a half: the deadline here is seconds long.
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
            "the kernel did not get there: the deadline did not fire"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Done when: "No answer by the escalation deadline stops the goal (D-36),
/// as for a budget hold."
#[test]
fn no_answer_by_the_escalation_deadline_stops_the_goal() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        deadline_s: Some(3),
        ..Setup::forever_a()
    };
    let (k, goal) = run(dir.path(), &s);
    let held = held_after(&events(&k), 4);
    let k = serve_until(k, move |k| k.goal_finished(goal));
    let ev = events(&k);
    assert!(
        matches!(k.state().goals[&goal].status, GoalStatus::Failed { .. }),
        "{:?}",
        types(&ev)
    );
    assert!(
        after(&looper_invoked(&ev), held.seq).is_empty(),
        "{:?}",
        types(&ev)
    );
}

// -- the limit: policy and pack ------------------------------------------------------

/// Done when: "`byleave policy set repeat_limit 5 --pack P` raises the limit
/// for pack P", through the human channel: held after 6 steps, 5 repeats.
#[test]
fn repeat_limit_5_set_for_the_pack_holds_after_5_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::forever_a()));
    let r = ok(set_policy(&mut k, "repeat_limit", json!(5)));
    assert_eq!(r["changed"], json!(true), "{r}");
    k.submit_goal("Keep the notes").unwrap();
    k.run_until_idle().unwrap();
    held_after(&events(&k), 6);
}

/// Done when: "A pack whose own policy sets `repeat_limit` to 2 loads and is
/// held after 2 repeats."
#[test]
fn a_pack_that_sets_repeat_limit_2_loads_and_is_held_after_2_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        limits: Some(json!({ "repeat_limit": 2 })),
        ..Setup::forever_a()
    };
    let (k, _goal) = run(dir.path(), &s);
    held_after(&events(&k), 3);
}

/// Done when: "A pack that sets it to 4 fails to load (FR-POL-6: a pack may
/// only tighten)."
#[test]
fn a_pack_that_sets_repeat_limit_4_fails_to_load_as_it_may_only_tighten() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        limits: Some(json!({ "repeat_limit": 4 })),
        ..Setup::forever_a()
    };
    let cfg = setup(dir.path(), &s);
    let path = write_config(dir.path(), &cfg);
    let loaded = Config::load(&path)
        .map_err(|e| e.to_string())
        .and_then(|c| {
            Kernel::open(&dir.path().join("data"), c, options()).map_err(|e| e.to_string())
        });
    let Err(why) = loaded else {
        panic!("the pack loaded with a looser repeat_limit");
    };
    assert!(
        why.contains("repeat_limit") && why.contains("tighten"),
        "it did not fail because a pack may only tighten `repeat_limit`: {why}"
    );
}

/// Behavior: "`repeat_limit` must be an integer of at least 1." The least
/// limit is taken: held after the first repeat.
#[test]
fn repeat_limit_1_is_accepted_and_holds_after_the_first_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::forever_a()));
    ok(set_policy(&mut k, "repeat_limit", json!(1)));
    let ev = events(&k);
    let changed = of_type(&ev, "policy.changed");
    assert_eq!(changed.len(), 1, "{:?}", types(&ev));
    assert_eq!(changed[0].scope.as_str(), PACK);
    assert_eq!(changed[0].payload["key"], json!("repeat_limit"));
    assert_eq!(changed[0].payload["new"], json!(1));
    k.submit_goal("Keep the notes").unwrap();
    k.run_until_idle().unwrap();
    held_after(&events(&k), 2);
}

/// Behavior: "`byleave policy set repeat_limit 0` (or a non-integer) is
/// refused [default]." Refused: nothing is logged, and the limit stays 3.
fn refused_and_the_limit_stays_3(value: Value) {
    let dir = tempfile::tempdir().unwrap();
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::forever_a()));
    let before = events(&k).len();
    let r = set_policy(&mut k, "repeat_limit", value.clone());
    assert!(
        matches!(r, HumanResponse::Error { .. }),
        "repeat_limit {value} was not refused: {r:?}"
    );
    assert_eq!(events(&k).len(), before, "something was logged");
    k.submit_goal("Keep the notes").unwrap();
    k.run_until_idle().unwrap();
    held_after(&events(&k), 4);
}

#[test]
fn repeat_limit_0_is_refused_and_the_limit_stays_3() {
    refused_and_the_limit_stays_3(json!(0));
}

#[test]
fn a_fractional_repeat_limit_is_refused_and_the_limit_stays_3() {
    refused_and_the_limit_stays_3(json!(2.5));
}

#[test]
fn a_repeat_limit_that_is_not_a_number_is_refused_and_the_limit_stays_3() {
    refused_and_the_limit_stays_3(json!("three"));
}

#[test]
fn a_negative_repeat_limit_is_refused_and_the_limit_stays_3() {
    refused_and_the_limit_stays_3(json!(-1));
}

// -- what a step is, and what repeats ----------------------------------------------

/// Behavior: "A step … repeats when its tool, its arguments and its
/// observation are all identical to those of an earlier step". The same
/// write through the workspace tool: the first commits, each later one
/// answers that nothing was committed. So the 2nd differs from the 1st, and
/// only the 3rd, 4th and 5th repeat: held after 5 steps, not 4.
#[test]
fn a_step_whose_observation_differs_is_not_a_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "-q", "--allow-empty", "-m", "start"][..],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let s = Setup {
        workspace: Some(ws),
        ..Setup::new(vec![write_note()], Then::Repeat)
    };
    let (k, _goal) = run(dir.path(), &s);
    let ev = events(&k);
    let obs = observations(&ev);
    assert!(obs.len() >= 2, "{:?}", types(&ev));
    assert_ne!(
        obs[0].payload, obs[1].payload,
        "the first write's observation is the second's: the line cannot be tested this way"
    );
    held_after(&ev, 5);
}

/// Behavior: "A step … repeats when its tool, its arguments and its
/// observation are all identical". The same tool and result, other
/// arguments each time: no step repeats, and the role is never held; the
/// last step, made 4 times in a row, is.
#[test]
fn steps_with_other_arguments_are_not_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let moves: Vec<String> = (1..=6).map(new_look).collect();
    let (k, _goal) = run(dir.path(), &Setup::new(moves, Then::Repeat));
    held_after(&events(&k), 9);
}

/// Behavior: "For a goal whose role works without a plan, the goal is the
/// task [default]."
#[test]
fn a_role_working_without_a_plan_is_held_on_the_goal() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        planned: false,
        ..Setup::forever_a()
    };
    let (k, goal) = run(dir.path(), &s);
    let held = held_after(&events(&k), 4);
    assert_eq!(held.goal.unwrap().goal_id, goal);
    assert!(!k.goal_finished(goal));
}

/// Behavior: "A step that is not a repeat ends the run: the count goes back
/// to 0." A three times (2 repeats), then B four times: held after B's 4th,
/// the 7th step, not at B's 2nd.
#[test]
fn a_step_that_is_not_a_repeat_ends_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(vec![a(), a(), a(), b()], Then::Repeat);
    let (k, _goal) = run(dir.path(), &s);
    held_after(&events(&k), 7);
}

/// Behavior: "Alternating between two actions counts. With A, B, A, B, A,
/// each with an unchanged result, steps 3, 4 and 5 each repeat an earlier
/// step, so the task is held after step 5."
#[test]
fn alternating_between_two_actions_is_held_after_step_5() {
    let dir = tempfile::tempdir().unwrap();
    let moves: Vec<String> = (0..10)
        .map(|i| if i % 2 == 0 { a() } else { b() })
        .collect();
    let (k, _goal) = run(dir.path(), &Setup::new(moves, Then::Repeat));
    held_after(&events(&k), 5);
}

/// Behavior: "Reading the same unchanged file now and then, among steps that
/// are new, never reaches the limit." A between new steps, five times; then
/// A in a row: held only once A has repeated 3 times in a row (steps 9, 10
/// and 11).
#[test]
fn reading_the_same_unchanged_file_now_and_then_never_reaches_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut moves = Vec::new();
    for n in 1..=4 {
        moves.push(a());
        moves.push(new_look(n));
    }
    moves.push(a());
    let (k, _goal) = run(dir.path(), &Setup::new(moves, Then::Repeat));
    held_after(&events(&k), 11);
}

/// Behavior: "Steps of different tasks are never compared, even in one
/// goal." Two tasks of one goal for the same role: the first makes A three
/// times and hands in its work, the second makes A forever. The second is
/// held after its own 4th step, not its 1st; the first is never held.
#[test]
fn steps_of_different_tasks_are_never_compared() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        second: true,
        ..Setup::new(vec![a(), a(), a()], Then::Work)
    };
    let (k, _goal) = run(dir.path(), &s);
    let ev = events(&k);
    let completed = of_type(&ev, "task.completed");
    assert_eq!(
        completed.len(),
        1,
        "the first task did not complete: {:?}",
        types(&ev)
    );
    let first_task = completed[0].goal.unwrap().task_id;
    let held = held_after(&ev, 7);
    assert_ne!(
        held.goal.unwrap().task_id,
        first_task,
        "the first task was held"
    );
    let second_steps: Vec<&Event> = observations(&ev)
        .into_iter()
        .filter(|o| o.goal.unwrap().task_id == held.goal.unwrap().task_id)
        .collect();
    assert_eq!(second_steps.len(), 4, "the second task's steps");
}

/// Behavior: "An action that was not executed (rejected, refused, failed,
/// or waiting) is not a step: it neither counts nor ends the run [default]."
/// Failed: A, A, a failure, A, A: held after the 4th A.
#[test]
fn a_failed_action_does_not_end_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(vec![a(), a(), broken(), a()], Then::Repeat);
    let (k, _goal) = run(dir.path(), &s);
    let ev = events(&k);
    held_after(&ev, 4);
    assert_eq!(of_type(&ev, "action.failed").len(), 1, "{:?}", types(&ev));
}

/// Behavior: "… it neither counts …". The same failing action four times in
/// a row, then A forever: held after A's 4th, not at the 4th failure.
#[test]
fn a_failed_action_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(
        vec![broken(), broken(), broken(), broken(), a()],
        Then::Repeat,
    );
    let (k, _goal) = run(dir.path(), &s);
    let ev = events(&k);
    held_after(&ev, 4);
    assert_eq!(of_type(&ev, "action.failed").len(), 4, "{:?}", types(&ev));
}

/// Behavior: "An action that was not executed (rejected, refused …) is not a
/// step". Rejected by the policy (class 3, D-58): A, A, the rejected one,
/// A, A: held after the 4th A.
#[test]
fn an_action_the_policy_rejects_does_not_end_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(vec![a(), a(), irreversible(), a()], Then::Repeat);
    let (k, _goal) = run(dir.path(), &s);
    let ev = events(&k);
    held_after(&ev, 4);
    assert_eq!(of_type(&ev, "action.rejected").len(), 1, "{:?}", types(&ev));
}

/// Behavior: "After `continue`, later steps are still compared with every
/// earlier step of the task, including those before the hold; only the
/// count restarts." A four times, held; `continue`; then B, then A: the A
/// after B repeats the A of before the hold, so held again after 3 more A.
#[test]
fn after_continue_steps_are_still_compared_with_those_before_the_hold() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(vec![a(), a(), a(), a(), b(), a()], Then::Repeat);
    let (mut k, _goal) = run(dir.path(), &s);
    let first = held_after(&events(&k), 4);
    ok(answer(&mut k, &first, "continue"));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let h = holds(&ev);
    assert_eq!(h.len(), 2, "held again: {:?}", types(&ev));
    let obs = observations(&ev);
    assert_eq!(
        before(&obs, h[1].seq).len(),
        8,
        "the steps before the second hold: {:?}",
        types(&ev)
    );
}

// -- a restart -------------------------------------------------------------------------

/// Behavior: "The hold survives a kernel restart: it is an escalation in the
/// log". After a restart it still waits, as kind `repeat`, and the role is
/// not invoked.
#[test]
fn the_hold_survives_a_kernel_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, held) = held(dir.path());
    drop(k);
    let mut k = open(dir.path(), &setup(dir.path(), &Setup::forever_a()));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(
        after(&looper_invoked(&ev), held.seq).is_empty(),
        "the role was invoked after the restart: {:?}",
        types(&ev)
    );
    assert_eq!(listed(&mut k, &held)["kind"], json!("repeat"));
    assert!(!k.goal_finished(goal));
}

/// Behavior: "… the count is rebuilt from the log on replay, giving the same
/// result." A three times, then an action that waits for the owner; the
/// kernel restarts; the owner rejects it; the next A is A's 4th in a row
/// (the waiting action is not a step): held after it.
#[test]
fn the_count_is_rebuilt_from_the_log_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(vec![a(), a(), a(), publish(), a()], Then::Repeat);
    let cfg = setup(dir.path(), &s);
    let escalated = {
        let mut k = open(dir.path(), &cfg);
        k.submit_goal("Keep the notes").unwrap();
        k.run_until_idle().unwrap();
        let ev = events(&k);
        assert_eq!(observations(&ev).len(), 3, "{:?}", types(&ev));
        assert!(holds(&ev).is_empty(), "{:?}", types(&ev));
        let escalated = of_type(&ev, "action.escalated");
        assert_eq!(escalated.len(), 1, "the publish waits: {:?}", types(&ev));
        escalated[0].clone()
    };
    let mut k = open(dir.path(), &cfg);
    ok(answer(&mut k, &escalated, "reject"));
    k.run_until_idle().unwrap();
    held_after(&events(&k), 4);
}

// -- what the user sees ----------------------------------------------------------------

/// What the user sees and does: "`byleave escalations` shows the hold with
/// kind `repeat` [default]". The human channel's list, which the command
/// and the dashboard read.
#[test]
fn the_hold_is_listed_with_kind_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, held) = held(dir.path());
    let v = listed(&mut k, &held);
    assert_eq!(v["kind"], json!("repeat"), "{v}");
    assert_eq!(v["options"], json!(["continue", "stop"]), "{v}");
    assert_eq!(v["goal"], json!(goal.to_string()), "{v}");
}

/// What the user sees and does: "… and a question that names the role, the
/// tool, and how many times in a row it repeated with the same result. It
/// says to answer `continue` to let it go on, or `stop`."
#[test]
fn the_hold_s_question_names_the_role_the_tool_the_repeats_continue_and_stop() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, held) = held(dir.path());
    let q = held.payload["question"].as_str().unwrap_or_default();
    assert!(q.contains(ROLE), "the question does not name the role: {q}");
    assert!(
        q.contains("t.look"),
        "the question does not name the tool: {q}"
    );
    assert!(
        numbers(q).contains(&3),
        "the question does not say it repeated 3 times: {q}"
    );
    assert!(q.contains("`continue`"), "{q}");
    assert!(q.contains("`stop`"), "{q}");
}

/// What the user sees and does: the count the question names is the
/// limit in force: 2 for a pack that sets it.
#[test]
fn the_hold_s_question_names_the_repeats_of_the_limit_in_force() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup {
        limits: Some(json!({ "repeat_limit": 2 })),
        ..Setup::forever_a()
    };
    let (k, _goal) = run(dir.path(), &s);
    let held = held_after(&events(&k), 3);
    let q = held.payload["question"].as_str().unwrap_or_default();
    assert!(
        numbers(q).contains(&2),
        "the question does not say it repeated 2 times: {q}"
    );
}

// -- the command line ------------------------------------------------------------------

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

/// `byleave policy --data D set repeat_limit VALUE --pack loops`.
fn cli_set_repeat_limit(root: &Path, value: &str) -> (bool, String, String) {
    let data = root.join("data");
    byleave(
        root,
        &format!("set-repeat_limit-{value}"),
        &[
            "policy".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
            "set".as_ref(),
            "repeat_limit".as_ref(),
            value.as_ref(),
            "--pack".as_ref(),
            PACK.as_ref(),
        ],
    )
}

fn log_events(root: &Path) -> Vec<Event> {
    EventLog::open(root.join("data").join("log.db"))
        .unwrap()
        .read_all()
        .unwrap()
}

/// Done when: "`byleave policy set repeat_limit 5 --pack P` raises the limit
/// for pack P", by the command line: it succeeds, is logged in the pack's
/// scope, and a goal is then held after 5 repeats.
#[test]
fn byleave_policy_set_repeat_limit_5_raises_the_limit_for_the_pack() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), &Setup::forever_a());
    write_config(dir.path(), &cfg);
    let kernel = run_kernel(dir.path());
    let (set, out, err) = cli_set_repeat_limit(dir.path(), "5");
    drop(kernel);
    assert!(set, "{out}{err}");
    let ev = log_events(dir.path());
    assert!(
        of_type(&ev, "policy.changed")
            .iter()
            .any(|c| c.scope.as_str() == PACK
                && c.payload["key"] == "repeat_limit"
                && c.payload["new"] == json!(5)),
        "{:?}",
        types(&ev)
    );
    let mut k = open(dir.path(), &cfg);
    k.submit_goal("Keep the notes").unwrap();
    k.run_until_idle().unwrap();
    held_after(&events(&k), 6);
}

/// Behavior: "`byleave policy set repeat_limit 0` (or a non-integer) is
/// refused [default]", by the command line: it fails, and nothing is logged.
#[test]
fn byleave_policy_set_repeat_limit_0_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &setup(dir.path(), &Setup::forever_a()));
    let kernel = run_kernel(dir.path());
    let (set, out, err) = cli_set_repeat_limit(dir.path(), "0");
    drop(kernel);
    assert!(!set, "it was not refused: {out}{err}");
    let ev = log_events(dir.path());
    assert!(
        of_type(&ev, "policy.changed").is_empty(),
        "{:?}",
        types(&ev)
    );
}

/// What the user sees and does: "`byleave escalations` shows the hold with
/// kind `repeat` [default] and a question that names the role, the tool, and
/// how many times in a row it repeated … It says to answer `continue` to let
/// it go on, or `stop`."
#[test]
fn byleave_escalations_shows_the_hold_as_repeat_with_its_question() {
    let dir = tempfile::tempdir().unwrap();
    let (k, _goal, held) = held(dir.path());
    drop(k);
    let kernel = run_kernel(dir.path());
    let data = dir.path().join("data");
    let (listed, out, err) = byleave(
        dir.path(),
        "escalations",
        &["escalations".as_ref(), "--data".as_ref(), data.as_os_str()],
    );
    drop(kernel);
    assert!(listed, "{out}{err}");
    let head = format!("escalation {} (repeat)", held.id);
    let at = out
        .find(&head)
        .unwrap_or_else(|| panic!("no `{head}` in:\n{out}"));
    // The line after the head is the question.
    let question = out[at..].lines().nth(1).unwrap_or_default();
    assert!(question.contains(ROLE), "{out}");
    assert!(question.contains("t.look"), "{out}");
    assert!(numbers(question).contains(&3), "{out}");
    assert!(
        question.contains("continue") && question.contains("stop"),
        "{out}"
    );
}
