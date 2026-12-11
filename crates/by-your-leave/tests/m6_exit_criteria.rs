//! M6 exit criteria (`docs/ROADMAP.md`): several packs on one kernel at once,
//! one tool registry shared under per-pack grants, hooks scoped to a pack, a
//! pack replaced or removed while another keeps running, and a pack that may
//! only make policy stricter for itself. The second real pack is built in
//! The private distribution (D-45); these tests use small packs written here. They run the
//! real binaries, with scripted models and tools. Windows only until the
//! Linux sandbox exists (D-26).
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

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn act(tool: &str, arguments: Value) -> String {
    json!({ "action": { "tool": tool, "arguments": arguments } }).to_string()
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
        other => panic!("request was not refused: {other:?}"),
    }
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    k.log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn count(events: &[Event], event_type: &str) -> usize {
    events.iter().filter(|e| e.event_type == event_type).count()
}

fn status(k: &Kernel, goal: GoalId) -> GoalStatus {
    k.state().goals[&goal].status.clone()
}

fn summary(k: &Kernel, goal: GoalId) -> Value {
    k.goal_result(goal).unwrap().unwrap().1.unwrap()["summary"].clone()
}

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

/// Declare scripted tools in `<root>/tools/scripted`.
fn scripted_tools(root: &Path, tools: Vec<Value>) {
    write_file(
        &root.join("tools").join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"), "tools": tools
        })
        .to_string(),
    );
}

/// A role woken by every goal of its pack; `marker` is its instructions, so
/// scripted rules can tell the packs apart.
fn role(name: &str, marker: &str, extra: Value) -> Value {
    let mut r = json!({
        "name": name, "subscribes": ["goal.submitted"], "model": "m", "instructions": marker,
        "output_schema": { "type": "object", "required": ["summary"] }
    });
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

/// Write the pack folder `<root>/packs/<name>`, with `extra` merged into its
/// `pack.json`.
fn write_pack(root: &Path, name: &str, version: &str, roles: Value, extra: Value) {
    let mut pack = json!({
        "format": 1, "name": name, "version": version,
        "description": format!("The {name} test pack."),
        "roles": roles
    });
    for (k, v) in extra.as_object().unwrap() {
        pack[k] = v.clone();
    }
    write_file(
        &root.join("packs").join(name).join("pack.json"),
        &pack.to_string(),
    );
}

/// Write `<root>/byleave.json` naming `packs`, with one scripted model `m`
/// following `rules`, the scripted tools, and `extra` merged in.
fn write_config(root: &Path, packs: &[&str], rules: Value, extra: Value) -> PathBuf {
    let mut cfg = json!({
        "packs": packs,
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": scripted_binding("scripted-m", rules) }
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    // A tool declaration needs at least one tool.
    if !root.join("tools").exists() {
        scripted_tools(root, vec![tool_decl("t.none", 0)]);
    }
    path
}

fn open(root: &Path, cfg: &Path) -> Kernel {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

fn submit(k: &mut Kernel, pack: &str, description: &str) -> GoalId {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: Some(pack.into()),
    }));
    r["goal"].as_str().unwrap().parse().unwrap()
}

const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";

/// Two packs, each with a role called `writer`.
fn two_packs(root: &Path, rules: Value) -> PathBuf {
    write_pack(
        root,
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({}))]),
        json!({}),
    );
    write_pack(
        root,
        "errands",
        "1.0.0",
        json!([role("writer", ERRANDS, json!({}))]),
        json!({}),
    );
    write_config(root, &["notes", "errands"], rules, json!({}))
}

fn by_pack_rules() -> Value {
    json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) }
    ])
}

// ---------------------------------------------------------------------------
// 1. Both packs run on the same kernel at once, with no kernel code that
//    names either. [FR-DSP-4, FR-PACK-3, NFR-EXT-1]
//    (No kernel code names a pack: `invariants.rs`, invariant 12.)
// ---------------------------------------------------------------------------

