//! D-79 exit criteria (`docs/ROADMAP.md`, long-running work under one root
//! goal): the orchestrator orders the goals it routes. A goal `after`
//! another is submitted once that one has completed, and its roles are
//! given the result; a routing whose `after` names an unknown goal, or forms
//! a cycle, is rejected as any invalid output is; and a goal after one that
//! failed is never submitted, and the request fails. They run the real
//! binaries, with scripted models. Windows only until the Linux sandbox
//! exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, EventLog, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, StatusView};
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
        cmd.args(["build", "-q"]);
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

fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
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
/// and an orchestrator, all on one scripted model with `rules`.
fn setup(root: &Path, rules: Value, config: Value) -> PathBuf {
    for (name, marker, description) in [
        ("notes", NOTES, "Writes short notes and explanations."),
        (
            "errands",
            ERRANDS,
            "Plans errands and finds free time slots.",
        ),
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
    let mut cfg = json!({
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

fn submit(k: &mut Kernel, description: &str) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: None,
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
}

fn result(k: &mut Kernel, goal: GoalId) -> Value {
    ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }))
}

/// The routing every ordered test uses: the note first, then the errands,
/// which need it.
fn ordered() -> Value {
    json!([
        { "id": "note", "pack": "notes", "description": "Write the party invitation" },
        { "id": "shop", "pack": "errands", "description": "Plan the shopping for the guests",
          "after": ["note"] }
    ])
}

/// Where the event with `id` is in the log.
fn position(ev: &[Event], id: by_your_leave::log::EventId) -> usize {
    ev.iter().position(|e| e.id == id).unwrap()
}

// ---------------------------------------------------------------------------
// A goal routed after another is submitted once that one has completed, and
// its roles are given the result.
// ---------------------------------------------------------------------------

#[test]
fn a_goal_routed_after_another_starts_once_it_completed_and_is_given_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": ORCH, "text": route(ordered()) },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "invitation written", "text": "INVITATION-TEXT-7" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    let cfg = setup(dir.path(), rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();

    // The orchestrator was told how to order goals.
    let routed = of_type(&ev, "goals.routed");
    assert_eq!(routed.len(), 1);
    assert_eq!(routed[0].schema_version, 2);
    let orch_call = ev
        .iter()
        .find(|e| e.event_type == "model.called" && e.scope.as_str() == "orchestrator")
        .unwrap();
    assert!(request_text(&k, orch_call).contains("`after`"));

    // The errands goal was submitted after the note's goal had finished.
    let subs: Vec<&Event> = of_type(&ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.caused_by == Some(routed[0].id))
        .collect();
    assert_eq!(subs.len(), 2);
    let (note, shop) = (subs[0], subs[1]);
    assert_eq!(note.scope.as_str(), "notes");
    assert_eq!(shop.scope.as_str(), "errands");
    for (s, item) in [(note, 0), (shop, 1)] {
        assert_eq!(s.schema_version, 7);
        assert_eq!(s.payload["item"], item);
    }
    let note_goal = note.goal.unwrap().goal_id;
    let note_done = ev
        .iter()
        .find(|e| e.event_type == "work.produced" && e.goal.is_some_and(|g| g.goal_id == note_goal))
        .expect("the note's goal finished");
    assert!(
        position(&ev, note_done.id) < position(&ev, shop.id),
        "the errands goal was submitted before the note's goal finished"
    );

    // The errands role was given the note's result, as data.
    let shop_goal = shop.goal.unwrap().goal_id;
    let shop_call = ev
        .iter()
        .find(|e| e.event_type == "model.called" && e.goal.is_some_and(|g| g.goal_id == shop_goal))
        .unwrap();
    let sent = request_text(&k, shop_call);
    for expected in [
        "Results of the goals this goal comes after",
        "INVITATION-TEXT-7",
        "Write the party invitation",
    ] {
        assert!(sent.contains(expected), "missing {expected:?} in {sent}");
    }
    // A result shorter than the cut is given whole (D-86).
    assert!(!sent.contains("result is cut"), "{sent}");
    // The note's role, which comes after nothing, was given no such part.
    let note_call = ev
        .iter()
        .find(|e| e.event_type == "model.called" && e.goal.is_some_and(|g| g.goal_id == note_goal))
        .unwrap();
    assert!(!request_text(&k, note_call).contains("Results of the goals"));

    // The request completed once both had.
    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "completed", "{r}");

    // A restart submits nothing again.
    drop(k);
    let mut k = open(dir.path(), &cfg);
    k.run_until_idle().unwrap();
    let again = k.log().read_all().unwrap();
    assert_eq!(of_type(&again, "goal.submitted").len(), 3);
}

