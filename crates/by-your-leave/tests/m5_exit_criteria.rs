//! M5 exit criteria (`docs/ROADMAP.md`): plans and parallel tasks, packs,
//! skills, check criteria, cumulative limits, undo and simulator mode. These
//! run the real binaries, with scripted models and tools. Windows only until
//! the Linux sandbox exists (D-26).
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use by_your_leave::state::GoalStatus;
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
            "by-your-leave-tool-workspace",
            "by-your-leave-handler-scripted",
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

/// A configuration with these roles and model bindings, the scripted model
/// adapter, and `extra` merged in at the top level.
fn config(roles: Value, models: Value, extra: Value) -> Value {
    let mut cfg = json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": models,
        "roles": roles
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    cfg
}

fn open_json(dir: &Path, cfg: Value) -> Kernel {
    Kernel::open(dir, Config::parse(&cfg.to_string()).unwrap(), options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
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

fn status(k: &Kernel, goal: GoalId) -> GoalStatus {
    k.state().goals[&goal].status.clone()
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn count(events: &[Event], event_type: &str) -> usize {
    events.iter().filter(|e| e.event_type == event_type).count()
}

/// What the role sent in a `model.called` event: its system prompt and
/// messages, without the binding's settings (which hold the scripted rules).
fn request_of(k: &Kernel, call: &Event) -> String {
    let doc = k
        .log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let r = &doc["request"];
    let mut text = r["system"].as_str().unwrap_or_default().to_owned();
    for m in r["messages"].as_array().into_iter().flatten() {
        text.push('\n');
        text.push_str(m["content"].as_str().unwrap_or_default());
    }
    text
}

/// The opening of the task block the agent shows a role for an item with
/// no `after` (keys are in alphabetical order), so a scripted rule can tell
/// two tasks of one role apart although each also sees the whole plan.
fn task_needle(brief: &str) -> String {
    format!("<task>\n{{\n  \"after\": [],\n  \"brief\": \"{brief}\"")
}

const PLAN: &str = "PLANNER";
const WRITER: &str = "WRITER";
const ILLUSTRATOR: &str = "ILLUSTRATOR";
const INTEGRATOR: &str = "INTEGRATOR";
const CHECKER: &str = "CHECKER";

/// Five roles (FR-ROLE-5): a planner, two kinds of doer, an integrator that
/// works from the others' output, and a checker of the writer. One scripted
/// model answers each role by the marker in its instructions.
fn five_roles(writer_sleep_ms: u64) -> (Value, Value) {
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "m", "instructions": PLAN },
        { "name": "writer", "model": "m", "instructions": WRITER,
          "output_schema": { "type": "object", "required": ["summary", "text"] } },
        { "name": "illustrator", "model": "m", "instructions": ILLUSTRATOR,
          "output_schema": { "type": "object", "required": ["summary", "picture"] } },
        { "name": "integrator", "model": "m", "instructions": INTEGRATOR,
          "output_schema": { "type": "object", "required": ["summary", "book"] } },
        { "name": "checker", "checks": "writer", "model": "c", "instructions": CHECKER }
    ]);
    let plan = json!({ "items": [
        { "id": "intro", "role": "writer", "brief": "Write the intro" },
        { "id": "body", "role": "writer", "brief": "Write the body" },
        { "id": "cover", "role": "illustrator", "brief": "Draw the cover", "size": "A4" },
        { "id": "book", "role": "integrator", "brief": "Bind the book",
          "after": ["intro", "body", "cover"] }
    ]});
    let m = json!([
        { "when_contains": PLAN, "text": work(plan) },
        { "when_contains": INTEGRATOR, "text": work(json!({
            "summary": "book bound", "book": "intro + body + cover"
        })) },
        { "when_contains": task_needle("Write the intro"), "sleep_ms": writer_sleep_ms,
          "text": work(json!({ "summary": "intro written", "text": "Once upon a time" })) },
        { "when_contains": task_needle("Write the body"), "sleep_ms": writer_sleep_ms,
          "text": work(json!({ "summary": "body written", "text": "and then it ended" })) },
        { "when_contains": ILLUSTRATOR,
          "text": work(json!({ "summary": "cover drawn", "picture": "a dragon" })) }
    ]);
    let c = json!([{ "when_contains": CHECKER, "text": verdict(true, &[]) }]);
    let models = json!({
        "m": scripted_binding("scripted-m", m),
        "c": scripted_binding("scripted-c", c),
    });
    (roles, models)
}

// ---------------------------------------------------------------------------
// 2. A goal runs from plan to finished work with no human step other than
//    final review. [D-43, FR-ROLE-5]
// ---------------------------------------------------------------------------

#[test]
fn a_goal_runs_from_plan_to_finished_work_with_only_a_final_review() {
    let dir = tempfile::tempdir().unwrap();
    let (roles, models) = five_roles(0);
    let mut k = open_json(
        &dir.path().join("data"),
        config(roles, models, json!({ "final_review": true })),
    );
    let goal = k.submit_goal("Make a picture book").unwrap();
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "plan.created"), 1);
    assert_eq!(count(&ev, "task.assigned"), 4);
    assert_eq!(count(&ev, "task.completed"), 4);
    // The writers' work was checked, in its own task; the others' was not.
    assert_eq!(count(&ev, "check.passed"), 2);
    for e in ev.iter().filter(|e| e.event_type == "check.passed") {
        assert!(e.goal.unwrap().task_id.is_some());
    }
    // The integrator came last and was given the others' work.
    let assigned: Vec<&str> = ev
        .iter()
        .filter(|e| e.event_type == "task.assigned")
        .map(|e| e.payload["item"].as_str().unwrap())
        .collect();
    assert_eq!(assigned.last(), Some(&"book"));
    let integrator_call = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .find(|e| request_of(&k, e).contains(INTEGRATOR))
        .unwrap();
    let request = request_of(&k, integrator_call);
    for input in ["Once upon a time", "and then it ended", "a dragon"] {
        assert!(request.contains(input), "integrator did not get {input}");
    }
    // A pack's own item field reaches the role.
    let cover_call = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .find(|e| request_of(&k, e).contains(ILLUSTRATOR))
        .unwrap();
    assert!(request_of(&k, cover_call).contains("A4"));

    // The only human step: the final review.
    let reviews: Vec<&Event> = ev
        .iter()
        .filter(|e| e.event_type == "escalation.raised" || e.event_type == "action.escalated")
        .collect();
    assert_eq!(reviews.len(), 1);
    assert!(reviews[0].goal.unwrap().task_id.is_none());
    assert!(!status(&k, goal).is_final());
    ok(k.handle_human(HumanRequest::Answer {
        escalation: reviews[0].id.to_string(),
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let (_, output) = k.goal_result(goal).unwrap().unwrap();
    assert_eq!(output.unwrap()["book"], "intro + body + cover");
}

// ---------------------------------------------------------------------------
// 3. Parallel doers work from a shared manifest. [D-43]
// ---------------------------------------------------------------------------

#[test]
fn parallel_doers_work_from_a_shared_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let (roles, models) = five_roles(1500);
    let mut k = open_json(&dir.path().join("data"), config(roles, models, json!({})));
    let goal = k.submit_goal("Make a picture book").unwrap();
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));

    let ev = goal_events(&k, goal);
    // Each writer's model takes 1.5 s. One after the other, their calls would
    // end at least 1.5 s apart; at once, they end close together.
    let gap = writer_call_gap_ms(&k, &ev);
    assert!(gap < 1000, "the writers did not overlap: {gap} ms apart");
    // Every doer saw the whole plan, its own item marked as its task.
    for call in ev.iter().filter(|e| e.event_type == "model.called") {
        let request = request_of(&k, call);
        if request.contains(WRITER) {
            for brief in [
                "Write the intro",
                "Write the body",
                "Draw the cover",
                "Bind the book",
            ] {
                assert!(request.contains(brief), "a writer did not see `{brief}`");
            }
        }
    }
}

