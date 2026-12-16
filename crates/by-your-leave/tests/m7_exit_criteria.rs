//! M7 exit criteria (`docs/ROADMAP.md`): the upward interface's four
//! operations, the orchestrator (a role the kernel hosts, D-46) splitting a
//! request into goals for different packs, a need that blocks a task until
//! the orchestrator has routed it to another pack (D-48), a tree of goals
//! bounded in depth, and budgets per pack and for the whole installation per
//! UTC day (D-47). They run the real binaries, with scripted models. Windows
//! only until the Linux sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{EscalationView, HumanRequest, HumanResponse, StatusView};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn need(text: &str) -> String {
    json!({ "need": { "text": text } }).to_string()
}

fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], event_type: &str) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type)
        .collect()
}

/// The text a role was sent in a `model.called` event.
fn request_text(k: &Kernel, call: &Event) -> String {
    let doc = k
        .log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    doc["request"].to_string()
}

const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";

/// Two packs, `notes` and `errands`, each with one role woken by its goals,
/// and with `extra` merged into each `pack.json`. The orchestrator, if
/// `orchestrator`, uses the same scripted model.
fn setup(root: &Path, rules: Value, orchestrator: bool, extra: Value, config: Value) -> PathBuf {
    for (name, marker, description) in [
        ("notes", NOTES, "Writes short notes and explanations."),
        (
            "errands",
            ERRANDS,
            "Plans errands and finds free time slots.",
        ),
    ] {
        let mut pack = json!({
            "format": 1, "name": name, "version": "1.0.0",
            "description": description,
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": marker,
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        });
        for (k, v) in extra.as_object().unwrap() {
            pack[k] = v.clone();
        }
        write_file(
            &root.join("packs").join(name).join("pack.json"),
            &pack.to_string(),
        );
    }
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [{
                "name": "t.none", "description": "a test tool",
                "input_schema": { "type": "object" }, "class": 0,
                "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    );
    let mut cfg = json!({
        "packs": ["notes", "errands"],
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 1_000_000, "output_micros_per_mtok": 1_000_000 }
        } }
    });
    if orchestrator {
        cfg["orchestrator"] = json!({ "model": "m", "instructions": ORCH });
    }
    for (k, v) in config.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn open(root: &Path, cfg: &Path) -> Kernel {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn submit(k: &mut Kernel, pack: Option<&str>, description: &str) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: pack.map(str::to_owned),
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
}

fn result(k: &mut Kernel, goal: GoalId) -> Value {
    ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }))
}

fn status(k: &mut Kernel) -> StatusView {
    serde_json::from_value(ok(k.handle_human(HumanRequest::Status))).unwrap()
}

// ---------------------------------------------------------------------------
// One client drives both packs through the same four operations (FR-UP-1).
// ---------------------------------------------------------------------------

#[test]
fn one_client_drives_both_packs_through_the_same_four_operations() {
    let dir = tempfile::tempdir().unwrap();
    // Each pack's role first asks the human, so the client has an
    // escalation to answer in each.
    let rules = json!([
        { "when_contains": "The human answered: Saturday", "text": work(json!({ "summary": "done" })) },
        { "text": json!({ "question": { "text": "Which day?", "options": ["Saturday", "Sunday"] } }).to_string() }
    ]);
    let cfg = setup(dir.path(), rules, false, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);

    // The same four requests, whichever pack: only the pack's name differs.
    let drive = |k: &mut Kernel, pack: &str| -> Value {
        let goal = submit(k, Some(pack), &format!("a goal for {pack}"));
        k.run_until_idle().unwrap();
        let s = status(k);
        let view = s.goals.iter().find(|g| g.id == goal.to_string()).unwrap();
        assert_eq!(view.pack, pack);
        let waiting = s
            .escalations
            .iter()
            .find(|e| e.goal.as_deref() == Some(&goal.to_string()))
            .unwrap_or_else(|| panic!("no escalation for {pack}: {:?}", s.escalations));
        ok(k.handle_human(HumanRequest::Answer {
            escalation: waiting.id.clone(),
            answer: "Saturday".into(),
            note: None,
        }));
        k.run_until_idle().unwrap();
        result(k, goal)
    };
    let notes = drive(&mut k, "notes");
    let errands = drive(&mut k, "errands");
    for r in [&notes, &errands] {
        assert_eq!(r["finished"], true, "{r}");
        assert_eq!(r["goal"]["status"], "produced", "{r}");
        assert_eq!(r["output"]["summary"], "done", "{r}");
    }
}

