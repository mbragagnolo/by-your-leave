//! D-81 and D-86 (2) exit criteria (`docs/ROADMAP.md`, long-running work
//! under one root goal): a role in a goal filed under an open root is given
//! the list of earlier goals, built by code, and asks for one's whole result
//! by its handle; a role in a routed goal asks for the whole result of a goal
//! it comes after. They run the real binaries, with scripted models. Windows
//! only until the Linux sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, EventLog, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, RootBudgets};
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
        for p in ["by-your-leave-agent", "by-your-leave-model-scripted"] {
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

fn ask(handle: &str) -> String {
    json!({ "goal_result": handle }).to_string()
}

fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";

/// Two packs, `notes` and `errands`, each with one role woken by its goals,
/// and an orchestrator, all on one scripted model with `rules`.
fn setup(root: &Path, rules: Value) -> PathBuf {
    for (name, marker, description) in [
        ("notes", NOTES, "Writes short notes."),
        ("errands", ERRANDS, "Plans errands."),
    ] {
        write_file(
            &root.join("packs").join(name).join("pack.json"),
            &json!({
                "format": 1, "name": name, "version": "1.0.0",
                "description": description,
                "roles": [{
                    "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": marker,
                    "output_schema": { "type": "object", "required": ["summary"] }
                }]
            })
            .to_string(),
        );
    }
    let cfg = json!({
        "packs": ["notes", "errands"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "orchestrator": { "model": "m", "instructions": ORCH }
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

fn open(root: &Path, cfg: &Path) -> Kernel {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn id(v: &Value) -> GoalId {
    v["goal"].as_str().unwrap().parse().unwrap()
}

fn open_root(k: &mut Kernel, description: &str) -> GoalId {
    id(&ok(k.handle_human(HumanRequest::OpenRoot {
        description: description.into(),
        budgets: None,
    })))
}

/// File a goal under `under`, and run until idle.
fn file(k: &mut Kernel, pack: Option<&str>, under: GoalId, description: &str) -> GoalId {
    let g = id(&ok(k.handle_human(HumanRequest::FileGoal {
        under: under.to_string(),
        description: description.into(),
        project: None,
        simulate: false,
        pack: pack.map(str::to_owned),
    })));
    k.run_until_idle().unwrap();
    g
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

fn of_goal<'a>(events: &'a [Event], event_type: &str, goal: GoalId) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type && e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

/// The text of each model call made for `goal`, in order.
fn calls(k: &Kernel, goal: GoalId) -> Vec<String> {
    let ev = events(k);
    of_goal(&ev, "model.called", goal)
        .into_iter()
        .map(|c| {
            let doc = k
                .log()
                .get_json(c.payload["request"].as_str().unwrap())
                .unwrap()
                .unwrap();
            doc["request"].to_string()
        })
        .collect()
}

fn status_of(k: &mut Kernel, goal: GoalId) -> String {
    ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }))["goal"]["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn output_of(ev: &[Event], goal: GoalId) -> String {
    of_goal(ev, "work.produced", goal)[0].payload["output"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn position(ev: &[Event], id: by_your_leave::log::EventId) -> usize {
    ev.iter().position(|e| e.id == id).unwrap()
}

// ---------------------------------------------------------------------------
// The list, the request, and the role invoked again with the result.
// ---------------------------------------------------------------------------

/// A role in a goal filed under an open root is listed the earlier goal,
/// asks for its result by handle, and is invoked again with it. The request
/// is logged before that invocation; the list costs no model call; asking
/// again for the same result is rejected with the reason.
#[test]
fn a_role_asks_for_an_earlier_goals_result_and_is_invoked_again_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "already loaded", "text": work(json!({ "summary": "planned" })) },
        { "when_contains": "ALPHA-TEXT", "text": ask("e1") },
        { "when_contains": ERRANDS, "text": ask("e1") },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "lore written", "text": "ALPHA-TEXT" })) }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    let lore = file(&mut k, Some("notes"), root, "Write the lore");
    let plan = file(&mut k, Some("errands"), root, "Plan the launch");

    let sent = calls(&k, plan);
    assert_eq!(sent.len(), 3, "{sent:#?}");
    // The first call lists the earlier goal, with its handle and outcome.
    for expected in [
        "Earlier goals in this piece of work",
        r#"\"handle\":\"e1\""#,
        "Write the lore",
        "lore written",
        r#"\"outcome\":\"completed\""#,
    ] {
        assert!(
            sent[0].contains(expected),
            "missing {expected:?} in {}",
            sent[0]
        );
    }
    assert!(
        !sent[0].contains("ALPHA-TEXT"),
        "the whole result came unasked"
    );

    // The request is logged, naming the goal, before the next invocation.
    let ev = events(&k);
    let loaded = of_type(&ev, "result.loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].payload["goal"], lore.to_string());
    assert_eq!(loaded[0].payload["handle"], "e1");
    assert_eq!(loaded[0].payload["content"], output_of(&ev, lore));
    let plan_calls = of_goal(&ev, "model.called", plan);
    assert!(position(&ev, loaded[0].id) < position(&ev, plan_calls[1].id));
    // The second call has the whole result, as a step.
    assert!(
        sent[1].contains("You asked for the result of goal `e1`"),
        "{}",
        sent[1]
    );
    assert!(sent[1].contains("ALPHA-TEXT"), "{}", sent[1]);
    // Asking again for the same result is rejected, with the reason.
    assert!(
        sent[2].contains("you already loaded the result of goal `e1`"),
        "{}",
        sent[2]
    );
    assert_eq!(of_type(&events(&k), "result.loaded").len(), 1);
    assert_eq!(status_of(&mut k, plan), "produced");

    // The list was built with no model call: one for the lore, three for
    // the plan, none for the orchestrator.
    assert_eq!(of_type(&events(&k), "model.called").len(), 4);
}

/// A goal the role may not ask for, or one that failed, is rejected as
/// invalid output, with the reason; nothing is loaded.
#[test]
fn an_unknown_handle_or_a_failed_goal_is_rejected_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "is not a goal you may ask for", "text": work(json!({ "summary": "planned" })) },
        // A handle it was not given: no model held to its schema could ask (#56).
        { "when_contains": "so it has no result", "text": ask("e7"), "off_schema": true },
        { "when_contains": ERRANDS, "text": ask("e1") },
        // The lore's work never has its summary: its goal fails.
        { "when_contains": NOTES, "text": work(json!({ "text": "no summary" })),
          "off_schema": true }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    let lore = file(&mut k, Some("notes"), root, "Write the lore");
    assert_eq!(status_of(&mut k, lore), "failed");
    let plan = file(&mut k, Some("errands"), root, "Plan the launch");

    let sent = calls(&k, plan);
    assert_eq!(sent.len(), 3, "{sent:#?}");
    assert!(sent[0].contains(r#"\"outcome\":\"failed\""#), "{}", sent[0]);
    assert!(sent[0].contains(r#"\"reason\":"#), "{}", sent[0]);
    assert!(
        sent[1].contains("goal `e1` failed (") && sent[1].contains("so it has no result"),
        "{}",
        sent[1]
    );
    assert!(
        sent[2].contains("`e7` is not a goal you may ask for"),
        "{}",
        sent[2]
    );
    assert!(of_type(&events(&k), "result.loaded").is_empty());
    assert_eq!(status_of(&mut k, plan), "produced");
}

/// An earlier request the orchestrator routed is listed with its routed
/// goals, one level down. It handed in no work of its own, so asking for it
/// names the routed goals; asking for one of them gives its work.
#[test]
fn the_goals_routed_for_an_earlier_request_are_listed_and_can_be_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "NOTE-TEXT-1", "text": work(json!({ "summary": "party planned" })) },
        { "when_contains": "handed in no work of its own", "text": ask("e1.1") },
        { "when_contains": "Plan the party", "text": ask("e1") },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "a note", "text": "NOTE-TEXT-1" })) },
        { "when_contains": ORCH, "text": route(json!([
            { "pack": "notes", "description": "Write the note" },
            { "pack": "errands", "description": "Plan the errand" }
        ])) }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    let request = file(&mut k, None, root, "Get ready");
    assert_eq!(status_of(&mut k, request), "completed");
    let party = file(&mut k, Some("errands"), root, "Plan the party");

    let sent = calls(&k, party);
    assert_eq!(sent.len(), 3, "{sent:#?}");
    for expected in [
        r#"\"handle\":\"e1\""#,
        r#"\"handle\":\"e1.1\""#,
        r#"\"handle\":\"e1.2\""#,
        "Write the note",
        "Plan the errand",
    ] {
        assert!(
            sent[0].contains(expected),
            "missing {expected:?} in {}",
            sent[0]
        );
    }
    assert!(
        sent[1].contains("goal `e1` handed in no work of its own: ask for the goals routed for it, `e1.1`, `e1.2`"),
        "{}",
        sent[1]
    );
    let ev = events(&k);
    let loaded = of_type(&ev, "result.loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].payload["handle"], "e1.1");
    let note = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.payload["description"] == "Write the note")
        .unwrap()
        .goal
        .unwrap()
        .goal_id;
    assert_eq!(loaded[0].payload["goal"], note.to_string());
    assert!(sent[2].contains("NOTE-TEXT-1"), "{}", sent[2]);
    assert_eq!(status_of(&mut k, party), "produced");
}