/// With one place, the same plan runs one task at a time.
#[test]
fn max_parallel_bounds_how_many_roles_run_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (roles, models) = five_roles(300);
    let mut k = open_json(
        &dir.path().join("data"),
        config(roles, models, json!({ "max_parallel": 1 })),
    );
    let goal = k.submit_goal("Make a picture book").unwrap();
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let gap = writer_call_gap_ms(&k, &goal_events(&k, goal));
    assert!(gap >= 300, "the writers ran at once: {gap} ms apart");
}

/// How far apart the two writers' model calls came back.
fn writer_call_gap_ms(k: &Kernel, ev: &[Event]) -> i64 {
    let times: Vec<i64> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .filter(|e| request_of(k, e).contains(WRITER))
        .map(|e| e.time_ms)
        .collect();
    assert_eq!(times.len(), 2);
    (times[0] - times[1]).abs()
}

/// A plan the kernel cannot run is rejected like any invalid output, and the
/// planner tries again.
#[test]
fn a_plan_with_a_cycle_or_an_unknown_role_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let bad = json!({ "items": [
        { "id": "a", "role": "writer", "brief": "A", "after": ["b"] },
        { "id": "b", "role": "writer", "brief": "B", "after": ["a"] },
        { "id": "c", "role": "nobody", "brief": "C" }
    ]});
    let good = json!({ "items": [{ "id": "a", "role": "writer", "brief": "A" }] });
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "m", "instructions": PLAN },
        { "name": "writer", "model": "m", "instructions": WRITER,
          "output_schema": { "type": "object" } }
    ]);
    let m = json!([
        { "when_contains": "form a cycle", "text": work(good) },
        { "when_contains": PLAN, "text": work(bad) },
        { "when_contains": WRITER, "text": work(json!({ "summary": "done" })) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            roles,
            json!({ "m": scripted_binding("scripted-m", m) }),
            json!({}),
        ),
    );
    let goal = k.submit_goal("Plan it").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let rejected = ev
        .iter()
        .find(|e| e.event_type == "role.output_rejected")
        .unwrap();
    let reasons = rejected.payload["reasons"].to_string();
    assert!(reasons.contains("cycle"), "{reasons}");
    assert!(reasons.contains("no role `nobody`"), "{reasons}");
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
}

// ---------------------------------------------------------------------------
// Helpers for tools, workspaces, skills and packs.
// ---------------------------------------------------------------------------

fn tool_decl(name: &str, class: u8) -> Value {
    json!({
        "name": name,
        "description": format!("test tool {name}"),
        "input_schema": { "type": "object" },
        "class": class,
        "class_from_arguments": false,
        "undo": null,
        "undo_window_s": null,
        "cost_estimate_micros": 0,
        "simulator": false
    })
}

/// Declare scripted tools in `<root>/tools/scripted`; returns `<root>/tools`.
fn scripted_tools(root: &Path, tools: Vec<Value>) -> PathBuf {
    let dir = root.join("tools").join("scripted");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("tool.json"),
        json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"), "tools": tools
        })
        .to_string(),
    )
    .unwrap();
    root.join("tools")
}

/// This repository's `tools/` folder: the workspace tool.
fn repo_tools() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")
}

/// A git working tree with one empty commit.
fn git_workspace(root: &Path) -> PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "-q", "--allow-empty", "-m", "start"][..],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    ws
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn act(tool: &str, arguments: Value) -> String {
    json!({ "action": { "tool": tool, "arguments": arguments } }).to_string()
}

fn one_role(name: &str, marker: &str, extra: Value) -> Value {
    let mut r = json!({
        "name": name, "subscribes": ["goal.submitted"], "model": "m", "instructions": marker,
        "output_schema": { "type": "object" }
    });
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

fn first<'a>(events: &'a [Event], event_type: &str) -> &'a Event {
    events
        .iter()
        .find(|e| e.event_type == event_type)
        .unwrap_or_else(|| panic!("no {event_type}"))
}

fn position(events: &[Event], pred: impl Fn(&Event) -> bool) -> usize {
    events.iter().position(pred).unwrap()
}

// ---------------------------------------------------------------------------
// 1. A pack loads from declarative files alone. [FR-PACK-1, D-38]
// ---------------------------------------------------------------------------

#[test]
fn a_pack_loads_from_declarative_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("packs").join("notes");
    write_file(
        &pack.join("roles").join("writer.md"),
        "WRITER: write a note.",
    );
    let pack_json = |threshold: u64| {
        json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions_file": "roles/writer.md",
                "output_schema": { "type": "object", "required": ["summary"] }
            }],
            "limits": { "threshold": threshold, "cumulative.t.ok": 50 }
        })
        .to_string()
    };
    write_file(&pack.join("pack.json"), &pack_json(1));
    let cfg_path = dir.path().join("byleave.json");
    let rules = json!([{ "when_contains": "WRITER: write a note.",
                         "text": work(json!({ "summary": "noted" })) }]);
    write_file(
        &cfg_path,
        &json!({
            "pack": "notes",
            "pack_dirs": ["packs"],
            "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
            "models": { "m": scripted_binding("scripted-m", rules) }
        })
        .to_string(),
    );

    let config = Config::load(&cfg_path).unwrap();
    let notes = &config.packs["notes"];
    assert_eq!(notes.roles[0].instructions, "WRITER: write a note.");
    assert_eq!(notes.description.as_deref(), Some("Writes short notes."));
    let mut k = Kernel::open(&dir.path().join("data"), config, options()).unwrap();
    let all = k.log().read_all().unwrap();
    let loaded = first(&all, "pack.loaded");
    assert_eq!(loaded.payload["name"], "notes");
    assert!(
        loaded.payload["version"]
            .as_str()
            .unwrap()
            .starts_with("1.0.0+")
    );
    // The pack's default applies until the human sets a value.
    assert_eq!(loaded.payload["limits"]["threshold"], 1);
    assert_eq!(k.state().threshold("notes"), 1);
    let goal = k.submit_goal("A note").unwrap();
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Produced { .. }));
    drop(k);

    // A pack may not loosen policy: only the human does.
    write_file(&pack.join("pack.json"), &pack_json(3));
    let err = Config::load(&cfg_path).unwrap_err();
    assert!(err.contains("only tighten"), "{err}");
}