// ---------------------------------------------------------------------------
// A request spanning both domains is split into goals that run in parallel
// (FR-UP-2, FR-UP-4).
// ---------------------------------------------------------------------------

#[test]
fn a_request_spanning_both_domains_is_split_into_goals_that_run_in_parallel() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "sleep_ms": 1500, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "sleep_ms": 1500, "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ORCH, "text": route(json!([
            { "pack": "notes", "description": "Write a note about the party" },
            { "pack": "errands", "description": "Plan the shopping for the party" }
        ])) }
    ]);
    let cfg = setup(dir.path(), rules, true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    // Submitted to no pack: the orchestrator takes it (D-46).
    let request = submit(&mut k, None, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    let ev = events(&k);

    // The orchestrator routed on the descriptors alone: each pack's name and
    // description, and nothing of its roles.
    let routed = of_type(&ev, "goals.routed");
    assert_eq!(routed.len(), 1);
    let invoked = ev
        .iter()
        .find(|e| Some(e.id) == routed[0].caused_by)
        .unwrap();
    let call = ev
        .iter()
        .find(|e| e.event_type == "model.called" && e.caused_by == Some(invoked.id))
        .unwrap();
    let sent = request_text(&k, call);
    for expected in [
        "notes: Writes short notes",
        "errands: Plans errands",
        "Get ready for the party",
        // It is told a goal may name its project, and what happens if not.
        "`project` is optional",
        "leaves it out works in the project of the request",
    ] {
        assert!(sent.contains(expected), "missing {expected:?} in {sent}");
    }
    for hidden in [NOTES, ERRANDS, "writer"] {
        assert!(
            !sent.contains(hidden),
            "{hidden:?} reached the orchestrator"
        );
    }

    // Two goals, one per pack, each carrying its parent and the root: the
    // tree is in the log (FR-UP-4).
    let subs: Vec<&Event> = of_type(&ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.caused_by == Some(routed[0].id))
        .collect();
    assert_eq!(subs.len(), 2);
    let mut packs: Vec<&str> = subs.iter().map(|e| e.scope.as_str()).collect();
    packs.sort();
    assert_eq!(packs, ["errands", "notes"]);
    for s in &subs {
        assert_eq!(s.payload["parent"], request.to_string());
        assert_eq!(s.payload["depth"], 1);
        assert_eq!(s.goal.unwrap().root_goal_id, request);
        assert!(matches!(s.actor, by_your_leave::log::Actor::Orchestrator));
    }
    // In parallel: each started before the other handed in its work.
    let pos = |pred: &dyn Fn(&Event) -> bool| ev.iter().position(pred).unwrap();
    for (a, b) in [(0, 1), (1, 0)] {
        let started = pos(&|e: &Event| {
            e.event_type == "role.invoked"
                && e.goal.unwrap().goal_id == subs[a].goal.unwrap().goal_id
        });
        let done = pos(&|e: &Event| {
            e.event_type == "work.produced"
                && e.goal.unwrap().goal_id == subs[b].goal.unwrap().goal_id
        });
        assert!(started < done, "the goals ran one after the other");
    }
    // Every goal of the tree counts toward the root goal's budgets
    // (FR-UP-5): the orchestrator's call and each pack's.
    assert_eq!(k.state().used(request).model_calls, 3);
    // The request is completed once both are.
    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "completed", "{r}");
    // Its result shows what each of its goals did (B-85).
    let goals = r["goals"].as_array().expect("the request's goals");
    let mut summaries: Vec<&str> = goals
        .iter()
        .map(|g| {
            assert_eq!(g["goal"]["parent"], request.to_string());
            assert_eq!(g["finished"], true);
            g["output"]["summary"].as_str().unwrap()
        })
        .collect();
    summaries.sort();
    assert_eq!(summaries, ["a list", "a note"]);
    let s = status(&mut k);
    let sub = s
        .goals
        .iter()
        .find(|g| g.id == subs[0].goal.unwrap().goal_id.to_string())
        .unwrap();
    assert_eq!(sub.parent.as_deref(), Some(request.to_string().as_str()));
    assert_eq!(sub.root.as_deref(), Some(request.to_string().as_str()));
}