/// D-86 (2): a role in a routed goal under no open root asks for the whole
/// result of a goal it comes after, cut in what it was given.
#[test]
fn a_routed_goal_asks_for_the_whole_result_of_a_goal_it_comes_after() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("{}END-OF-NOTE", "x".repeat(9000));
    let rules = json!([
        { "when_contains": ORCH, "text": route(json!([
            { "id": "note", "pack": "notes", "description": "Write the invitation" },
            { "id": "shop", "pack": "errands", "description": "Plan the shopping",
              "after": ["note"] }
        ])) },
        { "when_contains": NOTES, "text": work(json!({ "summary": "written", "text": long })) },
        { "when_contains": "END-OF-NOTE", "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ERRANDS, "text": ask("b1") }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let request = id(&ok(k.handle_human(HumanRequest::SubmitGoal {
        description: "Get ready for the party".into(),
        project: None,
        simulate: false,
        pack: None,
    })));
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, request), "completed");
    let ev = events(&k);
    let shop = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.scope.as_str() == "errands")
        .unwrap()
        .goal
        .unwrap()
        .goal_id;
    let sent = calls(&k, shop);
    assert_eq!(sent.len(), 2, "{sent:#?}");
    assert!(
        sent[0].contains(r#"Ask for the whole with {\"goal_result\": \"b1\"}"#),
        "{}",
        sent[0]
    );
    assert!(!sent[0].contains("END-OF-NOTE"));
    assert!(!sent[0].contains("Earlier goals in this piece of work"));
    let loaded = of_type(&ev, "result.loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].payload["handle"], "b1");
    assert!(
        sent[1].contains("END-OF-NOTE"),
        "the whole result was not given"
    );
}

/// A result whose content expired is reported to the role as expired.
#[test]
fn an_expired_earlier_result_is_reported_as_expired() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "has expired under the retention policy", "text": work(json!({ "summary": "planned" })) },
        { "when_contains": ERRANDS, "text": ask("e1") },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "lore written", "text": "ALPHA-TEXT" })) }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    let lore = file(&mut k, Some("notes"), root, "Write the lore");
    let output = output_of(&events(&k), lore);
    // The content goes straight from the log, the kernel stopped.
    drop(k);
    {
        let mut log = EventLog::open(dir.path().join("data").join("log.db")).unwrap();
        assert_eq!(log.expire_blobs(std::slice::from_ref(&output)).unwrap(), 1);
    }
    let mut k = open(dir.path(), &cfg);
    let plan = file(&mut k, Some("errands"), root, "Plan the launch");

    let ev = events(&k);
    let loaded = of_type(&ev, "result.loaded");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].payload["expired"], true);
    assert!(loaded[0].payload.get("content").is_none());
    let sent = calls(&k, plan);
    assert!(
        sent[1].contains("Its result has expired under the retention policy"),
        "{}",
        sent[1]
    );
    assert!(!sent[1].contains("ALPHA-TEXT"));
    assert_eq!(status_of(&mut k, plan), "produced");
}