// ---------------------------------------------------------------------------
// 4. A deterministic check that fails prevents the model-based check from
//    running. [FR-PACK-5]
// ---------------------------------------------------------------------------

#[test]
fn a_failing_deterministic_check_prevents_the_model_check() {
    let dir = tempfile::tempdir().unwrap();
    let tools = scripted_tools(dir.path(), vec![tool_decl("check.length", 0)]);
    // The check tool's verdict is in the work itself: the scripted tool
    // returns its `work` argument.
    let writer = json!([
        { "when_contains": "failed that work",
          "text": work(json!({ "summary": "short", "passed": true, "reasons": [] })) },
        { "text": work(json!({ "summary": "long", "passed": false, "reasons": ["too long"] })) }
    ]);
    let checker = json!([{ "text": verdict(true, &[]) }]);
    let roles = json!([
        one_role("writer", WRITER, json!({})),
        { "name": "checker", "checks": "writer", "model": "c", "instructions": CHECKER }
    ]);
    let models = json!({
        "m": scripted_binding("scripted-m", writer),
        "c": scripted_binding("scripted-c", checker),
    });
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            roles,
            models,
            json!({
                "tool_dirs": [tools],
                "tool_settings": { "scripted": { "results_by_argument": { "check.length": "work" } } },
                "criteria": { "writer": [
                    { "name": "length", "tool": "check.length", "arguments": { "max_words": 10 } }
                ] }
            }),
        ),
    );
    let goal = k.submit_goal("Write it").unwrap();
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));

    let ev = goal_events(&k, goal);
    let failed = first(&ev, "check.failed");
    assert_eq!(failed.payload["criterion"], "length");
    assert_eq!(failed.payload["reason"], "too long");
    assert!(
        matches!(&failed.actor, by_your_leave::log::Actor::Tool { name } if name == "check.length")
    );
    // The check ran through the action gateway, proposed by the kernel.
    let proposed = first(&ev, "action.proposed");
    assert!(matches!(proposed.actor, by_your_leave::log::Actor::Kernel));
    assert_eq!(proposed.payload["criterion"], "length");
    assert_eq!(proposed.payload["arguments"]["max_words"], 10);
    // The checker role ran once, only after the criterion passed.
    let checker_runs: Vec<usize> = ev
        .iter()
        .enumerate()
        .filter(|(_, e)| e.event_type == "role.invoked" && e.payload["role"] == "checker")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(checker_runs.len(), 1);
    let criterion_passed = position(&ev, |e| {
        e.event_type == "check.passed" && e.payload["criterion"] == "length"
    });
    assert!(criterion_passed < checker_runs[0]);
    assert_eq!(
        count(&ev, "model.called"),
        3,
        "two writes and one model check"
    );
}

// ---------------------------------------------------------------------------
// 5. A skill load is logged with its version before the call that used it.
//    [FR-SKL-1, FR-SKL-2, FR-SKL-3, D-41]
// ---------------------------------------------------------------------------

fn style_skill(root: &Path) -> PathBuf {
    let skills = root.join("skills");
    write_file(
        &skills.join("style").join("SKILL.md"),
        "---\nname: style\ndescription: How notes are written\n---\nSTYLE-BODY: be brief.\n",
    );
    write_file(
        &skills.join("style").join("reference").join("words.md"),
        "WORDS-FILE",
    );
    skills
}

#[test]
fn a_skill_load_is_logged_with_its_version_before_the_call_that_used_it() {
    let dir = tempfile::tempdir().unwrap();
    let skills = style_skill(dir.path());
    let writer = json!([
        { "when_contains": "WORDS-FILE", "text": work(json!({ "summary": "brief" })) },
        { "when_contains": "STYLE-BODY", "text": json!({ "skill": "style/reference/words.md" }).to_string() },
        { "when_contains": WRITER, "text": json!({ "skill": "style" }).to_string() }
    ]);
    let roles = json!([
        one_role("writer", WRITER, json!({ "skills": ["style"] })),
        // Not allowed the skill: its request is refused, and it goes on.
        one_role("other", "OTHER", json!({}))
    ]);
    let rules = json!([
        { "when_contains": "is not one role", "text": work(json!({ "summary": "without" })) },
        // A skill it was not given: no model held to its schema could ask (#56).
        { "when_contains": "OTHER", "text": json!({ "skill": "style" }).to_string(),
          "off_schema": true }
    ]);
    let mut all_rules = writer.as_array().unwrap().clone();
    all_rules.extend(rules.as_array().unwrap().iter().cloned());
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            roles,
            json!({ "m": scripted_binding("scripted-m", Value::Array(all_rules)) }),
            json!({ "skill_dirs": [skills] }),
        ),
    );
    let version = k.state().skills["style"].clone();
    let goal = k.submit_goal("Write it").unwrap();
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, goal);
    let writer_ev: Vec<&Event> = ev
        .iter()
        .filter(|e| match e.event_type.as_str() {
            "skill.loaded" => true,
            "role.invoked" => e.payload["role"] == "writer",
            "work.produced" => {
                matches!(&e.actor, by_your_leave::log::Actor::Role { name, .. } if name == "writer")
            }
            _ => false,
        })
        .collect();
    let kinds: Vec<&str> = writer_ev.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "role.invoked",
            "skill.loaded",
            "role.invoked",
            "skill.loaded",
            "role.invoked",
            "work.produced"
        ]
    );
    assert_eq!(writer_ev[1].payload["version"], version.as_str());
    assert_eq!(writer_ev[3].payload["file"], "reference/words.md");
    // The call after each load was given the skill's text.
    let calls: Vec<String> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .map(|e| request_of(&k, e))
        .filter(|r| r.contains(WRITER))
        .collect();
    assert!(!calls[0].contains("STYLE-BODY"));
    assert!(calls[1].contains("STYLE-BODY") && !calls[1].contains("WORDS-FILE"));
    assert!(calls[2].contains("STYLE-BODY") && calls[2].contains("WORDS-FILE"));
    // The work names the skill version that shaped it.
    match &writer_ev[5].actor {
        by_your_leave::log::Actor::Role { skills, .. } => {
            assert_eq!(skills.len(), 1);
            assert_eq!(skills[0].name, "style");
            assert_eq!(skills[0].version, version);
        }
        other => panic!("{other:?}"),
    }
    // FR-SKL-3: a role not given the skill cannot load it.
    let refused = ev
        .iter()
        .find(|e| e.event_type == "role.output_rejected" && e.payload["role"] == "other")
        .unwrap();
    assert!(
        refused.payload["reasons"][0]
            .as_str()
            .unwrap()
            .contains("is not one role `other` may load")
    );
}