#[test]
fn both_packs_run_on_one_kernel_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = two_packs(dir.path(), by_pack_rules());
    let mut k = open(dir.path(), &cfg);

    let all = k.log().read_all().unwrap();
    let loaded: Vec<&str> = all
        .iter()
        .filter(|e| e.event_type == "pack.loaded")
        .map(|e| e.payload["name"].as_str().unwrap())
        .collect();
    assert_eq!(loaded.len(), 2, "{loaded:?}");
    assert!(loaded.contains(&"notes") && loaded.contains(&"errands"));

    let note = submit(&mut k, "notes", "Note the meeting");
    let list = submit(&mut k, "errands", "List the shopping");
    k.run_until_idle().unwrap();

    assert_eq!(summary(&k, note), "a note");
    assert_eq!(summary(&k, list), "a list");
    for (goal, pack) in [(note, "notes"), (list, "errands")] {
        let ev = goal_events(&k, goal);
        // FR-PACK-3: every event of the goal carries its pack's name.
        assert!(
            ev.iter().all(|e| e.scope.as_str() == pack),
            "an event of the {pack} goal is in another scope"
        );
        // FR-DSP-4: only the goal's own pack's role woke, once.
        assert_eq!(count(&ev, "role.invoked"), 1, "{pack}");
    }
}

#[test]
fn a_goal_names_its_pack_when_more_than_one_is_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = two_packs(dir.path(), by_pack_rules());
    let mut k = open(dir.path(), &cfg);
    let goal = |pack: Option<&str>| HumanRequest::SubmitGoal {
        description: "Something".into(),
        project: None,
        simulate: false,
        pack: pack.map(str::to_owned),
    };
    let e = refused(k.handle_human(goal(None)));
    assert!(e.contains("name the pack"), "{e}");
    let e = refused(k.handle_human(goal(Some("nobody"))));
    assert!(e.contains("no pack `nobody`"), "{e}");
    assert!(k.state().goals.is_empty());

    // With one pack loaded, a goal goes to it unnamed, as before M6.
    let one = tempfile::tempdir().unwrap();
    write_pack(
        one.path(),
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({}))]),
        json!({}),
    );
    let cfg = write_config(one.path(), &["notes"], by_pack_rules(), json!({}));
    let mut k = open(one.path(), &cfg);
    let r = ok(k.handle_human(goal(None)));
    let g: GoalId = r["goal"].as_str().unwrap().parse().unwrap();
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, g), "a note");
}

#[test]
fn the_single_pack_field_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    write_pack(
        dir.path(),
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({}))]),
        json!({}),
    );
    let path = write_config(dir.path(), &[], by_pack_rules(), json!({}));
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    cfg.as_object_mut().unwrap().remove("packs");
    cfg["pack"] = json!("notes");
    write_file(&path, &cfg.to_string());
    let config = Config::load(&path).unwrap();
    assert_eq!(config.packs.keys().collect::<Vec<_>>(), ["notes"]);
}

// ---------------------------------------------------------------------------
// 2. One tool adapter serves both packs under different grants. [FR-TOOL-1]
// 3. A role cannot use a tool its own pack did not grant, even if another
//    pack did. [FR-PACK-3]
// ---------------------------------------------------------------------------

/// Notes may read and write; errands may only read. Both through the one
/// scripted adapter.
fn shared_tool(root: &Path, rules: Value) -> PathBuf {
    scripted_tools(root, vec![tool_decl("t.read", 0), tool_decl("t.write", 1)]);
    write_pack(
        root,
        "notes",
        "1.0.0",
        json!([role(
            "writer",
            NOTES,
            json!({ "tools": ["t.read", "t.write"] })
        )]),
        json!({}),
    );
    write_pack(
        root,
        "errands",
        "1.0.0",
        json!([role("writer", ERRANDS, json!({ "tools": ["t.read"] }))]),
        json!({}),
    );
    write_config(root, &["notes", "errands"], rules, json!({}))
}

