//! K-15 (D-114, issue #100): a sandboxed adapter's image per project.
//! `tool_sandbox.<adapter>.projects` names an image for each listed project;
//! a call for a listed project runs in it, any other call in the adapter's
//! `image`. A missing per-project image holds only that project's calls.
//!
//! Functional tests written from the brief alone, before the build. A
//! scripted engine stands in for Docker (`byleave-engine-scripted`), as in
//! `p26_tool_sandbox_state`. The goals here name a project while the
//! installation names no projects folder, so a call carries its project and
//! no clone is synced: the engine sees only the probe and the tool's own run,
//! each naming the image it runs in. Windows only until the Linux agent
//! sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test k15_project_images`.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::kernel::{Kernel, KernelError, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, StatusView};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The images of the brief's example: the adapter's default, and one each
/// for `rain` and `ledger`.
const BASE: &str = "byleave-tools:base";
const GODOT: &str = "byleave-tools:godot";
const PYPG: &str = "byleave-tools:py-pg";
const IMAGES: [&str; 3] = [BASE, GODOT, PYPG];

fn bin(name: &str) -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    // Beside the workspace's other programs: `target/tmp`'s sibling for this
    // profile.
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
        // The scripted engine is built only on request.
        cmd.args(["--features", "by-your-leave-tool-scripted/scripted-engine"]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build helpers");
    });
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// A scripted engine of its own in `root/engine`, starting in `state`.
struct Engine {
    dir: PathBuf,
}

impl Engine {
    fn new(root: &Path, state: Value) -> Self {
        let dir = root.join("engine");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(bin("byleave-engine-scripted"), dir.join("docker.exe")).unwrap();
        let e = Engine { dir };
        e.set(state);
        e
    }

    fn program(&self) -> PathBuf {
        self.dir.join("docker.exe")
    }

    fn set(&self, state: Value) {
        std::fs::write(self.dir.join("engine.json"), state.to_string()).unwrap();
    }

    /// The calls made to it so far: each one's arguments.
    fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.join("engine.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn is_probe(call: &[String]) -> bool {
        call[0] == "run" && call.iter().any(|a| a.contains("/sys/class/net"))
    }

    /// The images named by `calls`, in order: each call's one image of
    /// [`IMAGES`].
    fn images_of(calls: impl Iterator<Item = Vec<String>>) -> Vec<String> {
        calls
            .map(|c| {
                let named: Vec<&str> = IMAGES
                    .into_iter()
                    .filter(|i| c.iter().any(|a| a == i))
                    .collect();
                assert_eq!(named.len(), 1, "one image per run: {c:?}");
                named[0].to_owned()
            })
            .collect()
    }

    /// The image each probe ran in, in order.
    fn probe_images(&self) -> Vec<String> {
        Self::images_of(self.calls().into_iter().filter(|c| Self::is_probe(c)))
    }

    /// The image each tool run (any `run` but the probe) ran in, in order.
    fn tool_images(&self) -> Vec<String> {
        Self::images_of(
            self.calls()
                .into_iter()
                .filter(|c| c[0] == "run" && !Self::is_probe(c)),
        )
    }

    /// Whether the kernel ever asked the engine to fetch or build an image.
    fn fetched(&self) -> bool {
        self.calls().iter().any(|c| {
            matches!(
                c[0].as_str(),
                "pull" | "build" | "buildx" | "load" | "import"
            ) || (c[0] == "image" && c.get(1).is_some_and(|s| s != "inspect"))
        })
    }
}

fn up() -> Value {
    json!({ "up": true, "id": "E1", "version": "29.1.2", "kernel": "6.6" })
}

fn up_missing(images: &[&str]) -> Value {
    let mut s = up();
    s["missing"] = json!(images);
    s
}

fn options(engine: &Engine) -> KernelOptions {
    KernelOptions {
        agent_exe: bin("byleave-agent"),
        adapter_dir: bin("byleave-agent").parent().unwrap().to_owned(),
        crash: None,
        insecure_test_grants: vec![],
        insecure_tool_args: vec![],
        container_engine: Some(engine.program()),
    }
}