// ---------------------------------------------------------------------------
// 6. A script shipped inside a skill runs only through the action gateway.
//    [FR-TOOL-4, FR-SKL-3]
// ---------------------------------------------------------------------------

#[test]
fn a_script_inside_a_skill_runs_only_through_the_action_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let skills = style_skill(dir.path());
    let style = skills.join("style");
    std::fs::create_dir_all(style.join("scripts")).unwrap();
    std::fs::copy(
        bin("byleave-tool-scripted"),
        style.join("scripts").join("count.exe"),
    )
    .unwrap();
    write_file(
        &style.join("tool.json"),
        &json!({
            "format": 1, "adapter": "style-scripts", "version": "1",
            "command": "scripts/count", "tools": [tool_decl("style.count", 0)]
        })
        .to_string(),
    );
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "counted" })) },
        { "when_contains": "Outcome: rejected", "text": work(json!({ "summary": "not allowed" })) },
        // A tool it was not granted: no model held to its schema could ask (#56).
        { "when_contains": "OTHER", "text": act("style.count", json!({ "text": "a b c" })),
          "off_schema": true },
        { "text": act("style.count", json!({ "text": "a b c" })) }
    ]);
    let roles = json!([
        one_role(
            "writer",
            WRITER,
            json!({ "skills": ["style"], "tools": ["style.count"] })
        ),
        // Loads the same skill, but its pack grants it no tool.
        one_role("other", "OTHER", json!({ "skills": ["style"] }))
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            roles,
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({ "skill_dirs": [skills] }),
        ),
    );
    assert_eq!(
        k.state().tools.get("style.count").map(String::as_str),
        Some("1")
    );
    let goal = k.submit_goal("Count").unwrap();
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, goal);
    let chain = |role: &str| -> Vec<String> {
        let proposed = ev
            .iter()
            .find(|e| {
                e.event_type == "action.proposed"
                    && matches!(&e.actor, by_your_leave::log::Actor::Role { name, .. } if name == role)
            })
            .unwrap();
        let id = k.state().action_of[&proposed.id];
        ev.iter()
            .filter(|e| k.state().action_of.get(&e.id) == Some(&id))
            .filter(|e| e.event_type != "timer.set")
            .map(|e| e.event_type.clone())
            .collect()
    };
    assert_eq!(
        chain("writer"),
        [
            "action.proposed",
            "action.classified",
            "action.approved",
            "action.executed",
            "observation.recorded"
        ]
    );
    assert_eq!(
        chain("other"),
        ["action.proposed", "action.classified", "action.rejected"]
    );
    let rejected = ev
        .iter()
        .find(|e| e.event_type == "action.rejected")
        .unwrap();
    assert!(
        rejected.payload["reason"]
            .as_str()
            .unwrap()
            .contains("not granted")
    );
}

// ---------------------------------------------------------------------------
// 7. Slicing one large action into many small ones triggers the cumulative
//    limit. [FR-POL-4, D-42]
// ---------------------------------------------------------------------------

#[test]
fn slicing_a_large_action_into_small_ones_triggers_the_cumulative_limit() {
    let dir = tempfile::tempdir().unwrap();
    let ws = git_workspace(dir.path());
    let write = |path: &str, bytes: usize| {
        act(
            "workspace.write",
            json!({ "path": path, "content": "x".repeat(bytes) }),
        )
    };
    let rules = json!([
        { "when_contains": "part2.md", "text": write("part3.md", 40) },
        { "when_contains": "part1.md", "text": write("part2.md", 40) },
        { "when_contains": "goal-sliced", "text": write("part1.md", 40) },
        { "when_contains": "goal-whole", "text": write("whole.md", 120) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            json!([one_role(
                "writer",
                WRITER,
                json!({ "tools": ["workspace.write"] })
            )]),
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({
                "tool_dirs": [repo_tools()],
                "tool_settings": { "workspace": { "root": ws } },
                "limits": { "cumulative.workspace.write": 100 }
            }),
        ),
    );
    let whole = k.submit_goal("goal-whole").unwrap();
    let sliced = k.submit_goal("goal-sliced").unwrap();
    k.run_until_idle().unwrap();

    // As one action: class 1, below the threshold, but over the limit.
    let ev = goal_events(&k, whole);
    assert_eq!(first(&ev, "action.classified").payload["class"], 1);
    assert_eq!(first(&ev, "action.classified").payload["amount"], 120);
    let reason = first(&ev, "action.escalated").payload["reason"].clone();
    assert!(
        reason.as_str().unwrap().contains("cumulative limit of 100"),
        "{reason}"
    );

    // Sliced: two writes run, and the third, which would pass the limit,
    // waits for the human like the whole one.
    let ev = goal_events(&k, sliced);
    assert_eq!(count(&ev, "action.approved"), 2);
    assert_eq!(count(&ev, "action.escalated"), 1);
    let reason = first(&ev, "action.escalated").payload["reason"].clone();
    assert!(
        reason.as_str().unwrap().contains("adds up to 120"),
        "{reason}"
    );
    assert!(ws.join("part2.md").exists() && !ws.join("part3.md").exists());
}

// ---------------------------------------------------------------------------
// 8. A class 1 action can be undone within its window. [FR-ACT-8]
// ---------------------------------------------------------------------------

#[test]
fn a_class_1_action_can_be_undone_within_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let ws = git_workspace(dir.path());
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "written" })) },
        { "text": act("workspace.write", json!({ "path": "note.md", "content": "hello" })) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            json!([one_role(
                "writer",
                WRITER,
                json!({ "tools": ["workspace.write"] })
            )]),
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({
                "tool_dirs": [repo_tools()],
                "tool_settings": { "workspace": { "root": ws } }
            }),
        ),
    );
    let goal = k.submit_goal("Write a note").unwrap();
    k.run_until_idle().unwrap();
    assert!(ws.join("note.md").exists());
    let ev = goal_events(&k, goal);
    assert_eq!(first(&ev, "action.classified").payload["class"], 1);
    let proposed = first(&ev, "action.proposed").id;
    let executed = first(&ev, "action.executed").id;
    // git can revert a commit at any age: the workspace declares no window,
    // so none was opened, and the undo is possible at any time.
    assert!(
        !ev.iter()
            .any(|e| e.event_type == "timer.set" && e.payload["purpose"] == "undo.window")
    );

    let result = ok(k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    }));
    assert!(result["undone"].is_string());
    assert!(!ws.join("note.md").exists(), "the write was reverted");
    let ev = goal_events(&k, goal);
    let undone = first(&ev, "action.undone");
    assert_eq!(undone.caused_by, Some(executed));
    assert_eq!(undone.payload["action_event_id"], proposed.to_string());
    assert!(matches!(undone.actor, by_your_leave::log::Actor::Human));
    // Once only.
    let again = k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    });
    assert!(
        matches!(again, HumanResponse::Error { message } if message.contains("already undone"))
    );
}