// ---------------------------------------------------------------------------
// A pack that hits a need outside its grants waits, the orchestrator routes
// the need to the other pack, and the first task resumes (FR-UP-3,
// FR-PACK-4).
// ---------------------------------------------------------------------------

fn need_rules(errands_sleep_ms: u64) -> Value {
    json!([
        { "when_contains": "It was met.", "text": work(json!({ "summary": "a note with the slot" })) },
        { "when_contains": "It was not met.", "text": work(json!({ "summary": "a note without it" })) },
        { "when_contains": ERRANDS, "sleep_ms": errands_sleep_ms,
          "text": work(json!({ "summary": "Saturday at ten" })) },
        { "when_contains": "NEED-SLOT", "text": route(json!([
            { "pack": "errands", "description": "Find a free slot on Saturday" }
        ])) },
        { "when_contains": NOTES, "text": need("NEED-SLOT: a free time slot on Saturday") }
    ])
}

#[test]
fn a_need_waits_is_routed_to_the_other_pack_and_the_task_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), need_rules(0), true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("notes"), "Write the invitation");
    k.run_until_idle().unwrap();
    let ev = events(&k);

    // The need names no provider: its payload is the text alone.
    let blocked = of_type(&ev, "task.blocked");
    assert_eq!(blocked.len(), 1);
    assert_eq!(
        blocked[0].payload,
        json!({ "need": "NEED-SLOT: a free time slot on Saturday" })
    );
    assert_eq!(blocked[0].scope.as_str(), "notes");

    // Routed to errands, as a goal under the notes goal.
    let sub = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.scope.as_str() == "errands")
        .unwrap();
    assert_eq!(sub.payload["parent"], goal.to_string());
    assert_eq!(sub.goal.unwrap().root_goal_id, goal);

    // The notes role waited: invoked once before the need and once after
    // it was resumed, with the outcome in its history.
    let resumed = of_type(&ev, "task.resumed");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].payload["met"], true);
    assert_eq!(resumed[0].payload["outcomes"][0]["pack"], "errands");
    assert_eq!(
        resumed[0].payload["outcomes"][0]["summary"],
        "Saturday at ten"
    );
    let notes_invocations: Vec<usize> = ev
        .iter()
        .enumerate()
        .filter(|(_, e)| e.event_type == "role.invoked" && e.scope.as_str() == "notes")
        .map(|(i, _)| i)
        .collect();
    let at = |e: &Event| ev.iter().position(|x| x.id == e.id).unwrap();
    assert_eq!(notes_invocations.len(), 2);
    assert!(notes_invocations[0] < at(blocked[0]));
    assert!(notes_invocations[1] > at(resumed[0]));
    let last_call = ev
        .iter()
        .rfind(|e| e.event_type == "model.called" && e.scope.as_str() == "notes")
        .unwrap();
    let sent = request_text(&k, last_call);
    assert!(sent.contains("You had a need: NEED-SLOT"), "{sent}");
    assert!(sent.contains("Saturday at ten"), "{sent}");

    let r = result(&mut k, goal);
    assert_eq!(r["finished"], true, "{r}");
    assert_eq!(r["output"]["summary"], "a note with the slot");
}