/// After a reopening, a new goal's roles are listed the goals from before
/// the closing.
#[test]
fn after_a_reopening_the_goals_from_before_the_closing_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "planned" })) },
        { "when_contains": NOTES, "text": work(json!({ "summary": "lore written" })) }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    file(&mut k, Some("notes"), root, "Write the lore");
    ok(k.handle_human(HumanRequest::CloseRoot {
        goal: root.to_string(),
        reason: Some("launched".into()),
    }));
    ok(k.handle_human(HumanRequest::ReopenRoot {
        goal: root.to_string(),
        budgets: RootBudgets {
            spend_micros: None,
            model_calls: None,
            actions: None,
        },
    }));
    let plan = file(&mut k, Some("errands"), root, "Plan the expansion");
    let sent = calls(&k, plan);
    assert!(sent[0].contains(r#"\"handle\":\"e1\""#), "{}", sent[0]);
    assert!(sent[0].contains("Write the lore"), "{}", sent[0]);
}

/// B-101's open case: loading results can carry a role's input past the
/// protocol's 8 MiB line. The invocation then fails cleanly, with a reason
/// a human can read; nothing hangs.
#[test]
fn an_input_past_the_protocol_line_fails_the_invocation_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    // Each part's reply stays under the line (the scripted reply carries
    // its text twice); three loaded together do not.
    let big = |end: &str| work(json!({ "summary": "a part", "text": format!("{{PAD}}{end}") }));
    let rules = json!([
        { "when_contains": "END-3", "text": work(json!({ "summary": "planned" })) },
        { "when_contains": "END-2", "text": ask("e3") },
        { "when_contains": "END-1", "text": ask("e2") },
        { "when_contains": ERRANDS, "text": ask("e1") },
        { "when_contains": "Write part three", "text": big("END-3"), "pad": 3_000_000 },
        { "when_contains": "Write part two", "text": big("END-2"), "pad": 3_000_000 },
        { "when_contains": NOTES, "text": big("END-1"), "pad": 3_000_000 }
    ]);
    let cfg = setup(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Lanternfall");
    for part in ["one", "two", "three"] {
        let g = file(&mut k, Some("notes"), root, &format!("Write part {part}"));
        assert_eq!(status_of(&mut k, g), "produced", "part {part}");
    }
    let plan = file(&mut k, Some("errands"), root, "Plan the launch");

    // Three results were loaded; the input with all three is past the line.
    let ev = events(&k);
    assert_eq!(of_type(&ev, "result.loaded").len(), 3);
    let rejected = of_goal(&ev, "role.output_rejected", plan);
    assert!(!rejected.is_empty());
    for r in &rejected {
        let reason = r.payload["reasons"][0].as_str().unwrap();
        assert!(
            reason.starts_with("the role's input is ")
                && reason.contains("past the protocol's limit of 8388608 bytes"),
            "{reason}"
        );
    }
    // No model call was made with it, and the goal failed, naming the cause.
    assert_eq!(of_goal(&ev, "model.called", plan).len(), 3);
    let failed = of_goal(&ev, "goal.failed", plan);
    assert_eq!(failed.len(), 1);
    assert!(
        failed[0].payload["reason"]
            .as_str()
            .unwrap()
            .contains("past the protocol's limit"),
        "{}",
        failed[0].payload
    );
}