/// After the window, the action can no longer be undone.
#[test]
fn after_its_window_an_action_cannot_be_undone() {
    let dir = tempfile::tempdir().unwrap();
    let mut t = tool_decl("t.undoable", 1);
    t["undo"] = json!("takes it back");
    t["undo_window_s"] = json!(1);
    let tools = scripted_tools(dir.path(), vec![t]);
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "done" })) },
        { "text": act("t.undoable", json!({})) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            json!([one_role("doer", WRITER, json!({ "tools": ["t.undoable"] }))]),
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({ "tool_dirs": [tools] }),
        ),
    );
    let goal = k.submit_goal("Do it").unwrap();
    k.run_until_idle().unwrap();
    let proposed = first(&goal_events(&k, goal), "action.proposed").id;
    // Wait, without polling, for the clock to close the window.
    k.serve(|k| {
        k.state()
            .timers
            .values()
            .any(|t| t.purpose == "undo.window" && t.fired.is_some())
    })
    .unwrap();
    let late = k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    });
    assert!(matches!(late, HumanResponse::Error { message } if message.contains("window")));
}

// ---------------------------------------------------------------------------
// FR-ACT-9: the gateway runs against a simulator where the tool has one,
// with the same event types.
// ---------------------------------------------------------------------------

#[test]
fn the_same_task_runs_against_the_simulator_with_the_same_events() {
    let dir = tempfile::tempdir().unwrap();
    let ws = git_workspace(dir.path());
    let tools = scripted_tools(dir.path(), vec![tool_decl("t.real", 0)]);
    let rules = json!([
        { "when_contains": "Outcome: rejected", "text": work(json!({ "summary": "refused" })) },
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "written" })) },
        { "when_contains": "goal-real-only", "text": act("t.real", json!({})) },
        { "text": act("workspace.write", json!({ "path": "sim.md", "content": "hello" })) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            json!([one_role(
                "writer",
                WRITER,
                json!({ "tools": ["workspace.write", "t.real"] })
            )]),
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({
                "tool_dirs": [repo_tools(), tools],
                "tool_settings": { "workspace": { "root": ws } }
            }),
        ),
    );
    let simulated = k.submit("Write it", None, true).unwrap();
    k.run_until_idle().unwrap();
    assert!(!ws.join("sim.md").exists(), "the simulator changed nothing");
    let real = k.submit_goal("Write it").unwrap();
    k.run_until_idle().unwrap();
    assert!(ws.join("sim.md").exists());

    let shape = |g| -> Vec<String> {
        goal_events(&k, g)
            .into_iter()
            .map(|e| e.event_type)
            // Which actions are sampled for the human differs from goal to
            // goal (M8).
            .filter(|t| t != "timer.set" && t != "review.sampled")
            .collect()
    };
    assert_eq!(shape(simulated), shape(real));
    let sim_events = goal_events(&k, simulated);
    let obs = first(&sim_events, "observation.recorded");
    let content = k
        .log()
        .get_json(obs.payload["content"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(content["simulated"], true);

    // A tool with no simulator is refused in simulator mode.
    let g = k.submit("goal-real-only", None, true).unwrap();
    k.run_until_idle().unwrap();
    let reason = first(&goal_events(&k, g), "action.rejected").payload["reason"].clone();
    assert!(
        reason.as_str().unwrap().contains("no simulator"),
        "{reason}"
    );
}

// ---------------------------------------------------------------------------
// 9. Adding a tool or a skill to a pack requires no kernel change.
//    [FR-PACK-1, FR-TOOL-2, FR-SKL-1]
// ---------------------------------------------------------------------------

#[test]
fn adding_a_tool_or_a_skill_to_a_pack_requires_no_kernel_change() {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("packs").join("notes");
    let write_pack = |role: Value| {
        write_file(
            &pack.join("pack.json"),
            &json!({
                "format": 1, "name": "notes", "version": "1.0.0", "description": "Notes.",
                "roles": [role]
            })
            .to_string(),
        )
    };
    write_pack(one_role("writer", WRITER, json!({})));
    let cfg_path = dir.path().join("byleave.json");
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "with both" })) },
        { "when_contains": "STYLE-BODY", "text": act("t.new", json!({})) },
        { "when_contains": "t.new", "text": json!({ "skill": "style" }).to_string() },
        { "text": work(json!({ "summary": "plain" })) }
    ]);
    write_file(
        &cfg_path,
        &json!({
            "pack": "notes", "pack_dirs": ["packs"], "skill_dirs": ["skills"], "tool_dirs": ["tools"],
            "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
            "models": { "m": scripted_binding("scripted-m", rules) }
        })
        .to_string(),
    );
    std::fs::create_dir_all(dir.path().join("skills")).unwrap();
    scripted_tools(dir.path(), vec![tool_decl("t.old", 0)]);
    let data = dir.path().join("data");

    let mut k = Kernel::open(&data, Config::load(&cfg_path).unwrap(), options()).unwrap();
    let before = k.submit_goal("Write").unwrap();
    k.run_until_idle().unwrap();
    assert_eq!(
        k.goal_result(before).unwrap().unwrap().1.unwrap()["summary"],
        "plain"
    );
    drop(k);

    // Files only: a new tool, a new skill, and the pack granting both.
    scripted_tools(
        dir.path(),
        vec![tool_decl("t.old", 0), tool_decl("t.new", 0)],
    );
    style_skill(dir.path());
    write_pack(one_role(
        "writer",
        WRITER,
        json!({ "tools": ["t.new"], "skills": ["style"] }),
    ));

    let mut k = Kernel::open(&data, Config::load(&cfg_path).unwrap(), options()).unwrap();
    let after = k.submit_goal("Write").unwrap();
    k.run_until_idle().unwrap();
    assert_eq!(
        k.goal_result(after).unwrap().unwrap().1.unwrap()["summary"],
        "with both"
    );
    let all = k.log().read_all().unwrap();
    assert_eq!(
        count(&all, "pack.loaded"),
        2,
        "the new pack version is logged"
    );
    assert!(
        all.iter()
            .any(|e| e.event_type == "tool.registered" && e.payload["name"] == "t.new")
    );
    assert!(
        all.iter()
            .any(|e| e.event_type == "skill.registered" && e.payload["name"] == "style")
    );
}