fn tool_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/container/tool")
}

/// The brief's example: `rain` and `ledger` each with an image of its own.
fn rain_ledger() -> Value {
    json!({ "rain": GODOT, "ledger": PYPG })
}

/// One role that proposes `tool` once per goal (class 1, so policy approves
/// it), then finishes on any outcome; `None`: the role is granted no tool.
/// The sandboxed adapter `boxed` runs in `BASE`, with `projects` if given.
fn config_with(tool: Option<&str>, projects: Option<Value>) -> Value {
    let done = json!({ "work": { "summary": "done" } }).to_string();
    let first = match tool {
        Some(t) => json!({ "action": { "tool": t, "arguments": { "steps": [] } } }).to_string(),
        None => done.clone(),
    };
    let rules = json!([
        { "when_contains": "Outcome: executed", "text": done },
        { "when_contains": "Outcome: failed", "text": done },
        { "when_contains": "Outcome: rejected", "text": done },
        { "text": first }
    ]);
    let mut sandbox = json!({ "image": BASE });
    if let Some(p) = projects {
        sandbox["projects"] = p;
    }
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "DOER",
                    "tools": match tool { Some(t) => json!([t]), None => json!([]) },
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [tool_dir()],
        "tool_sandbox": { "boxed": sandbox }
    })
}

/// `boxed.run` granted, with `projects`.
fn config(projects: Option<Value>) -> Value {
    config_with(Some("boxed.run"), projects)
}

fn try_open(dir: &Path, cfg: &Value, engine: &Engine) -> Result<Kernel, KernelError> {
    let config = Config::parse(&cfg.to_string()).map_err(KernelError::Config)?;
    Kernel::open(&dir.join("data"), config, options(engine))
}

fn open(dir: &Path, cfg: &Value, engine: &Engine) -> Kernel {
    try_open(dir, cfg, engine).unwrap_or_else(|e| panic!("kernel did not open: {e}"))
}

/// Why the kernel refused to start on `cfg`: the configuration's parse or the
/// kernel's open, whichever refuses it.
fn start_refusal(dir: &Path, cfg: &Value, engine: &Engine) -> String {
    let parsed = match Config::parse(&cfg.to_string()) {
        Ok(c) => c,
        Err(e) => return e,
    };
    match Kernel::open(&dir.join("data"), parsed, options(engine)) {
        Ok(_) => panic!("the kernel started on {cfg}"),
        Err(e) => e.to_string(),
    }
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn status(k: &mut Kernel) -> StatusView {
    serde_json::from_value(ok(k.handle_human(HumanRequest::Status))).unwrap()
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn of_type<'a>(events: &'a [Event], t: &str) -> Vec<&'a Event> {
    events.iter().filter(|e| e.event_type == t).collect()
}

fn first_of<'a>(events: &'a [Event], t: &str) -> &'a Event {
    events
        .iter()
        .find(|e| e.event_type == t)
        .unwrap_or_else(|| panic!("no {t}"))
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

/// Every `tool_sandbox.changed` so far.
fn changes(k: &Kernel) -> Vec<Event> {
    of_type(&events(k), "tool_sandbox.changed")
        .into_iter()
        .cloned()
        .collect()
}

fn run_goal(k: &mut Kernel, project: Option<&str>) -> (GoalId, Vec<Event>) {
    let goal = k.submit("Do the steps", project, false).unwrap();
    k.run_until_idle().unwrap();
    let ev = goal_events(k, goal);
    (goal, ev)
}

/// The sandbox hold a goal is waiting on.
fn hold_of(events: &[Event]) -> &Event {
    let holds: Vec<&Event> = events
        .iter()
        .filter(|e| e.event_type == "escalation.raised" && e.payload.get("sandbox").is_some())
        .collect();
    holds.last().copied().unwrap_or_else(|| {
        let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
        panic!("no sandbox hold in {types:?}")
    })
}