#[test]
fn one_tool_adapter_serves_both_packs_under_different_grants() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "done" })) },
        { "when_contains": NOTES, "text": act("t.write", json!({ "work": "x" })) },
        { "when_contains": ERRANDS, "text": act("t.read", json!({ "work": "y" })) }
    ]);
    let cfg = shared_tool(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let all = k.log().read_all().unwrap();
    assert_eq!(
        all.iter()
            .filter(|e| e.event_type == "tool.registered" && e.payload["name"] == "t.read")
            .count(),
        1,
        "the tool is installed once, for every pack"
    );
    let note = submit(&mut k, "notes", "Write");
    let list = submit(&mut k, "errands", "Read");
    k.run_until_idle().unwrap();
    for (goal, tool) in [(note, "t.write"), (list, "t.read")] {
        let ev = goal_events(&k, goal);
        let proposed = ev
            .iter()
            .find(|e| e.event_type == "action.proposed")
            .unwrap();
        assert_eq!(proposed.payload["tool"], tool);
        assert_eq!(count(&ev, "action.executed"), 1, "{tool}");
        assert_eq!(summary(&k, goal), "done");
    }
}

#[test]
fn a_role_cannot_use_a_tool_its_own_pack_did_not_grant() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "Outcome: rejected", "text": work(json!({ "summary": "refused" })) },
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "done" })) },
        // Both packs' roles are called `writer`; only notes grants t.write.
        // To the other's, no model held to its schema could ask (#56).
        { "text": act("t.write", json!({ "work": "x" })), "off_schema": true }
    ]);
    let cfg = shared_tool(dir.path(), rules);
    let mut k = open(dir.path(), &cfg);
    let note = submit(&mut k, "notes", "Write");
    let list = submit(&mut k, "errands", "Write too");
    k.run_until_idle().unwrap();

    assert_eq!(count(&goal_events(&k, note), "action.executed"), 1);
    let ev = goal_events(&k, list);
    assert_eq!(count(&ev, "action.executed"), 0);
    let rejected = ev
        .iter()
        .find(|e| e.event_type == "action.rejected")
        .unwrap();
    assert!(
        rejected.payload["reason"]
            .as_str()
            .unwrap()
            .contains("not granted"),
        "{}",
        rejected.payload
    );
    assert_eq!(summary(&k, list), "refused");
}

// ---------------------------------------------------------------------------
// 4. A pack that tries to lower a tool's class fails to load. [FR-POL-6]
// ---------------------------------------------------------------------------

#[test]
fn a_pack_that_lowers_a_tools_class_fails_to_load() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = shared_tool(dir.path(), by_pack_rules());
    write_pack(
        dir.path(),
        "errands",
        "1.0.1",
        json!([role("writer", ERRANDS, json!({ "tools": ["t.read"] }))]),
        json!({ "tool_classes": { "t.write": 0 } }),
    );
    let config = Config::load(&cfg).unwrap();
    let err = match Kernel::open(&dir.path().join("data"), config, options()) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a pack lowered a tool's class and still loaded"),
    };
    assert!(err.contains("lower"), "{err}");
    assert!(err.contains("errands") && err.contains("t.write"), "{err}");
}

#[test]
fn a_pack_may_raise_a_tools_class_for_itself_only() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "done" })) },
        { "text": act("t.read", json!({ "work": "x" })) }
    ]);
    let cfg = shared_tool(dir.path(), rules);
    // Errands raises the read to class 2: it waits for the human there only.
    write_pack(
        dir.path(),
        "errands",
        "1.0.1",
        json!([role("writer", ERRANDS, json!({ "tools": ["t.read"] }))]),
        json!({ "tool_classes": { "t.read": 2 } }),
    );
    let mut k = open(dir.path(), &cfg);
    let note = submit(&mut k, "notes", "Read");
    let list = submit(&mut k, "errands", "Read");
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, note);
    assert_eq!(count(&ev, "action.executed"), 1);
    let ev = goal_events(&k, list);
    assert_eq!(count(&ev, "action.executed"), 0);
    assert_eq!(count(&ev, "action.escalated"), 1);
    let classified = ev
        .iter()
        .find(|e| e.event_type == "action.classified")
        .unwrap();
    assert_eq!(classified.payload["class"], 2);
    assert!(
        classified.payload["basis"]
            .as_str()
            .unwrap()
            .contains("errands"),
        "{}",
        classified.payload
    );
}

// ---------------------------------------------------------------------------
// 5. A pack can be replaced while the other keeps running. [FR-PACK-2]
// ---------------------------------------------------------------------------