// ---------------------------------------------------------------------------
// The kernel stopped while the first goal waits: after a restart, the goal
// after it still starts once it completes.
// ---------------------------------------------------------------------------

#[test]
fn an_ordered_routing_carries_on_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": ORCH, "text": route(ordered()) },
        { "when_contains": "The human answered: blue",
          "text": work(json!({ "summary": "invitation written" })) },
        { "when_contains": NOTES,
          "text": json!({ "question": { "text": "Which colour?", "options": ["blue", "red"] } })
              .to_string() },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    let cfg = setup(dir.path(), rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    // Only the note's goal is submitted; it waits for the human.
    let ev = k.log().read_all().unwrap();
    assert_eq!(of_type(&ev, "goal.submitted").len(), 2);
    drop(k);

    let mut k = open(dir.path(), &cfg);
    let s: StatusView = serde_json::from_value(ok(k.handle_human(HumanRequest::Status))).unwrap();
    let waiting = s.escalations.first().expect("the note's question");
    ok(k.handle_human(HumanRequest::Answer {
        escalation: waiting.id.clone(),
        answer: "blue".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();
    let subs = of_type(&ev, "goal.submitted");
    assert_eq!(subs.len(), 3);
    assert_eq!(subs[2].scope.as_str(), "errands");
    assert_eq!(subs[2].payload["item"], 1);
    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "completed", "{r}");
}

// ---------------------------------------------------------------------------
// A routing whose `after` names an unknown goal, or forms a cycle, is
// rejected as any role's invalid output is.
// ---------------------------------------------------------------------------

#[test]
fn a_routing_with_an_unknown_after_or_a_cycle_is_rejected() {
    let cases = [
        (
            json!([
                { "id": "a", "pack": "notes", "description": "x" },
                { "pack": "errands", "description": "y", "after": ["nowhere"] }
            ]),
            "goal number 2 comes after `nowhere`, which is not another goal",
        ),
        (
            json!([
                { "id": "a", "pack": "notes", "description": "x", "after": ["a"] }
            ]),
            "goal `a` comes after `a`, which is not another goal",
        ),
        (
            json!([
                { "id": "a", "pack": "notes", "description": "x", "after": ["b"] },
                { "id": "b", "pack": "errands", "description": "y", "after": ["a"] }
            ]),
            "the goals' `after` lists form a cycle",
        ),
        (
            json!([
                { "id": "a", "pack": "notes", "description": "x" },
                { "id": "a", "pack": "errands", "description": "y" }
            ]),
            "goal `a` appears twice",
        ),
    ];
    for (goals, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let rules = json!([{ "when_contains": ORCH, "text": route(goals) }]);
        let cfg = setup(dir.path(), rules, json!({ "max_attempts": 1 }));
        let mut k = open(dir.path(), &cfg);
        let request = submit(&mut k, "Get ready for the party");
        k.run_until_idle().unwrap();
        let ev = k.log().read_all().unwrap();
        let rejected = of_type(&ev, "role.output_rejected");
        assert_eq!(rejected.len(), 1, "{expected}");
        let reasons = rejected[0].payload["reasons"].to_string();
        assert!(reasons.contains(expected), "{expected:?} not in {reasons}");
        assert!(of_type(&ev, "goals.routed").is_empty());
        assert_eq!(of_type(&ev, "goal.submitted").len(), 1, "only the request");
        assert_eq!(result(&mut k, request)["goal"]["status"], "failed");
    }
}

// ---------------------------------------------------------------------------
// A goal after one that failed is never submitted, and the request fails.
// ---------------------------------------------------------------------------

#[test]
fn a_goal_after_one_that_failed_never_starts_and_the_request_fails() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": ORCH, "text": route(json!([
            { "id": "note", "pack": "notes", "description": "Write the invitation" },
            { "pack": "errands", "description": "Plan the shopping", "after": ["note"] },
            { "pack": "errands", "description": "Book the hall" },
            { "id": "cake", "pack": "notes", "description": "Order the cake", "after": ["note"] }
        ])) },
        // The note's work never has its summary: its goal fails.
        { "when_contains": NOTES, "text": work(json!({ "text": "no summary" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "done" })) }
    ]);
    let cfg = setup(dir.path(), rules, json!({ "max_attempts": 1 }));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();

    // The note's goal and the independent one were submitted; the one
    // after the note was not.
    let routed = of_type(&ev, "goals.routed");
    let subs: Vec<&Event> = of_type(&ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.caused_by == Some(routed[0].id))
        .collect();
    let described: Vec<&str> = subs
        .iter()
        .map(|e| e.payload["description"].as_str().unwrap())
        .collect();
    assert_eq!(described, ["Write the invitation", "Book the hall"]);

    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "failed", "{r}");
    let detail = r["goal"]["detail"].as_str().unwrap();
    assert!(
        detail.contains("a goal routed for it failed: `notes`"),
        "{detail}"
    );
    // Each goal that never ran is named, by its id or its number in the
    // list, with its pack: two goals for `errands` are told apart.
    assert!(
        detail.contains(
            "not started, as each comes after one that did not complete: \
             goal number 2 (`errands`), goal `cake` (`notes`)"
        ),
        "{detail}"
    );
}