fn sandbox_holds(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|e| e.event_type == "escalation.raised" && e.payload.get("sandbox").is_some())
        .count()
}

fn answer(k: &mut Kernel, hold: &Event, a: &str) {
    ok(k.handle_human(HumanRequest::Answer {
        escalation: hold.id.to_string(),
        answer: a.into(),
        note: None,
    }));
    k.run_until_idle().unwrap();
}

/// A JSON object of one key.
fn one(key: &str, value: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(key.to_owned(), value);
    Value::Object(m)
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

// ---------------------------------------------------------------------------
// Image choice: a listed project's image, else the adapter's `image`.
// ---------------------------------------------------------------------------

/// Done when: "A configuration with `tool_sandbox.<adapter>.projects:
/// { "<project>": "<image>" }` starts, and a sandboxed call for a listed
/// project runs in that project's image."
#[test]
fn a_call_for_a_listed_project_runs_in_that_projects_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
    let (_, ev) = run_goal(&mut k, Some("rain"));
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [GODOT]);
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [GODOT, PYPG]);
}

/// Done when: "A sandboxed call with no project, or for a project not
/// listed, runs in the adapter's `image`, as today."
#[test]
fn a_call_with_no_project_runs_in_the_adapters_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (_, ev) = run_goal(&mut k, None);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [BASE]);
}

/// Done when: "A sandboxed call with no project, or for a project not
/// listed, runs in the adapter's `image`, as today."
#[test]
fn a_call_for_a_project_not_listed_runs_in_the_adapters_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (_, ev) = run_goal(&mut k, Some("harbour"));
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [BASE]);
}

// ---------------------------------------------------------------------------
// The configuration: checked at start.
// ---------------------------------------------------------------------------

/// Done when: "A `projects` key that is not one plain folder name (as
/// `valid_project_name` judges it) ... makes the kernel refuse to start, and
/// the error names the key (`tool_sandbox.<adapter>.projects.<project>`)."
/// Behavior: "A project name with a path separator, `.`/`..`, or anything
/// else `valid_project_name` rejects → start refused, naming the key."
#[test]
fn a_project_key_that_is_not_one_plain_folder_name_refuses_the_start() {
    for bad in ["a/b", "a\\b", ".", "..", "con", "c:x"] {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(dir.path(), up());
        let cfg = config_with(None, Some(one(bad, json!(GODOT))));
        let refusal = start_refusal(dir.path(), &cfg, &engine);
        let key = format!("tool_sandbox.boxed.projects.{bad}");
        assert!(refusal.contains(&key), "{bad:?}: {refusal}");
    }
}

/// Done when: "... or an empty image string, makes the kernel refuse to
/// start, and the error names the key". Behavior: "An image `""` (or only
/// whitespace) [default] → start refused, naming the key."
#[test]
fn an_empty_or_blank_project_image_refuses_the_start() {
    for blank in ["", "   "] {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(dir.path(), up());
        let cfg = config_with(None, Some(json!({ "rain": GODOT, "ledger": blank })));
        let refusal = start_refusal(dir.path(), &cfg, &engine);
        assert!(
            refusal.contains("tool_sandbox.boxed.projects.ledger"),
            "{blank:?}: {refusal}"
        );
    }
}

/// Behavior: "An unknown key inside `tool_sandbox.<adapter>` is still
/// refused (`deny_unknown_fields`)." Met today; kept as a guard that adding
/// `projects` opens no other key.
#[test]
fn an_unknown_key_beside_projects_is_still_refused() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut cfg = config(Some(rain_ledger()));
    cfg["tool_sandbox"]["boxed"]["project"] = json!({ "rain": GODOT });
    start_refusal(dir.path(), &cfg, &engine);
    // Without it, the same configuration starts.
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    open(dir.path(), &config(Some(rain_ledger())), &engine);
}