#[test]
fn a_pack_can_be_replaced_while_the_other_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "written" })) },
        { "when_contains": NOTES, "text": act("t.write", json!({ "work": "x" })) },
        { "when_contains": "ERRANDS-V2", "text": work(json!({ "summary": "list v2" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "list v1" })) }
    ]);
    // Notes' write is class 2 here: its goal waits for the human meanwhile.
    scripted_tools(dir.path(), vec![tool_decl("t.write", 2)]);
    write_pack(
        dir.path(),
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({ "tools": ["t.write"] }))]),
        json!({}),
    );
    write_pack(
        dir.path(),
        "errands",
        "1.0.0",
        json!([role("writer", ERRANDS, json!({}))]),
        json!({}),
    );
    let cfg = write_config(dir.path(), &["notes", "errands"], rules, json!({}));
    let mut k = open(dir.path(), &cfg);

    let note = submit(&mut k, "notes", "Write");
    let first = submit(&mut k, "errands", "List");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, first), "list v1");
    let escalated = goal_events(&k, note)
        .into_iter()
        .find(|e| e.event_type == "action.escalated")
        .expect("the notes goal waits for the human");

    // A new version of errands, loaded into the running kernel.
    write_pack(
        dir.path(),
        "errands",
        "2.0.0",
        json!([role("writer", "ERRANDS-V2", json!({}))]),
        json!({}),
    );
    let r = ok(k.handle_human(HumanRequest::LoadPack {
        name: "errands".into(),
    }));
    assert!(r["version"].as_str().unwrap().starts_with("2.0.0+"), "{r}");
    let loaded: Vec<Event> = k
        .log()
        .read_all()
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "pack.loaded" && e.payload["name"] == "errands")
        .collect();
    assert_eq!(loaded.len(), 2);

    // The notes goal carries on where it was.
    ok(k.handle_human(HumanRequest::Answer {
        escalation: escalated.id.to_string(),
        answer: "approve".into(),
        note: None,
    }));
    let second = submit(&mut k, "errands", "List again");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, note), "written");
    assert_eq!(summary(&k, second), "list v2");

    // A pack with an open goal is not removed; one with none is, and takes
    // no more goals. The other keeps running.
    let open_note = submit(&mut k, "notes", "Write more");
    k.run_until_idle().unwrap();
    let e = refused(k.handle_human(HumanRequest::RemovePack {
        name: "notes".into(),
    }));
    assert!(e.contains("open"), "{e}");
    ok(k.handle_human(HumanRequest::RemovePack {
        name: "errands".into(),
    }));
    let all = k.log().read_all().unwrap();
    assert_eq!(count(&all, "pack.removed"), 1);
    let e = refused(k.handle_human(HumanRequest::SubmitGoal {
        description: "List".into(),
        project: None,
        simulate: false,
        pack: Some("errands".into()),
    }));
    assert!(e.contains("no pack `errands`"), "{e}");
    let escalated = goal_events(&k, open_note)
        .into_iter()
        .find(|e| e.event_type == "action.escalated")
        .unwrap();
    ok(k.handle_human(HumanRequest::Answer {
        escalation: escalated.id.to_string(),
        answer: "approve".into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, open_note), "written");
}

#[test]
fn a_replaced_pack_is_checked_as_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = two_packs(dir.path(), by_pack_rules());
    let mut k = open(dir.path(), &cfg);
    write_pack(
        dir.path(),
        "errands",
        "2.0.0",
        json!([role("writer", ERRANDS, json!({ "tools": ["t.nothing"] }))]),
        json!({}),
    );
    let e = refused(k.handle_human(HumanRequest::LoadPack {
        name: "errands".into(),
    }));
    assert!(e.contains("t.nothing"), "{e}");
    // The old version keeps running.
    let list = submit(&mut k, "errands", "List");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, list), "a list");
}

#[test]
fn a_pack_left_out_of_the_configuration_is_logged_as_removed() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = two_packs(dir.path(), by_pack_rules());
    drop(open(dir.path(), &cfg));
    let cfg = write_config(dir.path(), &["notes"], by_pack_rules(), json!({}));
    let k = open(dir.path(), &cfg);
    let all = k.log().read_all().unwrap();
    let removed: Vec<&Event> = all
        .iter()
        .filter(|e| e.event_type == "pack.removed")
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].payload["name"], "errands");
    assert!(!k.state().packs.contains_key("errands"));
}