// ---------------------------------------------------------------------------
// A routing with no order is as before: every goal at once, version 3.
// ---------------------------------------------------------------------------

#[test]
fn a_routing_with_no_order_submits_every_goal_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": ORCH, "text": route(json!([
            { "id": "note", "pack": "notes", "description": "Write the invitation" },
            { "pack": "errands", "description": "Plan the shopping" }
        ])) },
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    let cfg = setup(dir.path(), rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();
    let routed = of_type(&ev, "goals.routed");
    let subs: Vec<&Event> = of_type(&ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.caused_by == Some(routed[0].id))
        .collect();
    assert_eq!(subs.len(), 2);
    // Both before either goal's work.
    let first_work = ev
        .iter()
        .position(|e| e.event_type == "work.produced")
        .unwrap();
    for s in &subs {
        assert_eq!(s.schema_version, 3);
        assert!(s.payload.get("item").is_none());
        assert!(position(&ev, s.id) < first_work);
    }
    assert_eq!(result(&mut k, request)["goal"]["status"], "completed");
}

// ---------------------------------------------------------------------------
// Earlier results: cut when long (D-86), kept while a later goal waits
// (D-86), and reported as expired if they expired all the same (D-60).
// ---------------------------------------------------------------------------

/// The ordered routing, with the errands role able to use `t.publish`,
/// which waits for the human, and the note's work as `note_text`.
fn waiting_setup(root: &Path, note_text: &str) -> PathBuf {
    let rules = json!([
        { "when_contains": ORCH, "text": route(ordered()) },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "invitation written", "text": note_text })) },
        { "when_contains": "PUB-DONE", "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ERRANDS, "text": json!({
            "action": { "tool": "t.publish", "arguments": {} } }).to_string() }
    ]);
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [{
                "name": "t.publish", "description": "a test tool",
                "input_schema": { "type": "object" }, "class": 2,
                "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    );
    let cfg = setup(
        root,
        rules,
        json!({
            "tool_dirs": ["tools"],
            "tool_settings": { "scripted": { "results": {
                "t.publish": { "text": "PUB-DONE" }
            } } }
        }),
    );
    write_file(
        &root.join("packs").join("errands").join("pack.json"),
        &json!({
            "format": 1, "name": "errands", "version": "1.0.0",
            "description": "Plans errands and finds free time slots.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": ERRANDS, "tools": ["t.publish"],
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    cfg
}

/// The goal of the routed goal for `pack`.
fn goal_of(ev: &[Event], pack: &str) -> GoalId {
    of_type(ev, "goal.submitted")
        .into_iter()
        .find(|e| e.scope.as_str() == pack)
        .unwrap()
        .goal
        .unwrap()
        .goal_id
}

/// The content hash of the work the goal handed in.
fn output_of(ev: &[Event], goal: GoalId) -> String {
    ev.iter()
        .find(|e| e.event_type == "work.produced" && e.goal.is_some_and(|g| g.goal_id == goal))
        .unwrap()
        .payload["output"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The text of the last model call made for `goal`.
fn last_call_text(k: &Kernel, goal: GoalId) -> String {
    let ev = k.log().read_all().unwrap();
    let call = ev
        .iter()
        .rfind(|e| e.event_type == "model.called" && e.goal.is_some_and(|g| g.goal_id == goal))
        .unwrap();
    request_text(k, call)
}

fn set_retention(k: &mut Kernel, days: u64) {
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "retention.days".into(),
        value: json!(days),
        pack: None,
        global: true,
    }));
}

/// Approve the one action waiting, and run.
fn approve_waiting(k: &mut Kernel) {
    let waiting = ok(k.handle_human(HumanRequest::Escalations));
    let waiting = waiting.as_array().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    ok(k.handle_human(HumanRequest::Answer {
        escalation: waiting[0]["id"].as_str().unwrap().to_owned(),
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
}

/// A result longer than the cut reaches the later goal's roles cut, and
/// marked as cut; a shorter one whole (the first test).
#[test]
fn a_long_earlier_result_is_given_cut_and_marked_as_cut() {
    let dir = tempfile::tempdir().unwrap();
    let long = format!("{}END-OF-NOTE", "x".repeat(9000));
    let rules = json!([
        { "when_contains": ORCH, "text": route(ordered()) },
        { "when_contains": NOTES, "text": work(json!({
            "summary": "invitation written", "text": long })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ]);
    let cfg = setup(dir.path(), rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();
    let sent = last_call_text(&k, goal_of(&ev, "errands"));
    assert!(sent.contains("xxxxxxxxxx"), "{sent}");
    assert!(!sent.contains("END-OF-NOTE"), "the whole result was given");
    assert!(
        sent.contains("That goal's result is cut: its first 8000 of"),
        "{sent}"
    );
    assert_eq!(result(&mut k, request)["goal"]["status"], "completed");
}

/// With a retention period set, a finished goal's result is kept while the
/// goal after it waits, given to it whole, and may expire once it finished.
#[test]
fn an_earlier_result_is_kept_while_a_goal_after_it_is_unfinished() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = waiting_setup(dir.path(), "INVITATION-TEXT-7");
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();
    let (note, shop) = (goal_of(&ev, "notes"), goal_of(&ev, "errands"));
    assert!(k.goal_finished(note) && !k.goal_finished(shop));
    let note_output = output_of(&ev, note);

    // Everything finished could expire now; the note's result is awaited.
    set_retention(&mut k, 0);
    let applied = of_type(&k.log().read_all().unwrap(), "retention.applied").len();
    assert_eq!(applied, 1);
    assert!(!k.log().blob_expired(&note_output).unwrap());

    approve_waiting(&mut k);
    let sent = last_call_text(&k, shop);
    assert!(sent.contains("PUB-DONE"), "{sent}");
    assert!(sent.contains("INVITATION-TEXT-7"), "{sent}");
    assert!(!sent.contains("has expired"), "{sent}");
    assert_eq!(result(&mut k, request)["goal"]["status"], "completed");

    // Once no goal waits for it, it may expire. Retention runs when the
    // period changes, so it is changed and set back.
    set_retention(&mut k, 1);
    set_retention(&mut k, 0);
    assert!(k.log().blob_expired(&note_output).unwrap());
}

/// A result that expired all the same is reported as expired to the role,
/// with no work in its place.
#[test]
fn a_result_that_expired_all_the_same_is_reported_as_expired() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = waiting_setup(dir.path(), "INVITATION-TEXT-7");
    let mut k = open(dir.path(), &cfg);
    let request = submit(&mut k, "Get ready for the party on Saturday");
    k.run_until_idle().unwrap();
    let ev = k.log().read_all().unwrap();
    let shop = goal_of(&ev, "errands");
    let note_output = output_of(&ev, goal_of(&ev, "notes"));

    // The kernel stopped, the content goes by a way retention would not
    // take: straight from the log.
    drop(k);
    {
        let mut log = EventLog::open(dir.path().join("data").join("log.db")).unwrap();
        assert_eq!(
            log.expire_blobs(std::slice::from_ref(&note_output))
                .unwrap(),
            1
        );
    }
    let mut k = open(dir.path(), &cfg);
    approve_waiting(&mut k);

    let sent = last_call_text(&k, shop);
    assert!(sent.contains("PUB-DONE"), "{sent}");
    assert!(sent.contains("Write the party invitation"), "{sent}");
    assert!(
        sent.contains("has expired under the retention policy"),
        "{sent}"
    );
    assert!(!sent.contains("INVITATION-TEXT-7"), "{sent}");
    assert_eq!(result(&mut k, request)["goal"]["status"], "completed");
}
