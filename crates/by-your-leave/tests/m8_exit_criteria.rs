//! M8 exit criteria (`docs/ROADMAP.md`): the learner and knowledge updates
//! under review (D-15, D-62), replay against the recorded history and a
//! second model (FR-AUD-1 to FR-AUD-3), the hash chain (FR-LOG-6), sampled
//! review of unescalated actions (FR-POL-8, D-61), the console's search and
//! navigation (FR-HUM-1, FR-HUM-2), and read access and retention
//! (NFR-SEC-3, D-60). They run the real binaries, with scripted models.
//! Windows only until the Linux sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{self, Actor, Event, EventId, GoalId};
use by_your_leave::policy;
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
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

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": {} } }).to_string()
}

fn load(skill: &str) -> String {
    json!({ "skill": skill }).to_string()
}

fn model(name: &str, rules: Value) -> Value {
    json!({
        "adapter": "scripted",
        "settings": { "model": name, "rules": rules },
        "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
    })
}

const WRITER: &str = "NOTES-WRITER";
const CHECKER: &str = "NOTES-CHECKER";
const LEARNER: &str = "LEARNER-RULE";
const PLANNER: &str = "PLANNER-RULE";

/// The skill `style` as its folder has it.
const OLD_STYLE: &str =
    "---\nname: style\ndescription: How to write notes\n---\nOLD-STYLE: write long notes.\n";
/// The skill as the learner proposes it.
const NEW_STYLE: &str =
    "---\nname: style\ndescription: How to write notes\n---\nNEW-STYLE: write short notes.\n";

/// An installation with the pack `notes` and the skill `style`.
/// - `roles`: the pack's roles.
/// - `models`: the model bindings.
/// - `extra`: fields added to the installation's configuration (the
///   learner, the orchestrator).
fn setup(root: &Path, roles: Value, models: Value, extra: Value) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": roles
        })
        .to_string(),
    );
    write_file(
        &root.join("skills").join("style").join("SKILL.md"),
        OLD_STYLE,
    );
    let tool = |name: &str, class: u8| {
        json!({
            "name": name, "description": "a test tool",
            "input_schema": { "type": "object" }, "class": class,
            "class_from_arguments": false, "undo": null, "undo_window_s": null,
            "cost_estimate_micros": 0, "simulator": false
        })
    };
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [tool("t.read", 0), tool("t.none", 0), tool("t.publish", 2)]
        })
        .to_string(),
    );
    let mut cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "skill_dirs": ["skills"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models,
        "tool_settings": { "scripted": { "results": {
            "t.read": { "text": "PAGE-TEXT from the web" },
            "t.none": { "text": "NONE-DONE" },
            "t.publish": { "text": "PUB-DONE" }
        } } },
    });
    for (k, v) in extra.as_object().into_iter().flatten() {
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

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

fn submit(k: &mut Kernel, description: &str) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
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

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn status_of(k: &mut Kernel, goal: GoalId) -> String {
    let r = ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }));
    r["goal"]["status"].as_str().unwrap_or_default().to_owned()
}

/// The versions of `style` the writer loaded in a goal.
fn style_versions(k: &Kernel, goal: GoalId) -> Vec<String> {
    of_type(&goal_events(k, goal), "skill.loaded")
        .iter()
        .map(|e| e.payload["version"].as_str().unwrap().to_owned())
        .collect()
}