#[test]
fn a_need_with_no_outcome_by_its_deadline_times_out() {
    let dir = tempfile::tempdir().unwrap();
    // The goal routed for the need takes longer than the need may wait.
    let cfg = setup(
        dir.path(),
        need_rules(4000),
        true,
        json!({ "deadlines": { "need_s": 1 } }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("notes"), "Write the invitation");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert_eq!(of_type(&ev, "task.timed_out").len(), 1);
    assert!(
        of_type(&ev, "task.resumed").is_empty(),
        "a timed-out need resumed"
    );
    let r = result(&mut k, goal);
    assert_eq!(r["goal"]["status"], "failed", "{r}");
    assert!(
        r["goal"]["detail"]
            .as_str()
            .unwrap()
            .contains("need was not met"),
        "{r}"
    );
}

/// D-112 (amends D-48): a need no pack can meet no longer resumes at once
/// as not met; it goes to the human, and the role waits for the answer.
#[test]
fn a_need_no_pack_can_meet_goes_to_the_human() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "the human answered it: the moon can wait", "text": work(json!({ "summary": "done without" })) },
        { "when_contains": "NEED-MOON", "text": route(json!([])) },
        { "when_contains": NOTES, "text": need("NEED-MOON: a trip to the moon") }
    ]);
    let cfg = setup(dir.path(), rules, true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("notes"), "Write about the trip");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(of_type(&ev, "task.resumed").is_empty(), "resumed at once");
    let asked: Vec<&Event> = of_type(&ev, "escalation.raised")
        .into_iter()
        .filter(|e| e.payload.get("need").is_some())
        .collect();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].payload["quoted"]
            .to_string()
            .contains("no pack can meet this need")
    );
    let r = k.handle_human(HumanRequest::Answer {
        escalation: asked[0].id.to_string(),
        answer: "answer".into(),
        note: Some("the moon can wait".into()),
    });
    assert!(matches!(r, HumanResponse::Ok { .. }), "{r:?}");
    k.run_until_idle().unwrap();
    assert_eq!(result(&mut k, goal)["output"]["summary"], "done without");
}

// ---------------------------------------------------------------------------
// No pack contains a reference to another pack (FR-PACK-4).
// ---------------------------------------------------------------------------