/// Done when: "A project listed under `projects` with no folder in the
/// projects folder is not an error: the kernel starts and creates no folder
/// for it." Non-goal: no volume or image for it either.
#[test]
fn a_listed_project_with_no_folder_starts_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut cfg = config(Some(rain_ledger()));
    cfg["projects"] = json!(projects);
    let mut k = open(dir.path(), &cfg, &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
    assert!(!projects.join("rain").exists());
    assert!(!projects.join("ledger").exists());
    assert_eq!(std::fs::read_dir(&projects).unwrap().count(), 0);
    // No volume but the proof's own, and nothing fetched.
    for c in engine.calls() {
        if c[0] == "volume" && c.get(1).is_some_and(|s| s == "create") {
            assert!(
                c.last().unwrap().ends_with("-selftest"),
                "a volume for a listed project: {c:?}"
            );
        }
    }
    assert!(!engine.fetched(), "{:?}", engine.calls());
}

// ---------------------------------------------------------------------------
// The proof covers every image a granted sandboxed tool can run in.
// ---------------------------------------------------------------------------

/// Done when: "The sandbox proof covers every image a loaded pack's granted
/// sandboxed tools can run in: each granted adapter's default image and its
/// per-project images."
#[test]
fn the_proof_probes_the_default_and_every_per_project_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let _k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let probed: BTreeSet<String> = engine.probe_images().into_iter().collect();
    assert_eq!(probed, IMAGES.map(str::to_owned).into());
}

/// Done when: "`tool_sandbox.changed`'s `images` lists them all."
#[test]
fn tool_sandbox_changed_lists_every_image_it_covers() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let changed = changes(&k);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].payload["state"], "proven");
    let listed: BTreeSet<String> = changed[0].payload["images"]
        .as_array()
        .expect("images")
        .iter()
        .map(|i| i.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, IMAGES.map(str::to_owned).into());
}

/// Behavior: "The proof runs the probe once per distinct image (the same
/// image named twice is proven once)."
#[test]
fn an_image_named_twice_is_probed_once() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let projects = json!({ "rain": GODOT, "ledger": GODOT, "harbour": BASE });
    let _k = open(dir.path(), &config(Some(projects)), &engine);
    let mut probed = engine.probe_images();
    probed.sort();
    assert_eq!(probed, [BASE, GODOT]);
}

/// Done when: "The sandbox proof covers every image a loaded pack's granted
/// sandboxed tools can run in" — and only those: an adapter only registered,
/// with per-project images, is never proven (as today, P-26).
#[test]
fn per_project_images_of_an_adapter_no_pack_grants_are_not_probed() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config_with(None, Some(rain_ledger())), &engine);
    assert!(engine.calls().is_empty(), "{:?}", engine.calls());
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "unproven");
}

/// Done when: "The sandbox proof covers every image a loaded pack's granted
/// sandboxed tools can run in" — when the pack is loaded after start too.
#[test]
fn loading_a_pack_that_grants_the_adapter_probes_its_per_project_images() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, tools) in [("plain", json!([])), ("boxed", json!(["boxed.run"]))] {
        let pack = json!({
            "format": 1, "name": name, "version": "1.0.0",
            "description": format!("The {name} test pack."),
            "roles": [{ "name": "doer", "subscribes": ["goal.submitted"], "model": "m",
                        "instructions": "DOER", "tools": tools,
                        "output_schema": { "type": "object" } }]
        });
        write(
            &root.join("packs").join(name).join("pack.json"),
            &pack.to_string(),
        );
    }
    let mut cfg = config(Some(rain_ledger()));
    let obj = cfg.as_object_mut().unwrap();
    obj.remove("pack");
    obj.remove("roles");
    obj.insert("packs".into(), json!(["plain"]));
    obj.insert("pack_dirs".into(), json!([root.join("packs")]));
    let engine = Engine::new(root, up());
    let mut k = open(root, &cfg, &engine);
    assert!(engine.calls().is_empty());
    let r = ok(k.handle_human(HumanRequest::LoadPack {
        name: "boxed".into(),
    }));
    assert_eq!(r["tool_sandbox"]["state"], "proven");
    let probed: BTreeSet<String> = engine.probe_images().into_iter().collect();
    assert_eq!(probed, IMAGES.map(str::to_owned).into());
}