/// The skill text the writer was given in a goal, from the log.
fn style_texts(k: &Kernel, goal: GoalId) -> Vec<String> {
    of_type(&goal_events(k, goal), "skill.loaded")
        .iter()
        .map(|e| {
            let hash = e.payload["content"].as_str().unwrap();
            k.log()
                .get_json(hash)
                .unwrap()
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// A writer that loads `style` and writes by it, and a checker that passes
/// only the work written by the learner's version. The learner, on its own
/// model, proposes `NEW_STYLE`.
fn learning_setup(root: &Path, writer_reads_first: bool) -> PathBuf {
    learning_setup_with(
        root,
        writer_reads_first,
        json!([{ "text": work(json!({
            "skill": "style",
            "content": NEW_STYLE,
            "rationale": "Three notes failed for being too long."
        })) }]),
    )
}

/// As `learning_setup`, with the learner's model answering by `learner`.
fn learning_setup_with(root: &Path, writer_reads_first: bool, learner: Value) -> PathBuf {
    let mut writer_rules = vec![
        json!({ "when_contains": "NEW-STYLE", "text": work(json!({ "summary": "WORK-B" })) }),
        json!({ "when_contains": "OLD-STYLE", "text": work(json!({ "summary": "WORK-A" })) }),
    ];
    if writer_reads_first {
        writer_rules.push(json!({ "when_contains": "PAGE-TEXT", "text": load("style") }));
        writer_rules.push(json!({ "text": act("t.read") }));
    } else {
        writer_rules.push(json!({ "text": load("style") }));
    }
    setup(
        root,
        json!([
            {
                "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
                "instructions": WRITER, "skills": ["style"], "tools": ["t.read"],
                "output_schema": { "type": "object", "required": ["summary"] }
            },
            {
                "name": "checker", "checks": "writer", "model": "c",
                "instructions": CHECKER
            }
        ]),
        json!({
            "w": model("scripted-w", json!(writer_rules)),
            "c": model("scripted-c", json!([
                { "when_contains": "WORK-B",
                  "text": work(json!({ "passed": true, "reasons": [] })) },
                { "text": work(json!({ "passed": false, "reasons": ["the note is too long"] })) }
            ])),
            "l": model("scripted-l", learner)
        }),
        json!({ "learner": { "model": "l", "instructions": LEARNER, "after_failures": 3 } }),
    )
}

// ---------------------------------------------------------------------------
// Repeated similar failures produce a proposed skill update, which takes
// effect only after acceptance and can be reverted. [FR-LRN-1, FR-LRN-2,
// FR-HUM-4, D-15, D-62]
// ---------------------------------------------------------------------------

#[test]
fn repeated_failures_produce_a_skill_update_that_applies_only_once_accepted_and_reverts() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning_setup(dir.path(), false);
    let mut k = open(dir.path(), &cfg);

    // The checker fails the writer's work three times: the goal goes to the
    // human for review (D-36), and the learner is woken.
    let first = submit(&mut k, "Write a note");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let failures = of_type(&ev, "check.failed");
    assert_eq!(failures.len(), 3, "{:?}", of_type(&ev, "check.failed"));
    let proposed = of_type(&ev, "knowledge.proposed");
    assert_eq!(proposed.len(), 1, "one proposal for the three failures");
    let p = proposed[0];
    assert!(matches!(&p.actor, Actor::Role { name, .. } if name == "learner"));
    assert_eq!(p.payload["skill"], "style");
    assert_eq!(p.payload["file"], "SKILL.md");
    assert_eq!(p.payload["from_observation"], false);
    let evidence: Vec<&str> = p.payload["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    for f in &failures {
        assert!(evidence.contains(&f.id.to_string().as_str()));
    }
    let folder_version = style_versions(&k, first)[0].clone();
    assert_eq!(p.payload["base_version"], folder_version.as_str());
    // Shown to the human with both texts (FR-HUM-4).
    let listed = ok(k.handle_human(HumanRequest::Knowledge));
    let item = &listed.as_array().unwrap()[0];
    assert_eq!(item["status"], "proposed");
    assert_eq!(item["content"], NEW_STYLE);
    assert_eq!(item["base_content"], OLD_STYLE);

    // Not in effect until accepted: a new goal still sees the folder's text.
    let before = submit(&mut k, "Write another note");
    k.run_until_idle().unwrap();
    assert_eq!(style_versions(&k, before)[0], folder_version);
    assert!(style_texts(&k, before)[0].contains("OLD-STYLE"));
    // Its three failures are a new pattern: a second proposal, which the
    // human rejects.
    let second = of_type(&events(&k), "knowledge.proposed")[1].id;
    ok(k.handle_human(HumanRequest::RejectKnowledge {
        proposal: second.to_string(),
        reason: "One proposal is enough.".into(),
    }));

    // Accepted: the next goal is given the learner's text, under a new
    // version, and passes its check.
    let r = ok(k.handle_human(HumanRequest::AcceptKnowledge {
        proposal: p.id.to_string(),
        note: None,
    }));
    let new_version = r["version"].as_str().unwrap().to_owned();
    assert_ne!(new_version, folder_version);
    let accepted = of_type(&events(&k), "knowledge.accepted")[0].clone();
    assert_eq!(accepted.actor, Actor::Human);
    assert_eq!(accepted.caused_by, Some(p.id));
    let after = submit(&mut k, "Write a third note");
    k.run_until_idle().unwrap();
    assert_eq!(style_versions(&k, after), vec![new_version.clone()]);
    assert!(style_texts(&k, after)[0].contains("NEW-STYLE"));
    assert_eq!(status_of(&mut k, after), "completed");
    // The folder was not written (D-62).
    assert_eq!(
        std::fs::read_to_string(dir.path().join("skills").join("style").join("SKILL.md")).unwrap(),
        OLD_STYLE
    );
    // An accepted proposal cannot be accepted again.
    refused(k.handle_human(HumanRequest::AcceptKnowledge {
        proposal: p.id.to_string(),
        note: None,
    }));

    // Reverted: the folder's version again.
    ok(k.handle_human(HumanRequest::RevertKnowledge {
        skill: "style".into(),
        reason: "Back to the original.".into(),
    }));
    let reverted = of_type(&events(&k), "knowledge.reverted")[0].clone();
    assert_eq!(reverted.caused_by, Some(accepted.id));
    let last = submit(&mut k, "Write a fourth note");
    k.run_until_idle().unwrap();
    assert_eq!(style_versions(&k, last)[0], folder_version);
    let listed = ok(k.handle_human(HumanRequest::Knowledge));
    let statuses: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["status"].as_str().unwrap())
        .collect();
    assert!(statuses.contains(&"reverted") && statuses.contains(&"rejected"));

    // It all holds across a restart: the projection is rebuilt from the log.
    drop(k);
    let mut k = open(dir.path(), &cfg);
    let again = submit(&mut k, "Write a fifth note");
    k.run_until_idle().unwrap();
    assert_eq!(style_versions(&k, again)[0], folder_version);
}

// ---------------------------------------------------------------------------
// A proposal built from an untrusted observation cannot be applied without
// review: it is marked, nothing applies it, and only the human may accept
// it. [FR-SKL-4]
// ---------------------------------------------------------------------------

#[test]
fn a_proposal_built_from_an_observation_waits_for_the_human_and_is_marked() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning_setup(dir.path(), true);
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Read a page, then write a note");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    assert!(!of_type(&ev, "observation.recorded").is_empty());
    let p = of_type(&ev, "knowledge.proposed")[0].clone();
    assert_eq!(p.payload["from_observation"], true);
    // Nothing applies it: no acceptance, and a new goal sees the folder.
    assert!(of_type(&ev, "knowledge.accepted").is_empty());
    let v = style_versions(&k, goal)[0].clone();
    let next = submit(&mut k, "Read again, then write");
    k.run_until_idle().unwrap();
    assert_eq!(style_versions(&k, next)[0], v);
    let listed = ok(k.handle_human(HumanRequest::Knowledge));
    assert_eq!(listed[0]["from_observation"], true);

    // A model client cannot accept it, nor reach any other M8 operation;
    // each refusal is logged (D-57).
    let mut cfg_v: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    cfg_v["clients"] = json!([{ "name": "chat", "account": human::current_user_sid().unwrap() }]);
    write_file(&cfg, &cfg_v.to_string());
    drop(k);
    let mut k = open(dir.path(), &cfg);
    for request in [
        HumanRequest::AcceptKnowledge {
            proposal: p.id.to_string(),
            note: None,
        },
        HumanRequest::RevertKnowledge {
            skill: "style".into(),
            reason: "x".into(),
        },
        HumanRequest::Knowledge,
        HumanRequest::Samples { all: false },
        HumanRequest::Replay {
            invocation: p.caused_by.unwrap().to_string(),
            model: None,
        },
        HumanRequest::SearchLog {
            event_type: None,
            goal: None,
            text: None,
            after_seq: None,
            before_seq: None,
            limit: None,
        },
        HumanRequest::Verify,
    ] {
        refused(k.handle_client("chat", request));
    }
    let ev = events(&k);
    assert_eq!(of_type(&ev, "client.refused").len(), 7);
    assert!(of_type(&ev, "knowledge.accepted").is_empty());
}