#[test]
fn no_pack_contains_a_reference_to_another_pack() {
    // The example packs: no file of one names the other.
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/packs");
    let names: Vec<String> = std::fs::read_dir(&packs)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.len() >= 2);
    fn texts(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                texts(&p, out);
            } else {
                out.push((p.clone(), std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    for name in &names {
        let mut files = Vec::new();
        texts(&packs.join(name), &mut files);
        for (path, text) in files {
            for other in names.iter().filter(|o| *o != name) {
                assert!(
                    !text.to_lowercase().contains(&other.to_lowercase()),
                    "{} names pack `{other}`",
                    path.display()
                );
            }
        }
    }
    // The pack format has no field that could name another pack, and a need
    // carries its text alone: a provider added to it is not kept.
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([]),
        true,
        json!({ "needs_from": "errands" }),
        json!({}),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(err.contains("needs_from"), "{err}");
    let p = by_your_leave::protocol::proposal::Proposal::parse(
        &json!({ "need": { "text": "a slot", "pack": "errands" } }),
    )
    .unwrap();
    assert_eq!(
        p,
        by_your_leave::protocol::proposal::Proposal::Need("a slot".into())
    );
    // No pack may take the orchestrator's name.
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([]),
        false,
        json!({}),
        json!({ "packs": ["notes", "orchestrator"] }),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(err.contains("orchestrator"), "{err}");
}

// ---------------------------------------------------------------------------
// Two packs that need each other stop at the depth limit (FR-UP-5).
// ---------------------------------------------------------------------------

#[test]
fn two_packs_that_need_each_other_stop_at_the_depth_limit() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "It was not met.", "text": work(json!({ "summary": "gave up" })) },
        { "when_contains": "It was met.", "text": work(json!({ "summary": "done" })) },
        { "when_contains": "NEED-ERR", "text": route(json!([
            { "pack": "errands", "description": "Do the errand" }
        ])) },
        { "when_contains": "NEED-NOTE", "text": route(json!([
            { "pack": "notes", "description": "Write the note" }
        ])) },
        { "when_contains": NOTES, "text": need("NEED-ERR: an errand") },
        { "when_contains": ERRANDS, "text": need("NEED-NOTE: a note") }
    ]);
    let cfg = setup(dir.path(), rules, true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    let root = submit(&mut k, Some("notes"), "Start the loop");
    k.run_until_idle().unwrap();
    let ev = events(&k);

    let depths: Vec<u64> = of_type(&ev, "goal.submitted")
        .iter()
        .map(|e| e.payload["depth"].as_u64().unwrap_or(0))
        .collect();
    assert_eq!(depths, [0, 1, 2, 3], "the tree grew past its limit of 3");
    let stopped = of_type(&ev, "task.resumed")
        .into_iter()
        .find(|e| e.payload["met"] == false)
        .unwrap();
    assert!(
        stopped.payload["reason"]
            .as_str()
            .unwrap()
            .contains("depth limit of 3"),
        "{}",
        stopped.payload
    );
    // Every goal of the tree is finished, and all share the root.
    for e in of_type(&ev, "goal.submitted") {
        let g = e.goal.unwrap();
        assert_eq!(g.root_goal_id, root);
        assert!(k.goal_finished(g.goal_id));
    }
}

// ---------------------------------------------------------------------------
// Two packs each within their own limits are stopped by a global limit
// (FR-POL-3, D-47).
// ---------------------------------------------------------------------------

#[test]
fn two_packs_each_within_their_own_limits_are_stopped_by_a_global_limit() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    // Each pack may make two model calls a day; together, only three.
    let cfg = setup(
        dir.path(),
        rules,
        false,
        json!({ "limits": { "budget.day.model_calls": 2 } }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let r = ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(3),
        pack: None,
        global: true,
    }));
    assert_eq!(r["changed"], true);
    let mut goals = Vec::new();
    for pack in ["notes", "errands", "notes", "errands"] {
        goals.push(submit(&mut k, Some(pack), "a goal"));
        k.run_until_idle().unwrap();
    }
    for g in &goals[..3] {
        assert_eq!(result(&mut k, *g)["goal"]["status"], "produced");
    }
    // The fourth is errands' second call: within its own limit, past the
    // global one. It waits for the human (B-84).
    let r = result(&mut k, goals[3]);
    assert_eq!(r["finished"], false, "{r}");
    let held = budget_hold(&mut k, goals[3]);
    assert!(
        held.question.contains("the global daily budget"),
        "{}",
        held.question
    );
    let s = status(&mut k);
    let global = s.days.iter().find(|d| d.scope == "kernel").unwrap();
    assert_eq!((global.model_calls, global.used_model_calls), (Some(3), 3));
    let errands = s.days.iter().find(|d| d.scope == "errands").unwrap();
    assert_eq!(
        (errands.model_calls, errands.used_model_calls),
        (Some(2), 1)
    );
    // A limit the pack does not set is none, not the largest number (B-85).
    assert_eq!((errands.spend_micros, errands.actions), (None, None));
    assert_eq!(global.spend_micros, Some(10_000_000));

    // A pack's own daily limit stops it too, and only the daily budgets
    // are global.
    let r = k.handle_human(HumanRequest::SetPolicy {
        key: "threshold".into(),
        value: json!(1),
        pack: None,
        global: true,
    });
    assert!(matches!(r, HumanResponse::Error { .. }), "{r:?}");
}