// ---------------------------------------------------------------------------
// 6. A new tool, skill and model adapter can each be added without touching
//    the kernel. [NFR-EXT-1] (Tools and skills also: M5's
//    `adding_a_tool_or_a_skill_to_a_pack_requires_no_kernel_change`.)
// ---------------------------------------------------------------------------

#[test]
fn a_new_tool_skill_and_model_adapter_need_no_kernel_change() {
    let dir = tempfile::tempdir().unwrap();
    let rules = by_pack_rules();
    write_pack(
        dir.path(),
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({}))]),
        json!({}),
    );
    let cfg = write_config(dir.path(), &["notes"], rules.clone(), json!({}));
    let data = dir.path().join("data");
    let mut k = open(dir.path(), &cfg);
    let before = submit(&mut k, "notes", "Note");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, before), "a note");
    drop(k);

    // Files only: a model adapter under a new name, a tool, a skill, and a
    // second pack whose role uses all three.
    let adapter = dir.path().join("adapters").join("other-model.exe");
    std::fs::create_dir_all(adapter.parent().unwrap()).unwrap();
    std::fs::copy(bin("byleave-model-scripted"), &adapter).unwrap();
    scripted_tools(dir.path(), vec![tool_decl("t.new", 0)]);
    write_file(
        &dir.path().join("skills").join("lists").join("SKILL.md"),
        "---\nname: lists\ndescription: How to write a list.\n---\nLISTS-BODY: one line per stop.\n",
    );
    let other_rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "with all three" })) },
        { "when_contains": "LISTS-BODY", "text": act("t.new", json!({ "work": "z" })) },
        { "text": json!({ "skill": "lists" }).to_string() }
    ]);
    write_pack(
        dir.path(),
        "errands",
        "1.0.0",
        json!([{
            "name": "lister", "subscribes": ["goal.submitted"], "model": "other",
            "instructions": ERRANDS, "output_schema": { "type": "object" },
            "tools": ["t.new"], "skills": ["lists"]
        }]),
        json!({}),
    );
    let cfg = write_config(
        dir.path(),
        &["notes", "errands"],
        rules,
        json!({
            "skill_dirs": ["skills"],
            "adapters": {
                "scripted": { "command": bin("byleave-model-scripted") },
                "other": { "command": adapter }
            },
            "models": {
                "m": scripted_binding("scripted-m", by_pack_rules()),
                "other": {
                    "adapter": "other",
                    "settings": { "model": "other-m", "rules": other_rules },
                    "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
                }
            }
        }),
    );
    let mut k = Kernel::open(&data, Config::load(&cfg).unwrap(), options()).unwrap();
    let list = submit(&mut k, "errands", "List");
    let note = submit(&mut k, "notes", "Note");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, list), "with all three");
    assert_eq!(summary(&k, note), "a note");
    let ev = goal_events(&k, list);
    assert_eq!(count(&ev, "skill.loaded"), 1);
    let call = ev.iter().find(|e| e.event_type == "model.called").unwrap();
    let request = k
        .log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(request["adapter"], "other");
}

// ---------------------------------------------------------------------------
// Policy and limits per pack. [FR-POL-6, D-45]
// ---------------------------------------------------------------------------

#[test]
fn the_human_sets_policy_for_one_pack() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = two_packs(dir.path(), by_pack_rules());
    let mut k = open(dir.path(), &cfg);
    let set = |pack: Option<&str>| HumanRequest::SetPolicy {
        key: "threshold".into(),
        value: json!(1),
        pack: pack.map(str::to_owned),
        global: false,
    };
    let e = refused(k.handle_human(set(None)));
    assert!(e.contains("name the pack"), "{e}");
    ok(k.handle_human(set(Some("errands"))));
    assert_eq!(k.state().threshold("errands"), 1);
    assert_eq!(k.state().threshold("notes"), 2);
    let all = k.log().read_all().unwrap();
    let changed = all
        .iter()
        .find(|e| e.event_type == "policy.changed")
        .unwrap();
    assert_eq!(changed.scope.as_str(), "errands");

    let packs = ok(k.handle_human(HumanRequest::Packs));
    let names: Vec<&str> = packs
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["errands", "notes"]);
    assert_eq!(packs[0]["policy"]["threshold"], 1);
}