// ---------------------------------------------------------------------------
// A missing per-project image holds only that project's calls.
// ---------------------------------------------------------------------------

/// Done when: "With a granted adapter's per-project image missing from the
/// engine, the proof still passes for the rest: the state is `proven`".
#[test]
fn a_missing_per_project_image_leaves_the_sandbox_proven() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
    let changed = changes(&k);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].payload["state"], "proven");
    assert_eq!(changed[0].payload["trigger"], "start");
    // The kernel never fetches the missing one (D-44).
    assert!(!engine.fetched(), "{:?}", engine.calls());
}

/// Behavior: "[default] `tool_sandbox.changed` gains `missing`: a list of
/// `{ "adapter", "project", "image" }` for the per-project images the proof
/// could not find ... This is `tool_sandbox.changed` version 2."
#[test]
fn tool_sandbox_changed_names_the_missing_per_project_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let changed = &changes(&k)[0];
    assert_eq!(
        changed.payload["missing"],
        json!([{ "adapter": "boxed", "project": "ledger", "image": PYPG }])
    );
    assert_eq!(changed.schema_version, 2);
}

/// Behavior: "[default] ... `missing` ... present only when non-empty."
/// And: "`projects` is optional; without it, behavior and the log are
/// exactly as today".
#[test]
fn tool_sandbox_changed_has_no_missing_when_every_image_is_there() {
    for projects in [None, Some(rain_ledger())] {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(dir.path(), up());
        let k = open(dir.path(), &config(projects.clone()), &engine);
        let changed = &changes(&k)[0];
        assert_eq!(changed.payload["state"], "proven");
        assert!(changed.payload.get("missing").is_none(), "{projects:?}");
    }
}

/// Done when: "... a call for that project is held as the sandbox being
/// unavailable (the `escalation.raised` hold with `retry`, D-71/B-91)".
/// What the user sees: "`ledger`'s approved actions come to the human as the
/// usual 'sandbox unavailable' hold, whose reason names the project and the
/// missing image".
#[test]
fn a_call_for_the_project_whose_image_is_missing_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    assert_eq!(of_type(&ev, "action.approved").len(), 1);
    assert!(of_type(&ev, "action.executed").is_empty());
    assert!(of_type(&ev, "action.rejected").is_empty());
    let hold = hold_of(&ev);
    assert_eq!(hold.payload["options"], json!(["retry", "stop"]));
    let reason = hold.payload["sandbox"]["reason"].as_str().unwrap();
    assert!(reason.contains("ledger"), "{reason}");
    assert!(reason.contains(PYPG), "{reason}");
    let pending = status(&mut k).escalations;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "tool_sandbox");
    assert!(engine.tool_images().is_empty(), "nothing ran");
}

/// Done when: "... and calls with no project or for other projects run."
/// Non-goal: "Do not hold a whole adapter or the whole sandbox for a missing
/// per-project image."
#[test]
fn while_one_projects_image_is_missing_other_calls_run() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    hold_of(&ev);
    for project in [None, Some("rain"), Some("harbour")] {
        let (_, ev) = run_goal(&mut k, project);
        assert_eq!(of_type(&ev, "action.executed").len(), 1, "{project:?}");
        assert_eq!(sandbox_holds(&ev), 0, "{project:?}");
    }
    assert_eq!(engine.tool_images(), [BASE, GODOT, BASE]);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
}