// ---------------------------------------------------------------------------
// Any past role invocation can be replayed with identical inputs, and against
// a second model, without executing any real action; its results are kept
// apart from the history. [FR-AUD-1, FR-AUD-2, FR-AUD-3]
// ---------------------------------------------------------------------------

fn replay_setup(root: &Path) -> PathBuf {
    setup(
        root,
        json!([{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
            "instructions": WRITER, "tools": ["t.read", "t.publish"],
            "output_schema": { "type": "object", "required": ["summary"] }
        }]),
        json!({
            "w": model("scripted-w", json!([
                { "when_contains": "PAGE-TEXT", "text": work(json!({ "summary": "read it" })) },
                { "text": act("t.read") }
            ])),
            "w2": model("scripted-w2", json!([
                { "text": act("t.publish") }
            ]))
        }),
        json!({}),
    )
}

fn replay(k: &mut Kernel, invocation: EventId, model: Option<&str>) -> HumanResponse {
    k.handle_human(HumanRequest::Replay {
        invocation: invocation.to_string(),
        model: model.map(str::to_owned),
    })
}

#[test]
fn any_invocation_replays_with_its_inputs_and_against_a_second_model_without_acting() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = replay_setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Read a page and sum it up");
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, goal), "produced");
    let ev = goal_events(&k, goal);
    let invoked = of_type(&ev, "role.invoked");
    assert_eq!(invoked.len(), 2);
    // Each invocation's exact input is in the log (FR-AUD-1).
    let started = of_type(&ev, "role.started");
    assert_eq!(started.len(), 2);
    assert_eq!(started[0].caused_by, Some(invoked[0].id));
    let before = events(&k);
    let actions_before = before
        .iter()
        .filter(|e| e.event_type.starts_with("action."))
        .count();

    // The first invocation, with the recorded responses: the same input, the
    // same model requests, the same proposal.
    let same = ok(replay(&mut k, invoked[0].id, None));
    assert_eq!(same["identical"], true, "{same}");
    assert_eq!(same["input"], started[0].payload["input"]);
    assert_eq!(same["model"], "w");
    assert_eq!(same["calls"].as_array().unwrap().len(), 1);
    assert_eq!(same["calls"][0]["matches"], true);
    assert_eq!(same["proposal"]["action"]["tool"], "t.read");
    assert_eq!(same["original"]["type"], "action.proposed");
    assert_eq!(same["original"]["payload"]["tool"], "t.read");

    // The second, whose context holds the first's observation, against
    // another model: it proposes publishing, and nothing is published.
    let other = ok(replay(&mut k, invoked[1].id, Some("w2")));
    assert_eq!(other["model"], "w2");
    assert_eq!(other["proposal"]["action"]["tool"], "t.publish");
    assert_eq!(other["original"]["type"], "work.produced");
    assert!(other["identical"].is_null());

    // Never a real action (FR-AUD-3), and the results are not in the goal's
    // history (FR-AUD-2): the log gains only one record per replay, without
    // the replay's content.
    let after = events(&k);
    let actions_after = after
        .iter()
        .filter(|e| e.event_type.starts_with("action."))
        .count();
    assert_eq!(actions_after, actions_before);
    let new: Vec<&Event> = after[before.len()..].iter().collect();
    assert_eq!(
        new.iter()
            .map(|e| e.event_type.as_str())
            .collect::<Vec<_>>(),
        vec!["replay.finished", "replay.finished"]
    );
    assert!(
        new.iter()
            .all(|e| e.goal.is_none() && e.actor == Actor::Human)
    );
    assert_eq!(goal_events(&k, goal).len(), ev.len());
    // They are kept apart and can be read again.
    let kept = ok(k.handle_human(HumanRequest::Replays {
        invocation: Some(invoked[1].id.to_string()),
    }));
    assert_eq!(kept.as_array().unwrap().len(), 1);
    assert_eq!(kept[0]["proposal"]["action"]["tool"], "t.publish");
    assert!(dir.path().join("data").join("replays.db").exists());

    // Not every event is an invocation, and a model must be configured.
    let msg = refused(replay(&mut k, ev[0].id, None));
    assert!(msg.contains("not a role invocation"), "{msg}");
    let msg = refused(replay(&mut k, invoked[0].id, Some("nope")));
    assert!(msg.contains("nope"), "{msg}");
}

// ---------------------------------------------------------------------------
// Altering a stored event is detected, at that event. [FR-LOG-6]
// ---------------------------------------------------------------------------