#[test]
fn a_packs_own_daily_limit_stops_it_and_not_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    let cfg = setup(dir.path(), rules, false, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(1),
        pack: Some("notes".into()),
        global: false,
    }));
    let mut goals = Vec::new();
    for pack in ["notes", "notes", "errands"] {
        goals.push(submit(&mut k, Some(pack), "a goal"));
        k.run_until_idle().unwrap();
    }
    assert_eq!(result(&mut k, goals[0])["goal"]["status"], "produced");
    let held = budget_hold(&mut k, goals[1]);
    assert!(
        held.question.contains("pack `notes`'s daily budget"),
        "{}",
        held.question
    );
    assert_eq!(result(&mut k, goals[2])["goal"]["status"], "produced");
}

/// A handler role calls no model, so a model-call budget of zero does not
/// hold it; the first role that calls a model is held instead (B-85). Found
/// by the private distribution, whose scaffolder was held at a budget of no model calls.
#[test]
fn a_model_call_budget_holds_a_model_role_and_not_a_handler() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) }
    ]);
    let handler = bin("byleave-handler-scripted");
    // It acts, and is invoked again once the action has run, as the private distribution's
    // scaffolder was: that second invocation is where it was held.
    let steps = json!([
        { "action": { "tool": "t.none", "arguments": {} } },
        { "work": { "summary": "scaffolded" } }
    ]);
    let roles = json!({ "roles": [
        { "name": "scaffold", "subscribes": ["goal.submitted"],
          "handler": handler.to_string_lossy(),
          "instructions": steps.to_string(), "tools": ["t.none"],
          "output_schema": { "type": "object", "required": ["summary"] } }
    ] });
    let cfg = setup(dir.path(), rules, false, roles, json!({}));
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    let goal = submit(&mut k, Some("notes"), "Set up the project");
    k.run_until_idle().unwrap();
    assert!(
        status(&mut k).escalations.is_empty(),
        "the handler was held"
    );
    let r = result(&mut k, goal);
    assert_eq!(r["output"]["summary"], "scaffolded", "{r}");
    let ev = events(&k);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(of_type(&ev, "model.called").len(), 0);

    // A role that calls a model, under the same budget, is held.
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), json!([]), false, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    let goal = submit(&mut k, Some("notes"), "Write a note");
    k.run_until_idle().unwrap();
    let held = budget_hold(&mut k, goal);
    assert!(held.question.contains("`writer`"), "{}", held.question);
}

/// The budget escalation waiting for a goal (B-84).
fn budget_hold(k: &mut Kernel, goal: GoalId) -> EscalationView {
    status(k)
        .escalations
        .into_iter()
        .find(|e| e.kind == "budget" && e.goal.as_deref() == Some(&goal.to_string()))
        .unwrap_or_else(|| panic!("no budget escalation for {goal}"))
}

fn answer(k: &mut Kernel, escalation: &EscalationView, answer: &str) -> HumanResponse {
    k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.clone(),
        answer: answer.into(),
        note: None,
    })
}

// ---------------------------------------------------------------------------
// A budget that runs out stops work until the human decides (B-84): it is
// raised as an escalation the human can answer from any front end, and
// nothing is lost meanwhile.
// ---------------------------------------------------------------------------