/// Behavior: "[default] `retry` on such a hold ... proves again (as an
/// `unavailable` sandbox does today), so building the image and retrying
/// runs the call without a restart." What the user sees: "`retry` after
/// building it proves again and runs the call."
#[test]
fn retry_after_the_image_is_built_runs_the_held_call() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (goal, ev) = run_goal(&mut k, Some("ledger"));
    let hold = hold_of(&ev).clone();
    let probes = engine.probe_images().len();
    engine.set(up());
    answer(&mut k, &hold, "retry");
    let ev = goal_events(&k, goal);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [PYPG]);
    assert!(engine.probe_images().len() > probes, "proven again");
    assert!(
        engine.probe_images()[probes..].iter().any(|i| i == PYPG),
        "the new proof covers the built image: {:?}",
        engine.probe_images()
    );
}

/// Behavior: "[default] `retry` on such a hold ... proves again": with the
/// image still missing, the call is held again, by a new question.
#[test]
fn retry_while_the_image_is_still_missing_holds_the_call_again() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (goal, ev) = run_goal(&mut k, Some("ledger"));
    let first = hold_of(&ev).clone();
    answer(&mut k, &first, "retry");
    let ev = goal_events(&k, goal);
    let second = hold_of(&ev);
    assert_ne!(second.id, first.id, "held again, by a new question");
    assert!(of_type(&ev, "action.executed").is_empty());
    assert!(of_type(&ev, "action.rejected").is_empty());
}

/// Behavior: "[default] ... or the next call for that project, proves
/// again ... so building the image and retrying runs the call without a
/// restart."
#[test]
fn the_next_call_for_the_project_after_the_image_is_built_runs() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    engine.set(up());
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    assert_eq!(sandbox_holds(&ev), 0);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert_eq!(engine.tool_images(), [PYPG]);
}

/// `boxed.run` declared to classify its own calls, with `projects`.
fn self_classifying(root: &Path, projects: Value) -> Value {
    let dir = root.join("tool");
    let mut decl: Value =
        serde_json::from_str(&std::fs::read_to_string(tool_dir().join("tool.json")).unwrap())
            .unwrap();
    decl["tools"][0]["class_from_arguments"] = json!(true);
    write(&dir.join("tool.json"), &decl.to_string());
    let mut cfg = config(Some(projects));
    cfg["tool_dirs"] = json!([dir]);
    cfg
}

/// Behavior: "A call for such a project gets `Gate::Unavailable` ... and is
/// held the same way an unavailable sandbox holds today: ... a
/// self-classifying tool's proposal is held before it is classified".
#[test]
fn a_self_classifying_tools_proposal_for_the_project_is_held_before_classification() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[PYPG]));
    let cfg = self_classifying(dir.path(), rain_ledger());
    let mut k = open(dir.path(), &cfg, &engine);
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    let hold = hold_of(&ev);
    assert_eq!(
        hold.caused_by,
        Some(first_of(&ev, "action.proposed").id),
        "held on the proposal"
    );
    for t in ["action.classified", "action.escalated", "action.approved"] {
        assert!(of_type(&ev, t).is_empty(), "{t}");
    }
    assert!(
        engine.tool_images().is_empty(),
        "not classified in any image"
    );
    // Another project's proposal is classified and runs.
    let (_, ev) = run_goal(&mut k, Some("rain"));
    assert_eq!(sandbox_holds(&ev), 0);
    assert_eq!(of_type(&ev, "action.classified").len(), 1);
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    assert!(engine.tool_images().iter().all(|i| i == GODOT));
}

/// Behavior: "... an undo is refused with the reason (B-91 (5))", the reason
/// naming the project and the image.
#[test]
fn an_undo_for_the_project_whose_image_is_missing_is_refused_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let cfg = config(Some(rain_ledger()));
    let mut k = open(dir.path(), &cfg, &engine);
    let (_, ev) = run_goal(&mut k, Some("ledger"));
    assert_eq!(of_type(&ev, "action.executed").len(), 1);
    let proposed = first_of(&ev, "action.proposed").id;
    // The image is gone by the next start.
    drop(k);
    engine.set(up_missing(&[PYPG]));
    let mut k = open(dir.path(), &cfg, &engine);
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "proven");
    let runs = engine.tool_images().len();
    match k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    }) {
        HumanResponse::Error { message } => {
            assert!(message.contains("ledger"), "{message}");
            assert!(message.contains(PYPG), "{message}");
        }
        other => panic!("the undo was not refused: {other:?}"),
    }
    assert_eq!(engine.tool_images().len(), runs, "no undo ran");
    assert!(of_type(&events(&k), "action.undone").is_empty());
}