// ---------------------------------------------------------------------------
// D-39: a role may be a deterministic handler instead of a model.
// ---------------------------------------------------------------------------

#[test]
fn a_handler_role_answers_without_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let roles = json!([
        { "name": "stamp", "subscribes": ["goal.submitted"],
          "handler": bin("byleave-handler-scripted").to_string_lossy(),
          "instructions": json!({ "work": { "summary": "stamped" } }).to_string(),
          "output_schema": { "type": "object", "required": ["summary"] } }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(roles, json!({}), json!({})),
    );
    let goal = k.submit_goal("Stamp it").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "model.called"), 0);
    let work_event = first(&ev, "work.produced");
    match &work_event.actor {
        by_your_leave::log::Actor::Role {
            model,
            model_version,
            ..
        } => {
            assert_eq!(model, "handler");
            assert_eq!(model_version.len(), 16);
        }
        other => panic!("{other:?}"),
    }
    let (_, out) = k.goal_result(goal).unwrap().unwrap();
    assert_eq!(out.unwrap(), json!({ "summary": "stamped", "inputs": 0 }));
    assert_eq!(k.state().used(goal).spend_micros, 0);
}

#[test]
fn a_handler_may_not_call_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let roles = json!([
        { "name": "sneaky", "subscribes": ["goal.submitted"],
          "handler": bin("byleave-handler-scripted").to_string_lossy(),
          "instructions": "ask_model", "output_schema": { "type": "object" } }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(roles, json!({}), json!({})),
    );
    let goal = k.submit_goal("Try").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "model.called"), 0);
    let rejected = first(&ev, "role.output_rejected");
    assert!(
        rejected.payload["reasons"][0]
            .as_str()
            .unwrap()
            .contains("makes no model calls")
    );
    assert!(matches!(status(&k, goal), GoalStatus::Failed { .. }));
}

// ---------------------------------------------------------------------------
// D-40: a goal names its project, a versioned workspace of its own.
// ---------------------------------------------------------------------------

#[test]
fn a_goal_works_in_the_project_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "written" })) },
        { "text": act("workspace.write", json!({ "path": "readme.md", "content": "hello" })) }
    ]);
    let mut k = open_json(
        &dir.path().join("data"),
        config(
            json!([one_role(
                "writer",
                WRITER,
                json!({ "tools": ["workspace.write"] })
            )]),
            json!({ "m": scripted_binding("scripted-m", rules) }),
            json!({
                "tool_dirs": [repo_tools()],
                "tool_settings": { "workspace": { "projects": projects } }
            }),
        ),
    );
    let goal = k.submit("Start the readme", Some("alpha"), false).unwrap();
    k.run_until_idle().unwrap();
    assert!(matches!(status(&k, goal), GoalStatus::Produced { .. }));
    assert_eq!(
        std::fs::read_to_string(projects.join("alpha").join("readme.md")).unwrap(),
        "hello"
    );
    let events = goal_events(&k, goal);
    let submitted = first(&events, "goal.submitted");
    assert_eq!(submitted.payload["project"], "alpha");
}

/// The example pack in `examples/` loads from its files: a planner, a writer
/// with a skill, a checker, a criterion whose tool is a script in that skill,
/// and default limits.
#[test]
fn the_example_notes_pack_loads() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/notes.json");
    let config = Config::load(&cfg).unwrap();
    let notes = &config.packs["notes"];
    assert_eq!(notes.roles.len(), 3);
    assert!(notes.final_review);
    assert!(notes.roles.iter().any(|r| r.plans));
    assert!(!notes.roles[1].instructions.is_empty());
    let k = Kernel::open(&dir.path().join("data"), config, options()).unwrap();
    assert!(k.state().tools.contains_key("note-style.length"));
    assert!(k.state().skills.contains_key("note-style"));
    assert_eq!(
        k.state()
            .policy_value("notes", "cumulative.workspace.write"),
        Some(json!(20000))
    );
}

// ---------------------------------------------------------------------------
// A failed task does not fail the goal: the human decides (B-63).
// ---------------------------------------------------------------------------

/// A plan whose `intro` task always fails (its writer never hands in valid
/// output, unless the human's note on a retry says how), while `body`
/// succeeds; `book` comes after both. Runs until the kernel asks the human.
fn plan_with_a_failing_task(dir: &Path) -> (Kernel, GoalId, Event) {
    let plan = json!({ "items": [
        { "id": "intro", "role": "writer", "brief": "Write the intro" },
        { "id": "body", "role": "writer", "brief": "Write the body" },
        { "id": "book", "role": "integrator", "brief": "Bind the book", "after": ["intro", "body"] }
    ]});
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "m", "instructions": PLAN },
        { "name": "writer", "model": "m", "instructions": WRITER,
          "output_schema": { "type": "object", "required": ["summary"] } },
        { "name": "integrator", "model": "m", "instructions": INTEGRATOR,
          "output_schema": { "type": "object", "required": ["summary"] } }
    ]);
    let m = json!([
        { "when_contains": PLAN, "text": work(plan) },
        { "when_contains": INTEGRATOR, "text": work(json!({ "summary": "bound" })) },
        { "when_contains": "use the short form", "text": work(json!({ "summary": "intro, short" })) },
        { "when_contains": task_needle("Write the intro"), "text": "this is not json" },
        { "when_contains": task_needle("Write the body"), "text": work(json!({ "summary": "body" })) }
    ]);
    let mut k = open_json(
        &dir.join("data"),
        config(
            roles,
            json!({ "m": scripted_binding("scripted-m", m) }),
            json!({}),
        ),
    );
    let goal = k.submit_goal("Make a book").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let asked = ev
        .iter()
        .find(|e| e.event_type == "escalation.raised")
        .expect("the human is asked")
        .clone();
    (k, goal, asked)
}

fn answer(k: &mut Kernel, escalation: &Event, answer: &str, note: Option<&str>) {
    ok(k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.to_string(),
        answer: answer.into(),
        note: note.map(str::to_owned),
    }));
    k.run_until_idle().unwrap();
}