#[test]
fn a_pack_may_only_tighten_the_installations_caps() {
    let dir = tempfile::tempdir().unwrap();
    scripted_tools(dir.path(), vec![tool_decl("t.read", 0)]);
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "done" })) },
        { "when_contains": ERRANDS, "text": act("t.read", json!({ "work": "x" })) },
        { "when_contains": NOTES, "text": act("t.read", json!({ "work": "x" })) }
    ]);
    let writer = |marker: &str| json!([role("writer", marker, json!({ "tools": ["t.read"] }))]);
    write_pack(dir.path(), "notes", "1.0.0", writer(NOTES), json!({}));
    // Errands allows one invocation per goal: acting and then handing in
    // takes two.
    write_pack(
        dir.path(),
        "errands",
        "1.0.0",
        writer(ERRANDS),
        json!({ "max_invocations_per_goal": 1, "deadlines": { "invocation_s": 60 } }),
    );
    let cfg = write_config(dir.path(), &["notes", "errands"], rules.clone(), json!({}));
    let mut k = open(dir.path(), &cfg);
    assert_eq!(k.config().packs["errands"].max_invocations_per_goal, 1);
    assert_eq!(k.config().packs["errands"].deadlines.invocation_s, 60);
    assert_eq!(k.config().packs["notes"].max_invocations_per_goal, 16);
    let note = submit(&mut k, "notes", "Read");
    let list = submit(&mut k, "errands", "Read");
    k.run_until_idle().unwrap();
    assert_eq!(summary(&k, note), "done");
    match status(&k, list) {
        GoalStatus::Failed { reason } => assert!(reason.contains("1 role invocations"), "{reason}"),
        other => panic!("{other:?}"),
    }
    drop(k);

    // Above the installation's cap, the pack does not load.
    write_pack(
        dir.path(),
        "errands",
        "1.0.1",
        writer(ERRANDS),
        json!({ "max_invocations_per_goal": 100 }),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(err.contains("only tighten"), "{err}");
}

#[test]
fn role_names_need_only_be_unique_within_their_pack() {
    let dir = tempfile::tempdir().unwrap();
    write_pack(
        dir.path(),
        "notes",
        "1.0.0",
        json!([
            role("writer", NOTES, json!({})),
            role("writer", "AGAIN", json!({}))
        ]),
        json!({}),
    );
    write_pack(
        dir.path(),
        "errands",
        "1.0.0",
        json!([role("writer", ERRANDS, json!({}))]),
        json!({}),
    );
    let cfg = write_config(
        dir.path(),
        &["notes", "errands"],
        by_pack_rules(),
        json!({}),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(
        err.contains("notes") && err.contains("defined twice"),
        "{err}"
    );
}

// ---------------------------------------------------------------------------
// The example packs: notes and errands, sharing the workspace tool.
// ---------------------------------------------------------------------------

#[test]
fn the_example_packs_load_together() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/two-packs.json");
    let config = Config::load(&cfg).unwrap();
    assert_eq!(
        config.packs.keys().collect::<Vec<_>>(),
        ["errands", "notes"]
    );
    let tools = |pack: &str| -> Vec<String> {
        config.packs[pack]
            .roles
            .iter()
            .flat_map(|r| r.tools.clone())
            .collect()
    };
    // They share the workspace tool, under different grants.
    assert!(tools("notes").contains(&"workspace.read".to_owned()));
    assert!(tools("errands").contains(&"workspace.write".to_owned()));
    assert!(!tools("errands").contains(&"workspace.read".to_owned()));
    let k = Kernel::open(&dir.path().join("data"), config, options()).unwrap();
    assert!(k.state().packs.contains_key("notes"));
    assert!(k.state().packs.contains_key("errands"));
}

// ---------------------------------------------------------------------------
// Findings from the second real pack (B-80): a grant held only for some
// arguments, and a role told when its invocation started.
// ---------------------------------------------------------------------------

/// The text a role was sent in a `model.called` event.
fn request_text(k: &Kernel, call: &Event) -> String {
    let doc = k
        .log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    doc["request"].to_string()
}