/// Done when: "With a granted adapter's default image missing, the whole
/// sandbox is `unavailable`, as today."
#[test]
fn a_missing_default_image_makes_the_whole_sandbox_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up_missing(&[BASE]));
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let changed = changes(&k);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].payload["state"], "unavailable");
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "unavailable");
    // Even a project whose own image is there is held.
    let (_, ev) = run_goal(&mut k, Some("rain"));
    hold_of(&ev);
    assert!(of_type(&ev, "action.executed").is_empty());
    assert!(engine.tool_images().is_empty());
}

// ---------------------------------------------------------------------------
// An open route in a per-project image: the whole sandbox is unsafe.
// ---------------------------------------------------------------------------

/// Behavior: "[default] An open route found in a per-project image makes the
/// whole sandbox `unsafe`, as an open route in any image does today" — at
/// start, that refuses the start (NFR-SEC-4).
#[test]
fn an_open_route_in_a_per_project_image_at_start_refuses_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = up();
    state["open_in"] = one(GODOT, json!(["mounts"]));
    let engine = Engine::new(dir.path(), state);
    match try_open(dir.path(), &config(Some(rain_ledger())), &engine) {
        Err(KernelError::ToolSandboxLeak(open)) => assert!(!open.is_empty()),
        Err(e) => panic!("wrong error: {e}"),
        Ok(_) => panic!("the kernel started with a route open in {GODOT}"),
    }
}

/// Behavior: "[default] An open route found in a per-project image makes the
/// whole sandbox `unsafe` ...; only a missing image is held per project."
/// Found later, every sandboxed call is rejected, not held, whatever its
/// project.
#[test]
fn an_open_route_in_a_per_project_image_found_later_makes_every_call_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    // A new engine, with a route open only in `rain`'s image.
    let mut leaking = up();
    leaking["id"] = json!("E2");
    leaking["open_in"] = one(GODOT, json!(["net"]));
    engine.set(leaking);
    for project in [None, Some("rain"), Some("ledger")] {
        let (_, ev) = run_goal(&mut k, project);
        let rejected = of_type(&ev, "action.rejected");
        assert_eq!(rejected.len(), 1, "{project:?}");
        assert_eq!(rejected[0].payload["by"], "policy", "{project:?}");
        assert_eq!(sandbox_holds(&ev), 0, "{project:?}");
        assert!(of_type(&ev, "action.executed").is_empty(), "{project:?}");
    }
    assert_eq!(status(&mut k).tool_sandbox.unwrap().state, "unsafe");
    assert!(engine.tool_images().is_empty());
}

// ---------------------------------------------------------------------------
// The image a call ran in is in the log with the action.
// ---------------------------------------------------------------------------

/// Done when: "The image a sandboxed call ran in is in the log with the
/// action: `action.executed` ... carr[ies] `image`." Behavior: "[default]
/// `image` on `action.executed` (version 2)".
#[test]
fn action_executed_carries_the_image_the_call_ran_in() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    for (project, image) in [(Some("rain"), GODOT), (Some("ledger"), PYPG), (None, BASE)] {
        let (_, ev) = run_goal(&mut k, project);
        let executed = first_of(&ev, "action.executed");
        assert_eq!(executed.payload["image"], image, "{project:?}");
        assert_eq!(executed.schema_version, 2, "{project:?}");
    }
}