#[test]
fn altering_or_removing_a_stored_event_is_detected_where_it_happened() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = replay_setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Read a page and sum it up");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    // Every event is chained to the one before it.
    for pair in ev.windows(2) {
        assert_eq!(pair[1].prev_hash, pair[0].hash);
        assert!(pair[1].hash.is_some());
    }
    let ok_report = ok(k.handle_human(HumanRequest::Verify));
    assert_eq!(ok_report["chained_from"], 1);
    assert_eq!(ok_report["events"], ev.len());
    let submitted = goal_events(&k, goal)[0].seq;
    drop(k);
    let db = dir.path().join("data").join("log.db");
    assert!(log::verify(&db).is_ok());

    // Rewrite a goal's description behind the kernel's back.
    {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "DROP TRIGGER events_no_update;
             UPDATE events SET payload = '{\"description\":\"Something else\"}'
             WHERE type = 'goal.submitted';",
        )
        .unwrap();
    }
    let err = log::verify(&db).unwrap_err();
    assert_eq!(err.seq, submitted, "{err}");
    let config = Config::load(&cfg).unwrap();
    let opened = Kernel::open(&dir.path().join("data"), config, options());
    let msg = opened
        .err()
        .expect("the kernel refuses an altered log")
        .to_string();
    assert!(msg.contains(&format!("event {submitted}")), "{msg}");

    // Removing an event is detected at the one that followed it.
    let dir2 = tempfile::tempdir().unwrap();
    let cfg2 = replay_setup(dir2.path());
    let mut k = open(dir2.path(), &cfg2);
    submit(&mut k, "Read a page and sum it up");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    drop(k);
    let db2 = dir2.path().join("data").join("log.db");
    let gone = ev[ev.len() / 2].seq;
    {
        let c = rusqlite::Connection::open(&db2).unwrap();
        c.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF;
             DROP TRIGGER events_no_delete;
             DELETE FROM events WHERE seq = {gone};"
        ))
        .unwrap();
    }
    let err = log::verify(&db2).unwrap_err();
    assert_eq!(err.seq, gone + 1, "{err}");
}

// ---------------------------------------------------------------------------
// The human is shown a random sample of unescalated actions at the
// configured rate. [FR-POL-8, D-61]
// ---------------------------------------------------------------------------

#[test]
fn the_sample_rate_is_honoured_over_a_long_run() {
    for rate in [0.05, 0.2] {
        let n = 20_000;
        let hits = (0..n)
            .filter(|_| policy::sampled(&uuid::Uuid::now_v7(), rate))
            .count();
        let seen = hits as f64 / n as f64;
        assert!((seen - rate).abs() < 0.01, "rate {rate}: {seen}");
    }
    let id = uuid::Uuid::now_v7();
    assert!(!policy::sampled(&id, 0.0));
    assert!(policy::sampled(&id, 1.0));
    // The same action is always sampled the same way.
    assert_eq!(policy::sampled(&id, 0.5), policy::sampled(&id, 0.5));
    assert_eq!(policy::DEFAULT_SAMPLE_RATE, 0.05);
}