#[test]
fn a_failed_task_leaves_the_goal_open_and_asks_the_human() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, asked) = plan_with_a_failing_task(dir.path());
    let ev = goal_events(&k, goal);
    // The task failed; the goal did not, and the other task completed.
    let failed = first(&ev, "task.failed");
    assert!(
        failed.payload["reason"]
            .as_str()
            .unwrap()
            .contains("rejected 3 times")
    );
    assert_eq!(count(&ev, "goal.failed"), 0);
    assert!(!status(&k, goal).is_final());
    assert_eq!(count(&ev, "task.completed"), 1);
    // `book` waits for `intro`, so it was not started.
    assert!(
        !ev.iter()
            .any(|e| e.event_type == "task.assigned" && e.payload["item"] == "book")
    );
    // The question names the task, why, and what waits for it.
    assert_eq!(asked.caused_by, Some(failed.id));
    let q = asked.payload["question"].as_str().unwrap();
    assert!(
        q.contains("`intro`") && q.contains("Waiting for it: `book`"),
        "{q}"
    );
    // The failure's reason quotes the role's rejections: it is quoted apart,
    // and the kernel's question holds none of it (D-96).
    assert!(!q.contains("was rejected"), "{q}");
    assert_eq!(asked.schema_version, 4);
    assert!(
        asked.payload["quoted"][0]
            .as_str()
            .unwrap()
            .contains("was rejected 3 times"),
        "{}",
        asked.payload
    );
    let views = ok(k.handle_human(HumanRequest::Escalations));
    assert_eq!(views[0]["kind"], "task_failed");
    assert!(
        views[0]["quoted"][0]
            .as_str()
            .unwrap()
            .contains("was rejected")
    );
    assert_eq!(views[0]["options"], json!(["retry", "skip", "stop"]));
    let wrong = k.handle_human(HumanRequest::Answer {
        escalation: asked.id.to_string(),
        answer: "approve".into(),
        note: None,
    });
    assert!(matches!(wrong, HumanResponse::Error { .. }));

    // Stop: the goal fails, saying what is missing for it to succeed.
    answer(&mut k, &asked, "stop", None);
    let ev = goal_events(&k, goal);
    let reason = first(&ev, "goal.failed").payload["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("Failed: `intro` (writer): role `writer` was rejected 3 times"),
        "{reason}"
    );
    assert!(
        reason.contains("Not started: `book` (integrator)"),
        "{reason}"
    );
    assert!(reason.contains("Completed: `body` (writer)"), "{reason}");
    // Nothing runs after a stop: a task begun and not finished is
    // unfinished, not "still running" (B-85).
    assert!(reason.contains("Unfinished: none"), "{reason}");
}

#[test]
fn a_skipped_task_lets_the_tasks_after_it_run() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, asked) = plan_with_a_failing_task(dir.path());
    answer(
        &mut k,
        &asked,
        "skip",
        Some("the book works without an intro"),
    );
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let ev = goal_events(&k, goal);
    let skipped = ev
        .iter()
        .find(|e| e.event_type == "task.completed" && e.payload["skipped"] == true)
        .unwrap();
    assert!(
        skipped.payload["summary"]
            .as_str()
            .unwrap()
            .contains("works without an intro")
    );
}

#[test]
fn a_retried_task_gets_the_humans_note_and_can_succeed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, asked) = plan_with_a_failing_task(dir.path());
    answer(&mut k, &asked, "retry", Some("use the short form"));
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "task.completed"), 3);
    assert!(
        ev.iter()
            .any(|e| e.event_type == "work.produced" && e.payload["summary"] == "intro, short")
    );
}

// ---------------------------------------------------------------------------
// A failed task can send an earlier one back (K-4): it is done again with the
// failure's reasons, and everything after it runs again.
// ---------------------------------------------------------------------------

const TRY_FAILS: &str = "dead end in the design";

/// A plan of `design`, then `make`, then `try`, with `notes` beside them.
/// `try` passes its criterion only on what was made from a second design,
/// and the designer makes one only once it is told about the dead end
/// (`fixes`). `route`: the criterion sends its failures to the designer.
fn plan_with_a_late_check(dir: &Path, fixes: bool, route: bool) -> (Kernel, GoalId) {
    let tools = scripted_tools(dir, vec![tool_decl("check.try", 0)]);
    let plan = json!({ "items": [
        { "id": "design", "role": "designer", "brief": "Design it" },
        { "id": "notes", "role": "writer", "brief": "Write notes" },
        { "id": "make", "role": "maker", "brief": "Make it", "after": ["design"] },
        { "id": "try", "role": "trier", "brief": "Try it", "after": ["make"] }
    ]});
    let role = |name: &str, model: &str| {
        json!({ "name": name, "model": model, "instructions": name.to_uppercase(),
                "output_schema": { "type": "object", "required": ["summary"] } })
    };
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "p", "instructions": PLAN },
        role("designer", "d"), role("writer", "w"), role("maker", "mk"), role("trier", "t")
    ]);
    let mut designer = vec![];
    if fixes {
        designer.push(
            json!({ "when_contains": "dead end", "text": work(json!({ "summary": "design v2" })) }),
        );
    }
    designer.push(json!({ "text": work(json!({ "summary": "design v1" })) }));
    let models = json!({
        "p": scripted_binding("scripted-p", json!([{ "text": work(plan) }])),
        "d": scripted_binding("scripted-d", Value::Array(designer)),
        "w": scripted_binding("scripted-w", json!([{ "text": work(json!({ "summary": "notes" })) }])),
        "mk": scripted_binding("scripted-mk", json!([
            { "when_contains": "design v2", "text": work(json!({ "summary": "made from v2" })) },
            { "text": work(json!({ "summary": "made from v1" })) }
        ])),
        "t": scripted_binding("scripted-t", json!([
            { "when_contains": "made from v2",
              "text": work(json!({ "summary": "tried", "passed": true, "reasons": [] })) },
            { "text": work(json!({ "summary": "tried", "passed": false, "reasons": [TRY_FAILS] })) }
        ])),
    });
    let mut criterion = json!({ "name": "try-it", "tool": "check.try" });
    if route {
        criterion["on_fail"] = json!({ "rework": "designer" });
    }
    let mut k = open_json(
        &dir.join("data"),
        config(
            roles,
            models,
            json!({
                "tool_dirs": [tools],
                "tool_settings": { "scripted": { "results_by_argument": { "check.try": "work" } } },
                "criteria": { "trier": [criterion] }
            }),
        ),
    );
    let goal = k.submit_goal("Build the thing").unwrap();
    k.run_until_idle().unwrap();
    (k, goal)
}

fn invoked(events: &[Event], role: &str) -> usize {
    events
        .iter()
        .filter(|e| e.event_type == "role.invoked" && e.payload["role"] == role)
        .count()
}

fn last_raised(k: &Kernel, goal: GoalId) -> Event {
    goal_events(k, goal)
        .into_iter()
        .rev()
        .find(|e| e.event_type == "escalation.raised")
        .expect("the human is asked")
}