/// Behavior: "`projects` is optional; without it, behavior and the log are
/// exactly as today, apart from the new `image` field on the action events."
#[test]
fn without_projects_action_executed_carries_the_adapters_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(None), &engine);
    let (_, ev) = run_goal(&mut k, Some("rain"));
    assert_eq!(first_of(&ev, "action.executed").payload["image"], BASE);
    assert_eq!(engine.tool_images(), [BASE]);
}

/// Done when: "... `action.failed` (when the call reached a container) ...
/// carr[ies] `image`." Behavior: "[default] `image` on ... `action.failed`
/// (version 2, only when the call reached a container)".
#[test]
fn action_failed_in_a_container_carries_the_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let mut failing = up();
    failing["reply"] = json!({ "status": "error", "message": "the tool failed" });
    engine.set(failing);
    let (_, ev) = run_goal(&mut k, Some("rain"));
    let failed = first_of(&ev, "action.failed");
    assert_eq!(
        engine.tool_images(),
        [GODOT],
        "the call reached a container"
    );
    assert_eq!(failed.payload["image"], GODOT);
    assert_eq!(failed.schema_version, 2);
}

/// Behavior: "[default] `image` on ... `action.failed` (version 2, only when
/// the call reached a container)": a call that fails before any container
/// starts (its project has no folder yet) logs no image.
#[test]
fn action_failed_before_any_container_carries_no_image() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut cfg = config(Some(rain_ledger()));
    cfg["projects"] = json!(projects);
    let mut k = open(dir.path(), &cfg, &engine);
    let (_, ev) = run_goal(&mut k, Some("rain"));
    let failed = first_of(&ev, "action.failed");
    assert!(engine.tool_images().is_empty(), "no container started");
    assert!(failed.payload.get("image").is_none(), "{}", failed.payload);
    assert!(!projects.join("rain").exists(), "no folder made for it");
}

/// Done when: "... and `action.undone` carry `image`." Behavior:
/// "[default] `image` on ... `action.undone` (version 3)".
#[test]
fn action_undone_carries_the_image_the_undo_ran_in() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut k = open(dir.path(), &config(Some(rain_ledger())), &engine);
    let (goal, ev) = run_goal(&mut k, Some("rain"));
    let proposed = first_of(&ev, "action.proposed").id;
    ok(k.handle_human(HumanRequest::Undo {
        action: proposed.to_string(),
    }));
    assert_eq!(engine.tool_images(), [GODOT, GODOT], "the undo ran in it");
    let ev = goal_events(&k, goal);
    let undone = first_of(&ev, "action.undone");
    assert_eq!(undone.payload["image"], GODOT);
    assert_eq!(undone.schema_version, 3);
}

/// `t.plain`, a class 1 tool of the scripted adapter, outside the sandbox.
fn plain_tool(root: &Path) -> PathBuf {
    let tools = root.join("plain-tools");
    write(
        &tools.join("scripted").join("tool.json"),
        &json!({
            "format": 1, "adapter": "scripted", "version": "1",
            "command": bin("byleave-tool-scripted"),
            "tools": [{
                "name": "t.plain", "description": "does a plain thing",
                "input_schema": { "type": "object" },
                "class": 1, "class_from_arguments": false, "undo": null, "undo_window_s": null,
                "cost_estimate_micros": 0, "simulator": false
            }]
        })
        .to_string(),
    );
    tools
}

/// Behavior: "[default] ... for sandboxed adapters only. Calls to adapters
/// outside the sandbox log no `image`."
#[test]
fn a_call_outside_the_sandbox_logs_no_image() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(dir.path(), up());
    let mut cfg = config_with(Some("t.plain"), Some(rain_ledger()));
    cfg["tool_dirs"] = json!([tool_dir(), plain_tool(dir.path())]);
    let mut k = open(dir.path(), &cfg, &engine);
    let (_, ev) = run_goal(&mut k, Some("rain"));
    let executed = first_of(&ev, "action.executed");
    assert!(
        executed.payload.get("image").is_none(),
        "{}",
        executed.payload
    );
    assert!(engine.calls().is_empty(), "the sandbox was not used");
}