#[test]
fn unescalated_actions_are_sampled_for_the_human_and_escalated_ones_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
            "instructions": WRITER, "tools": ["t.none", "t.publish"],
            "output_schema": { "type": "object", "required": ["summary"] }
        }]),
        json!({ "w": model("scripted-w", json!([
            { "when_contains": "PUB-DONE", "text": work(json!({ "summary": "done" })) },
            { "when_contains": "NONE-DONE", "text": act("t.publish") },
            { "text": act("t.none") }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let bad = refused(k.handle_human(HumanRequest::SetPolicy {
        key: "review.sample_rate".into(),
        value: json!(1.5),
        pack: Some("notes".into()),
        global: false,
    }));
    assert!(bad.contains("0 to 1"), "{bad}");
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "review.sample_rate".into(),
        value: json!(1.0),
        pack: Some("notes".into()),
        global: false,
    }));
    let goal = submit(&mut k, "Do two things");
    k.run_until_idle().unwrap();
    let esc = ok(k.handle_human(HumanRequest::Escalations));
    let id = esc[0]["id"].as_str().unwrap().to_owned();
    ok(k.handle_human(HumanRequest::Answer {
        escalation: id,
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, goal), "produced");

    // Only `t.none`, which ran without asking, is sampled.
    let ev = goal_events(&k, goal);
    let sampled = of_type(&ev, "review.sampled");
    assert_eq!(sampled.len(), 1);
    let proposed = of_type(&ev, "action.proposed");
    assert_eq!(
        sampled[0].payload["action"],
        proposed[0].id.to_string().as_str()
    );
    assert_eq!(proposed[0].payload["tool"], "t.none");
    // Shown with its raw events, through the outcome (FR-HUM-1).
    let samples = ok(k.handle_human(HumanRequest::Samples { all: false }));
    let s = &samples.as_array().unwrap()[0];
    assert_eq!(s["tool"], "t.none");
    assert_eq!(s["class"], 0);
    let types: Vec<&str> = s["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    for t in [
        "action.proposed",
        "action.classified",
        "action.approved",
        "action.executed",
    ] {
        assert!(types.contains(&t), "{types:?}");
    }
    // Reviewed after the fact; nothing waited for it.
    ok(k.handle_human(HumanRequest::ReviewSample {
        sample: s["id"].as_str().unwrap().into(),
        verdict: "ok".into(),
        note: Some("fine".into()),
    }));
    let reviewed = of_type(&events(&k), "sample.reviewed")[0].clone();
    assert_eq!(reviewed.actor, Actor::Human);
    assert_eq!(reviewed.payload["verdict"], "ok");
    assert!(
        ok(k.handle_human(HumanRequest::Samples { all: false }))
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ok(k.handle_human(HumanRequest::Samples { all: true }))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let bad = refused(k.handle_human(HumanRequest::ReviewSample {
        sample: sampled[0].id.to_string(),
        verdict: "maybe".into(),
        note: None,
    }));
    assert!(bad.contains("ok") && bad.contains("concern"), "{bad}");

    // At a rate of zero, nothing is sampled.
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "review.sample_rate".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    let quiet = submit(&mut k, "Do it again");
    k.run_until_idle().unwrap();
    assert!(of_type(&goal_events(&k, quiet), "review.sampled").is_empty());
}

// ---------------------------------------------------------------------------
// The human can search the log, follow any event to its causes and effects,
// and navigate a goal's task tree. [FR-HUM-2, FR-HUM-1]
// ---------------------------------------------------------------------------

#[test]
fn the_log_is_searched_and_any_event_followed_to_its_causes_effects_and_task_tree() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([
            {
                "name": "planner", "subscribes": ["goal.submitted"], "model": "w",
                "instructions": PLANNER, "plans": true
            },
            {
                "name": "writer", "model": "w", "instructions": WRITER,
                "tools": ["t.read"],
                "output_schema": { "type": "object", "required": ["summary"] }
            }
        ]),
        json!({ "w": model("scripted-w", json!([
            { "when_contains": PLANNER, "text": work(json!({ "items": [
                { "id": "read", "role": "writer", "brief": "Read the page", "after": [] },
                { "id": "sum", "role": "writer", "brief": "Sum it up", "after": ["read"] }
            ] })) },
            { "when_contains": "PAGE-TEXT", "text": work(json!({ "summary": "read it" })) },
            { "text": act("t.read") }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Read a page and sum it up");
    k.run_until_idle().unwrap();
    let other = submit(&mut k, "Another goal");
    k.run_until_idle().unwrap();

    // Search by type, by goal, by text, and page through.
    let search = |k: &mut Kernel, t: Option<&str>, g: Option<GoalId>, text: Option<&str>| {
        ok(k.handle_human(HumanRequest::SearchLog {
            event_type: t.map(str::to_owned),
            goal: g.map(|g| g.to_string()),
            text: text.map(str::to_owned),
            after_seq: None,
            before_seq: None,
            limit: None,
        }))
    };
    let executed = search(&mut k, Some("action.executed"), Some(goal), None);
    let executed = executed["events"].as_array().unwrap().clone();
    assert!(!executed.is_empty());
    assert!(
        executed
            .iter()
            .all(|e| e["event_type"] == "action.executed")
    );
    let submitted = search(&mut k, Some("goal.submitted"), None, None);
    assert_eq!(submitted["events"].as_array().unwrap().len(), 2);
    let by_text = search(&mut k, None, None, Some("Another goal"));
    assert_eq!(
        by_text["events"][0]["goal"]["goal_id"],
        other.to_string().as_str()
    );
    let all = search(&mut k, Some("action.*"), Some(goal), None);
    assert!(all["events"].as_array().unwrap().len() > executed.len());
    let page = ok(k.handle_human(HumanRequest::SearchLog {
        event_type: None,
        goal: None,
        text: None,
        after_seq: Some(2),
        before_seq: None,
        limit: Some(3),
    }));
    assert_eq!(page["events"].as_array().unwrap().len(), 3);
    assert_eq!(page["events"][0]["seq"], 3);
    assert_eq!(page["more"], true);

    // From an executed action back to the goal, and on to what it caused.
    let id = executed[0]["id"].as_str().unwrap().to_owned();
    let trace = ok(k.handle_human(HumanRequest::Trace { event: id.clone() }));
    let causes: Vec<&str> = trace["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(causes.first(), Some(&"goal.submitted"), "{causes:?}");
    assert_eq!(causes.last(), Some(&"action.approved"), "{causes:?}");
    assert!(causes.contains(&"action.proposed") && causes.contains(&"role.invoked"));
    let effects = trace["effects"].as_array().unwrap();
    assert!(
        effects
            .iter()
            .any(|e| e["event"]["event_type"] == "observation.recorded"),
        "{effects:?}"
    );
    // The effects go on down: the observation woke the writer again.
    let observed = effects
        .iter()
        .find(|e| e["event"]["event_type"] == "observation.recorded")
        .unwrap();
    assert!(
        observed["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"]["event_type"] == "role.invoked")
    );
    refused(k.handle_human(HumanRequest::Trace {
        event: uuid::Uuid::now_v7().to_string(),
    }));

    // The task tree: two items, the second after the first, both done.
    let tree = ok(k.handle_human(HumanRequest::GoalTree {
        goal: goal.to_string(),
    }));
    assert_eq!(tree["goal"]["id"], goal.to_string().as_str());
    let tasks = tree["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0]["item"], "read");
    assert_eq!(tasks[1]["after"], json!(["read"]));
    assert!(
        tasks.iter().all(|t| t["status"] == "completed"),
        "{tasks:?}"
    );
    assert!(tasks[0]["events"].as_u64().unwrap() > 0);
    assert!(tree["goals"].as_array().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Read access to the log is restricted, and a retention period is
// configurable: old content expires, events and the chain stay. [NFR-SEC-3,
// D-60]
// ---------------------------------------------------------------------------

#[test]
fn the_data_folder_is_open_to_its_owner_alone() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = replay_setup(dir.path());
    // A folder that already exists, opened to every user.
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let st = Command::new("icacls")
        .arg(&data)
        .args(["/grant", "*S-1-5-32-545:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(st.status.success());
    assert!(human::dacl_sddl(&data).unwrap().contains(";;;BU)"));
    let k = open(dir.path(), &cfg);
    // The accounts the rule names, as Windows writes them: the user (by an
    // alias when it is a well-known account, as the built-in Administrator
    // is on a CI runner), SYSTEM and the Administrators.
    let sids_of = |sddl: &str| -> Vec<String> {
        sddl.split('(')
            .skip(1)
            .map(|a| {
                a.trim_end_matches(')')
                    .rsplit(';')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    let rule = human::data_dir_rule().unwrap();
    let allowed = sids_of(&rule);
    assert_eq!(allowed.len(), 3, "{rule}");
    for path in [data.clone(), data.join("log.db")] {
        let sddl = human::dacl_sddl(&path).unwrap();
        let sids = sids_of(&sddl);
        for sid in &sids {
            assert!(
                allowed.contains(sid),
                "{} is open to {sid}: {sddl}",
                path.display()
            );
        }
        assert!(sids.contains(&allowed[0]), "{sddl}");
    }
    assert!(human::dacl_sddl(&data).unwrap().starts_with("D:P"));
    drop(k);
}

#[test]
fn retention_expires_old_content_but_keeps_every_event_and_the_chain() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
            "instructions": WRITER, "tools": ["t.read", "t.publish"],
            "output_schema": { "type": "object", "required": ["summary"] }
        }]),
        json!({ "w": model("scripted-w", json!([
            { "when_contains": "Publish", "text": act("t.publish") },
            { "when_contains": "PAGE-TEXT", "text": work(json!({ "summary": "read it" })) },
            { "text": act("t.read") }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let done = submit(&mut k, "Read a page and sum it up");
    k.run_until_idle().unwrap();
    // A goal still open: its action waits for the human.
    let open_goal = submit(&mut k, "Publish a note");
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, done), "produced");
    let hash_of = |k: &Kernel, goal: GoalId, t: &str, key: &str| -> String {
        of_type(&goal_events(k, goal), t)[0].payload[key]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let observation = hash_of(&k, done, "observation.recorded", "content");
    let old_input = hash_of(&k, done, "role.started", "input");
    let open_input = hash_of(&k, open_goal, "role.started", "input");
    let done_invocation = of_type(&goal_events(&k, done), "role.invoked")[0].id;
    let open_invocation = of_type(&goal_events(&k, open_goal), "role.invoked")[0].id;
    let count = events(&k).len();

    // Unset, nothing expires. Global only.
    let bad = refused(k.handle_human(HumanRequest::SetPolicy {
        key: "retention.days".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    assert!(bad.contains("global"), "{bad}");
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "retention.days".into(),
        value: json!(0),
        pack: None,
        global: true,
    }));
    let ev = events(&k);
    let applied = of_type(&ev, "retention.applied");
    assert_eq!(applied.len(), 1);
    assert!(applied[0].payload["expired"].as_u64().unwrap() > 0);
    // Every event is still there, and the chain holds.
    assert!(ev.len() > count);
    let report = ok(k.handle_human(HumanRequest::Verify));
    assert_eq!(report["events"], ev.len());
    // The finished goal's content is gone; the open goal's is kept.
    assert!(k.log().get_json(&observation).unwrap().is_none());
    assert!(k.log().get_json(&old_input).unwrap().is_none());
    assert!(k.log().get_json(&open_input).unwrap().is_some());
    let msg = refused(replay(&mut k, done_invocation, None));
    assert!(msg.contains("expired"), "{msg}");
    ok(replay(&mut k, open_invocation, None));
    // The kernel restarts on a log whose old content has expired, and the
    // open goal carries on.
    drop(k);
    let mut k = open(dir.path(), &cfg);
    let esc = ok(k.handle_human(HumanRequest::Escalations));
    assert_eq!(esc.as_array().unwrap().len(), 1);
    assert!(log::verify(dir.path().join("data").join("log.db")).is_ok());
    drop(k);
}

/// Retention also runs daily, on a timer from the clock (D-60, invariant
/// 11), with no change of the period: content last used after the period
/// was set expires at the next daily run. The test delivers the due timer as
/// the clock does, since the clock keeps real time.
#[test]
fn retention_runs_again_each_day_on_its_timer() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
            "instructions": WRITER,
            "output_schema": { "type": "object", "required": ["summary"] }
        }]),
        json!({ "w": model("scripted-w", json!([
            { "text": work(json!({ "summary": "a note" })) }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "retention.days".into(),
        value: json!(0),
        pack: None,
        global: true,
    }));
    let ev = events(&k);
    let first = of_type(&ev, "retention.applied");
    assert_eq!(first.len(), 1);
    // The run set the next one, a day on.
    let next: Vec<&Event> = of_type(&ev, "timer.set")
        .into_iter()
        .filter(|e| e.payload["purpose"] == "retention.next")
        .collect();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].caused_by, Some(first[0].id));
    let day = next[0].payload["fires_at_ms"].as_i64().unwrap() - first[0].time_ms;
    assert!((86_399_000..=86_401_000).contains(&day), "{day}");

    // A goal finishes after the period was set; its content is not expired
    // until a run comes.
    let goal = submit(&mut k, "Write a note");
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, goal), "produced");
    let output = of_type(&goal_events(&k, goal), "work.produced")[0].payload["output"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!k.log().blob_expired(&output).unwrap());

    // The day passes: the clock delivers the timer.
    let tx = k.commands();
    tx.send(by_your_leave::kernel::Command::TimerDue { timer: next[0].id })
        .unwrap();
    tx.send(by_your_leave::kernel::Command::Shutdown).unwrap();
    k.serve(|_| false).unwrap();

    let ev = events(&k);
    let fired: Vec<&Event> = of_type(&ev, "timer.fired")
        .into_iter()
        .filter(|e| e.payload["timer_id"] == next[0].payload["timer_id"])
        .collect();
    assert_eq!(fired.len(), 1);
    let applied = of_type(&ev, "retention.applied");
    assert_eq!(applied.len(), 2, "no daily run");
    assert_eq!(applied[1].caused_by, Some(fired[0].id));
    assert!(k.log().blob_expired(&output).unwrap());
    // And the run after it is set.
    let later: Vec<&Event> = of_type(&ev, "timer.set")
        .into_iter()
        .filter(|e| e.payload["purpose"] == "retention.next")
        .collect();
    assert_eq!(later.len(), 2);
    assert_eq!(later[1].caused_by, Some(applied[1].id));
}

// ---------------------------------------------------------------------------
// A repeated skill load is refused (D-88): the same role, on the same
// thread, asking again for a skill or file at the same effective version.
// ---------------------------------------------------------------------------

/// The reasons each rejection of a goal's roles gave, in order.
fn rejections(k: &Kernel, goal: GoalId) -> Vec<String> {
    of_type(&goal_events(k, goal), "role.output_rejected")
        .iter()
        .map(|e| e.payload["reasons"][0].as_str().unwrap().to_owned())
        .collect()
}

/// A second request for a skill, or for one file of it, is rejected with
/// the reason; another file of it, or a second role on the same thread, may
/// load it.
#[test]
fn a_repeated_skill_load_is_rejected_and_another_file_or_role_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([
            {
                "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
                "instructions": WRITER, "skills": ["style"],
                "output_schema": { "type": "object", "required": ["summary"] }
            },
            {
                "name": "checker", "checks": "writer", "model": "c",
                "instructions": CHECKER, "skills": ["style"]
            }
        ]),
        json!({
            "w": model("scripted-w", json!([
                { "when_contains": "`style/reference/a.md` is already loaded",
                  "text": work(json!({ "summary": "done" })) },
                { "when_contains": "REF-TEXT", "text": load("style/reference/a.md") },
                { "when_contains": "`style` is already loaded", "text": load("style/reference/a.md") },
                { "when_contains": "OLD-STYLE", "text": load("style") },
                { "text": load("style") }
            ])),
            "c": model("scripted-c", json!([
                { "when_contains": "OLD-STYLE",
                  "text": work(json!({ "passed": true, "reasons": [] })) },
                { "text": load("style") }
            ]))
        }),
        json!({}),
    );
    write_file(
        &dir.path()
            .join("skills")
            .join("style")
            .join("reference")
            .join("a.md"),
        "REF-TEXT: a word list.\n",
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Write a note");
    k.run_until_idle().unwrap();

    let reasons = rejections(&k, goal);
    assert_eq!(
        reasons,
        [
            "skill `style` is already loaded at this version: it is in your input",
            "skill `style/reference/a.md` is already loaded at this version: it is in your input",
        ]
    );
    // The writer loaded the skill and one file of it once each, and the
    // checker, on the same thread, loaded the skill too.
    let loaded: Vec<(String, String, Option<String>)> =
        of_type(&goal_events(&k, goal), "skill.loaded")
            .iter()
            .map(|e| {
                let role = k.state().invocations[&e.caused_by.unwrap()].role.clone();
                (
                    role,
                    e.payload["skill"].as_str().unwrap().to_owned(),
                    e.payload["file"].as_str().map(str::to_owned),
                )
            })
            .collect();
    assert_eq!(
        loaded,
        [
            ("writer".to_owned(), "style".to_owned(), None),
            (
                "writer".to_owned(),
                "style".to_owned(),
                Some("reference/a.md".to_owned())
            ),
            ("checker".to_owned(), "style".to_owned(), None),
        ]
    );
    assert_eq!(status_of(&mut k, goal), "completed");
}

/// In a planned goal each task is a thread of its own: a role that loaded
/// a skill in one task may load it in another.
#[test]
fn a_skill_loaded_in_one_task_may_be_loaded_in_another() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([
            {
                "name": "planner", "subscribes": ["goal.submitted"], "model": "w",
                "instructions": PLANNER, "plans": true
            },
            {
                "name": "writer", "model": "w", "instructions": WRITER, "skills": ["style"],
                "output_schema": { "type": "object", "required": ["summary"] }
            }
        ]),
        json!({ "w": model("scripted-w", json!([
            { "when_contains": PLANNER, "text": work(json!({ "items": [
                { "id": "one", "role": "writer", "brief": "Write part one", "after": [] },
                { "id": "two", "role": "writer", "brief": "Write part two", "after": ["one"] }
            ] })) },
            { "when_contains": "OLD-STYLE", "text": work(json!({ "summary": "a part" })) },
            { "text": load("style") }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Write a note in two parts");
    k.run_until_idle().unwrap();
    let loaded = of_type(&goal_events(&k, goal), "skill.loaded").len();
    assert_eq!(loaded, 2, "one load in each task");
    assert!(
        rejections(&k, goal).is_empty(),
        "{:?}",
        rejections(&k, goal)
    );
}

/// After an accepted update changes the skill's effective version, the same
/// role on the same thread may load it again and is given the newer text;
/// after the update is reverted, again, with the earlier text. A load at the
/// version it already has is still a repeat.
#[test]
fn a_skill_may_be_loaded_again_after_its_version_changes() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning_setup(dir.path(), false);
    // A second pack whose role loads `style` and waits for the human twice
    // on one thread, so the version can change under it.
    write_file(
        &dir.path().join("packs").join("pub").join("pack.json"),
        &json!({
            "format": 1, "name": "pub", "version": "1.0.0", "description": "Publishes notes.",
            "roles": [{
                "name": "publisher", "subscribes": ["goal.submitted"], "model": "p",
                "instructions": "PUBLISHER", "skills": ["style"], "tools": ["t.publish"],
                "output_schema": { "type": "object", "required": ["summary"] }
            }]
        })
        .to_string(),
    );
    let mut c: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    c["packs"].as_array_mut().unwrap().push(json!("pub"));
    c["models"]["p"] = model(
        "scripted-p",
        json!([
            { "when_contains": "already loaded at this version", "text": work(json!({ "summary": "published" })) },
            { "when_contains": "ANSWER-TWO", "text": load("style") },
            { "when_contains": "NEW-STYLE", "text": json!({ "question": {
                "text": "Publish it?", "options": [] } }).to_string() },
            { "when_contains": "PUB-DONE", "text": load("style") },
            { "when_contains": "OLD-STYLE", "text": act("t.publish") },
            { "text": load("style") }
        ]),
    );
    write_file(&cfg, &c.to_string());
    let mut k = open(dir.path(), &cfg);

    // The learner's proposal, from three failed checks in `notes`.
    submit(&mut k, "Write a note");
    k.run_until_idle().unwrap();
    let proposal = of_type(&events(&k), "knowledge.proposed")[0].id;

    let goal = id_of(ok(k.handle_human(HumanRequest::SubmitGoal {
        description: "Publish a note".into(),
        project: None,
        simulate: false,
        pack: Some("pub".into()),
    })));
    k.run_until_idle().unwrap();
    let waiting = |k: &mut Kernel| -> String {
        let all = ok(k.handle_human(HumanRequest::Escalations));
        all.as_array()
            .unwrap()
            .iter()
            .find(|e| e["goal"] == goal.to_string())
            .expect("the publisher waits")["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first_wait = waiting(&mut k);

    // The update is accepted while the role waits on its action.
    ok(k.handle_human(HumanRequest::AcceptKnowledge {
        proposal: proposal.to_string(),
        note: None,
    }));
    ok(k.handle_human(HumanRequest::Answer {
        escalation: first_wait,
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();

    // It is reverted while the role waits on its question.
    let second_wait = waiting(&mut k);
    ok(k.handle_human(HumanRequest::RevertKnowledge {
        skill: "style".into(),
        reason: "Back to the original.".into(),
    }));
    ok(k.handle_human(HumanRequest::Answer {
        escalation: second_wait,
        answer: "ANSWER-TWO".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();

    let versions = style_versions(&k, goal);
    assert_eq!(versions.len(), 3, "{versions:?}");
    assert_ne!(versions[0], versions[1]);
    assert_eq!(versions[0], versions[2]);
    let texts = style_texts(&k, goal);
    assert!(texts[0].contains("OLD-STYLE"));
    assert!(texts[1].contains("NEW-STYLE"));
    assert!(texts[2].contains("OLD-STYLE"));
    // The load after that, at the version it already had, was refused.
    assert_eq!(
        rejections(&k, goal),
        ["skill `style` is already loaded at this version: it is in your input"]
    );
    assert_eq!(status_of(&mut k, goal), "produced");
}

fn id_of(v: Value) -> GoalId {
    v["goal"].as_str().unwrap().parse().unwrap()
}

// ---------------------------------------------------------------------------
// Findings from the first real-model run (B-89).
// ---------------------------------------------------------------------------

/// The learner may hand in edits instead of the whole text; the kernel
/// applies them to the text it gave, and logs the text that results. An
/// edit whose `old` text is not in the skill once is refused, with the
/// reason, and the learner tries again.
#[test]
fn the_learner_hands_in_edits_and_the_kernel_applies_them() {
    let dir = tempfile::tempdir().unwrap();
    let edits = |old: &str| {
        work(json!({
            "skill": "style",
            "edits": [{ "old": old, "new": "NEW-STYLE: write short notes." }],
            "rationale": "Three notes failed for being too long."
        }))
    };
    let cfg = learning_setup_with(
        dir.path(),
        false,
        json!([
            { "when_contains": "occurs 0 times", "text": edits("OLD-STYLE: write long notes.") },
            { "text": edits("a line the skill does not have") }
        ]),
    );
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, "Write a note");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let rejected = of_type(&ev, "role.output_rejected");
    assert!(
        rejected.iter().any(|r| r.payload["reasons"][0]
            .as_str()
            .unwrap()
            .contains("edit 1: its `old` text occurs 0 times")),
        "{rejected:?}"
    );
    let p = of_type(&ev, "knowledge.proposed")[0];
    assert_eq!(p.payload["file"], "SKILL.md");
    let text = k
        .log()
        .get_json(p.payload["content"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(text, NEW_STYLE);
    let listed = ok(k.handle_human(HumanRequest::Knowledge));
    assert_eq!(listed[0]["content"], NEW_STYLE);
    assert_eq!(listed[0]["base_content"], OLD_STYLE);
}

/// A goal stopped while its role works gets nothing more from that role:
/// the role's process ends, and what it would have handed in is not logged.
/// The model call it had out is still logged, as every call is.
#[test]
fn a_goal_stopped_while_its_role_works_gets_nothing_more_from_it() {
    use by_your_leave::kernel::Command;
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        json!([{
            "name": "writer", "subscribes": ["goal.submitted"], "model": "w",
            "instructions": WRITER, "skills": ["style"],
            "output_schema": { "type": "object", "required": ["summary"] }
        }]),
        json!({ "w": model("scripted-w", json!([
            { "sleep_ms": 4000, "text": load("style") }
        ])) }),
        json!({}),
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, "Write a note");
    // The cancel arrives while the model call is out.
    let tx = k.commands();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let (reply, answer) = std::sync::mpsc::channel();
        tx.send(Command::Human {
            request: HumanRequest::CancelGoal {
                goal: goal.to_string(),
                reason: "Not needed after all.".into(),
            },
            reply,
            elevation: Default::default(),
        })
        .unwrap();
        answer.recv().unwrap()
    });
    k.run_until_idle().unwrap();
    assert!(matches!(
        canceller.join().unwrap(),
        HumanResponse::Ok { .. }
    ));
    let ev = goal_events(&k, goal);
    let failed = ev
        .iter()
        .position(|e| e.event_type == "goal.failed")
        .expect("the goal is stopped");
    let after: Vec<&str> = ev[failed + 1..]
        .iter()
        .map(|e| e.event_type.as_str())
        .collect();
    assert!(
        after
            .iter()
            .all(|t| ["model.called", "timer.set", "timer.fired"].contains(t)),
        "{after:?}"
    );
    assert!(of_type(&ev, "skill.loaded").is_empty());
    assert_eq!(of_type(&ev, "model.called").len(), 1);
}