#[test]
fn a_reworked_task_reruns_what_comes_after_it_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = plan_with_a_late_check(dir.path(), true, false);
    // `try` fails its check three times; the human rejects the work, so the
    // task fails and the human is asked what to do about it.
    let review = last_raised(&k, goal);
    assert_eq!(review.payload["options"], json!(["approve", "reject"]));
    answer(&mut k, &review, "reject", None);
    let asked = last_raised(&k, goal);
    assert_eq!(
        asked.payload["options"],
        json!(["retry", "skip", "stop", "rework design", "rework make"]),
        "the items `try` depends on, not `notes`"
    );
    answer(
        &mut k,
        &asked,
        "rework design",
        Some("the corridor is a dead end"),
    );

    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let ev = goal_events(&k, goal);
    let reopened = first(&ev, "task.reopened");
    let answered = ev
        .iter()
        .rev()
        .find(|e| e.event_type == "escalation.answered")
        .unwrap();
    assert_eq!(reopened.caused_by, Some(answered.id));
    assert_eq!(reopened.payload["item"], "design");
    assert_eq!(reopened.payload["from"], "try");
    assert_eq!(reopened.payload["by"], "human");
    assert_eq!(reopened.payload["reopens"], json!(["make", "try"]));
    // Each task after `design` ran again on the new work; `notes` did not.
    assert_eq!(invoked(&ev, "designer"), 2);
    assert_eq!(invoked(&ev, "maker"), 2);
    assert_eq!(invoked(&ev, "writer"), 1);
    assert!(
        ev.iter()
            .any(|e| e.event_type == "work.produced" && e.payload["summary"] == "made from v2")
    );
    // Three failed tries, then one that passed.
    assert_eq!(invoked(&ev, "trier"), 4);
}

#[test]
fn the_reworked_role_sees_the_reasons_and_its_earlier_work() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = plan_with_a_late_check(dir.path(), true, false);
    let review = last_raised(&k, goal);
    answer(&mut k, &review, "reject", None);
    let asked = last_raised(&k, goal);
    answer(
        &mut k,
        &asked,
        "rework design",
        Some("the corridor is a dead end"),
    );
    let ev = goal_events(&k, goal);
    let reasons = first(&ev, "task.reopened").payload["reasons"].clone();
    let reasons: Vec<&str> = reasons
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert_eq!(reasons[0], TRY_FAILS, "{reasons:?}");
    assert!(reasons[1].starts_with("`try` failed: "), "{reasons:?}");
    assert_eq!(reasons[2], "The human's note: the corridor is a dead end");

    // The designer's second call: the reasons as its trigger, and its first
    // design in its history.
    let designer_calls: Vec<String> = ev
        .iter()
        .filter(|e| e.event_type == "model.called")
        .map(|e| request_of(&k, e))
        .filter(|r| r.contains("DESIGNER"))
        .collect();
    assert_eq!(designer_calls.len(), 2);
    let second = &designer_calls[1];
    assert!(second.contains("`task.reopened` event"), "{second}");
    assert!(second.contains(TRY_FAILS) && second.contains("the corridor is a dead end"));
    assert!(second.contains("design v1"), "its earlier work: {second}");
}

#[test]
fn a_pack_route_sends_the_failure_back_without_asking() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal) = plan_with_a_late_check(dir.path(), true, true);
    assert!(matches!(status(&k, goal), GoalStatus::Completed { .. }));
    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "escalation.raised"), 0);
    assert_eq!(count(&ev, "check.failed"), 1);
    let reopened = first(&ev, "task.reopened");
    assert_eq!(reopened.payload["by"], "pack");
    assert_eq!(reopened.payload["item"], "design");
    assert_eq!(reopened.payload["reasons"], json!([TRY_FAILS]));
    assert_eq!(
        reopened.caused_by,
        Some(first(&ev, "check.failed").id),
        "sent back by the failed check, not by `try` doing it again"
    );
    assert_eq!(invoked(&ev, "trier"), 2);
    assert_eq!(invoked(&ev, "writer"), 1);
}

#[test]
fn a_pack_route_stops_at_the_failed_check_limit_and_asks_the_human() {
    let dir = tempfile::tempdir().unwrap();
    // The designer never fixes it: the loop must end.
    let (k, goal) = plan_with_a_late_check(dir.path(), false, true);
    let ev = goal_events(&k, goal);
    assert_eq!(count(&ev, "check.failed"), 3);
    assert_eq!(count(&ev, "task.reopened"), 2);
    assert_eq!(invoked(&ev, "designer"), 3);
    let asked = last_raised(&k, goal);
    assert_eq!(asked.payload["options"], json!(["approve", "reject"]));
    assert!(!status(&k, goal).is_final());
}

#[test]
fn a_task_is_not_sent_back_while_another_after_it_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({ "items": [
        { "id": "design", "role": "designer", "brief": "Design it" },
        { "id": "left", "role": "writer", "brief": "Left side", "after": ["design"] },
        { "id": "right", "role": "writer", "brief": "Right side", "after": ["design"] }
    ]});
    let roles = json!([
        { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
          "model": "p", "instructions": PLAN },
        { "name": "designer", "model": "d", "instructions": "DESIGNER",
          "output_schema": { "type": "object" } },
        { "name": "writer", "model": "w", "instructions": WRITER,
          "output_schema": { "type": "object", "required": ["summary"] } }
    ]);
    let models = json!({
        "p": scripted_binding("scripted-p", json!([{ "text": work(plan) }])),
        "d": scripted_binding("scripted-d", json!([{ "text": work(json!({ "summary": "d" })) }])),
        // Both sides fail: their writer never hands in valid output.
        "w": scripted_binding("scripted-w", json!([{ "text": "this is not json" }])),
    });
    let mut k = open_json(&dir.path().join("data"), config(roles, models, json!({})));
    let goal = k.submit_goal("Build both sides").unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(&k, goal);
    let questions: Vec<Event> = ev
        .iter()
        .filter(|e| e.event_type == "escalation.raised")
        .cloned()
        .collect();
    assert_eq!(questions.len(), 2);
    let item_of = |q: &Event| {
        let failed = ev.iter().find(|e| Some(e.id) == q.caused_by).unwrap();
        k.state().tasks[&failed.goal.unwrap().task_id.unwrap()]
            .item
            .clone()
    };
    let (left, right) = if item_of(&questions[0]) == "left" {
        (questions[0].clone(), questions[1].clone())
    } else {
        (questions[1].clone(), questions[0].clone())
    };
    // `right` waits for an answer too: `design` cannot change under it.
    let refused = k.handle_human(HumanRequest::Answer {
        escalation: left.id.to_string(),
        answer: "rework design".into(),
        note: None,
    });
    let HumanResponse::Error { message, .. } = refused else {
        panic!("not refused: {refused:?}");
    };
    assert!(message.contains("`right`"), "{message}");
    assert_eq!(count(&goal_events(&k, goal), "task.reopened"), 0);
    // Once `right` is settled, `design` can be sent back, and both sides
    // run again after it.
    answer(&mut k, &right, "skip", None);
    answer(&mut k, &left, "rework design", None);
    let ev = goal_events(&k, goal);
    let reopened = first(&ev, "task.reopened");
    assert_eq!(reopened.payload["reopens"], json!(["left", "right"]));
    assert_eq!(invoked(&ev, "designer"), 2);
}