#[test]
fn a_daily_budget_reached_in_a_request_waits_and_continues_once_raised() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ORCH, "text": route(json!([
            { "pack": "notes", "description": "Write a note about the party" },
            { "pack": "errands", "description": "Plan the shopping for the party" }
        ])) }
    ]);
    // One request needs three calls; the day allows the orchestrator's.
    let cfg = setup(dir.path(), rules, true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(1),
        pack: None,
        global: true,
    }));
    let request = submit(&mut k, None, "Get ready for the party");
    k.run_until_idle().unwrap();

    // Both goals wait; the request is not finished.
    let holds: Vec<EscalationView> = status(&mut k)
        .escalations
        .into_iter()
        .filter(|e| e.kind == "budget")
        .collect();
    assert_eq!(holds.len(), 2, "{holds:?}");
    let waiting = &holds[0];
    assert_eq!(waiting.options, ["continue", "stop"]);
    assert!(
        waiting.question.contains("--global"),
        "{}",
        waiting.question
    );
    assert_eq!(result(&mut k, request)["finished"], false);

    // Continuing before raising it is refused; once raised, it goes on and
    // the request completes.
    let refused = answer(&mut k, waiting, "continue");
    assert!(
        matches!(&refused, HumanResponse::Error { message } if message.contains("still refuses")),
        "{refused:?}"
    );
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(10),
        pack: None,
        global: true,
    }));
    for h in &holds {
        ok(answer(&mut k, h, "continue"));
    }
    k.run_until_idle().unwrap();
    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "completed", "{r}");
}

#[test]
fn stopping_at_a_budget_ends_the_goal_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) }
    ]);
    let cfg = setup(dir.path(), rules, false, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.day.model_calls".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    let goal = submit(&mut k, Some("notes"), "a goal");
    k.run_until_idle().unwrap();
    let held = budget_hold(&mut k, goal);
    ok(answer(&mut k, &held, "stop"));
    k.run_until_idle().unwrap();
    let r = result(&mut k, goal);
    assert_eq!(r["goal"]["status"], "failed", "{r}");
    assert!(
        r["goal"]["detail"]
            .as_str()
            .unwrap()
            .contains("budget ran out"),
        "{r}"
    );
}

// ---------------------------------------------------------------------------
// The orchestrator is a goal-setter: no tool, no policy, no log (FR-UP-6).
// ---------------------------------------------------------------------------

#[test]
fn the_orchestrator_is_granted_no_tool_and_its_calls_are_logged() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "Outcome: rejected", "text": route(json!([])) },
        // No model held to the orchestrator's schema could ask (#56).
        { "when_contains": ORCH,
          "text": json!({ "action": { "tool": "t.none", "arguments": {} } }).to_string(),
          "off_schema": true }
    ]);
    let cfg = setup(dir.path(), rules, true, json!({}), json!({}));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, None, "Do something");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    // Its action is not granted: rejected, and nothing ran.
    let rejected = of_type(&ev, "action.rejected");
    assert_eq!(rejected.len(), 1);
    assert!(
        rejected[0].payload["reason"]
            .as_str()
            .unwrap()
            .contains("not granted"),
        "{}",
        rejected[0].payload
    );
    assert!(of_type(&ev, "action.approved").is_empty());
    assert!(of_type(&ev, "action.executed").is_empty());
    // Its model calls went through the gateway and are in the log, in its
    // own scope, from an agent process in the sandbox like any role's.
    let calls: Vec<&Event> = of_type(&ev, "model.called")
        .into_iter()
        .filter(|e| e.scope.as_str() == "orchestrator")
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(result(&mut k, request)["goal"]["status"], "failed");

    // Its configuration has no place for a tool, a check or a policy.
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([]),
        false,
        json!({}),
        json!({
            "orchestrator": { "model": "m", "instructions": "x", "tools": ["t.none"] }
        }),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(err.contains("tools"), "{err}");
}

#[test]
fn the_example_with_an_orchestrator_loads() {
    let cfg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/orchestrated.json");
    let config = Config::load(&cfg).unwrap();
    assert_eq!(
        config
            .user_packs()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["errands", "notes"]
    );
    let o = config.orchestrator().unwrap();
    assert_eq!(o.roles.len(), 1);
    assert!(o.roles[0].routes && o.roles[0].tools.is_empty());
    assert!(o.roles[0].instructions.contains("orchestrator"));
}