#[test]
fn a_grant_may_hold_only_for_some_arguments() {
    let dir = tempfile::tempdir().unwrap();
    scripted_tools(dir.path(), vec![tool_decl("t.write", 1)]);
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": work(json!({ "summary": "written" })) },
        { "when_contains": "Outcome: rejected", "text": work(json!({ "summary": "refused" })) },
        { "when_contains": "GOAL-IN", "text": act("t.write", json!({ "path": "plans/today.md" })) },
        { "when_contains": "GOAL-OUT", "text": act("t.write", json!({ "path": "tasks.md" })) },
        { "when_contains": "GOAL-UP", "text": act("t.write", json!({ "path": "plans/../tasks.md" })) }
    ]);
    let only_plans = json!({
        "type": "object",
        "properties": { "path": { "type": "string", "pattern": "^plans/[a-z0-9-]+[.]md$" } },
        "required": ["path"]
    });
    write_pack(
        dir.path(),
        "house",
        "1.0.0",
        json!([role(
            "organiser",
            "ORGANISER",
            json!({
                "tools": ["t.write"], "tool_arguments": { "t.write": only_plans }
            })
        )]),
        json!({}),
    );
    let cfg = write_config(dir.path(), &["house"], rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let inside = submit(&mut k, "house", "GOAL-IN");
    let outside = submit(&mut k, "house", "GOAL-OUT");
    let up = submit(&mut k, "house", "GOAL-UP");
    k.run_until_idle().unwrap();

    assert_eq!(summary(&k, inside), "written");
    for goal in [outside, up] {
        let ev = goal_events(&k, goal);
        assert_eq!(count(&ev, "action.executed"), 0);
        let rejected = ev
            .iter()
            .find(|e| e.event_type == "action.rejected")
            .unwrap();
        let reason = rejected.payload["reason"].as_str().unwrap();
        assert!(
            reason.contains("only for arguments its pack allows"),
            "{reason}"
        );
        assert_eq!(summary(&k, goal), "refused");
    }
    // The role is told what its grant covers.
    let call = goal_events(&k, inside)
        .into_iter()
        .find(|e| e.event_type == "model.called")
        .unwrap();
    assert!(request_text(&k, &call).contains("only with arguments that also match"));

    // A condition on a tool the role is not granted is refused at load.
    write_pack(
        dir.path(),
        "house",
        "1.0.1",
        json!([role(
            "organiser",
            "ORGANISER",
            json!({
                "tool_arguments": { "t.write": { "type": "object" } }
            })
        )]),
        json!({}),
    );
    let err = Config::load(&cfg).unwrap_err();
    assert!(err.contains("which it is not granted"), "{err}");
}

#[test]
fn a_role_with_a_clock_is_told_when_its_invocation_started() {
    let dir = tempfile::tempdir().unwrap();
    write_pack(
        dir.path(),
        "house",
        "1.0.0",
        json!([role("organiser", "ORGANISER", json!({ "clock": true }))]),
        json!({}),
    );
    write_pack(
        dir.path(),
        "notes",
        "1.0.0",
        json!([role("writer", NOTES, json!({}))]),
        json!({}),
    );
    let rules = json!([{ "text": work(json!({ "summary": "done" })) }]);
    let cfg = write_config(dir.path(), &["house", "notes"], rules, json!({}));
    let mut k = open(dir.path(), &cfg);
    let house = submit(&mut k, "house", "Plan tomorrow");
    let note = submit(&mut k, "notes", "Note it");
    k.run_until_idle().unwrap();

    let ev = goal_events(&k, house);
    let invoked = ev.iter().find(|e| e.event_type == "role.invoked").unwrap();
    let call = ev.iter().find(|e| e.event_type == "model.called").unwrap();
    let expected = format!(
        "This invocation started at {} (UTC).",
        by_your_leave::kernel::utc_text(invoked.time_ms)
    );
    assert!(request_text(&k, call).contains(&expected), "{expected}");
    // A role that does not ask gets no time (FR-ROLE-2).
    let call = goal_events(&k, note)
        .into_iter()
        .find(|e| e.event_type == "model.called")
        .unwrap();
    assert!(!request_text(&k, &call).contains("This invocation started"));
}
