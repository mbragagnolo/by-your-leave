//! K-14 (#96, of #94): the installation's configuration names a pack's
//! project (`pack_projects`). A goal submitted for that pack without a
//! project gets it, and its `goal.submitted` records `"project_from":
//! "config"` (versions 8 to 11: versions 2, 3, 6 and 7 with it). The
//! submitter's project wins; a pack not named, and a goal for the
//! orchestrator, are submitted as today; the packs read shows each pack's
//! configured project.
//!
//! Functional tests, written from the brief in #96 before the build. They
//! drive the configuration loader and the kernel as `byleave run` opens it,
//! its human channel and its client channel (`Kernel::handle_client`, which
//! the channel calls once it knows the caller), the chatbot through the
//! owner's `Say`, the orchestrator's routing, and the real binaries:
//! `byleave run`, `byleave submit`, `byleave pack`, `byleave-mcp` and
//! `byleave-dashboard`. Models are scripted. A kernel opens on Windows only
//! (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test k14_pack_projects`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse, PackView};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The installation the tests write: two packs, `game` and `notes`, each with
// a `writer` that hands in its work, on the scripted binding `m`; where a
// test wants one, an orchestrator on `m` and a chatbot on `c`; a model
// client `chat` on the test's own account; and `pack_projects` as the test
// gives it.
// ---------------------------------------------------------------------------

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
        cmd.args(["build", "-q"]);
        for p in [
            "byleave",
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-workspace",
            "by-your-leave-mcp",
            "by-your-leave-dashboard",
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

/// The orchestrator's routing of `goals`.
fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

/// The chatbot's reply, with the requests it makes.
fn reply(text: &str, requests: Value) -> String {
    work(json!({ "reply": text, "requests": requests }))
}

const GAME_WRITER: &str = "GAME-WRITER";
const NOTES_WRITER: &str = "NOTES-WRITER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";
const CHAT: &str = "CHATBOT-TALKS";

/// The usual setting: `game`'s project is `rain`; `notes` has none.
fn game_in_rain() -> Value {
    json!({ "game": "rain" })
}

struct Install {
    /// The configuration's `pack_projects`; `None` leaves it out.
    pack_projects: Option<Value>,
    /// The orchestrator's routing, as the text its model answers; `None`:
    /// no orchestrator.
    routing: Option<String>,
    /// The chatbot's rules, on the binding `c`; `None`: no chatbot.
    chat: Option<Value>,
}

impl Install {
    fn new(pack_projects: Value) -> Self {
        Self {
            pack_projects: Some(pack_projects),
            routing: None,
            chat: None,
        }
    }

    fn orchestrator(mut self, routing: String) -> Self {
        self.routing = Some(routing);
        self
    }

    fn chatbot(mut self, rules: Value) -> Self {
        self.chat = Some(rules);
        self
    }

    /// Write the packs and `<root>/byleave.json`.
    fn write(&self, root: &Path) -> PathBuf {
        for (pack, writer) in [("game", GAME_WRITER), ("notes", NOTES_WRITER)] {
            write_file(
                &root.join("packs").join(pack).join("pack.json"),
                &json!({
                    "format": 1, "name": pack, "version": "1.0.0",
                    "description": format!("The {pack} test pack."),
                    "roles": [{
                        "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                        "instructions": writer,
                        "output_schema": { "type": "object", "required": ["summary"] }
                    }]
                })
                .to_string(),
            );
        }
        let binding = |model: &str, rules: Value| {
            json!({
                "adapter": "scripted",
                "settings": { "model": model, "rules": rules },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
                "context_tokens": 32000
            })
        };
        let mut rules = vec![];
        if let Some(r) = &self.routing {
            rules.push(json!({ "when_contains": ORCH, "text": r }));
        }
        for writer in [GAME_WRITER, NOTES_WRITER] {
            rules.push(json!({ "when_contains": writer,
                               "text": work(json!({ "summary": "done" })) }));
        }
        let mut models = json!({ "m": binding("scripted-m", json!(rules)) });
        let mut cfg = json!({
            "packs": ["game", "notes"],
            "pack_dirs": ["packs"],
            "adapters": { "scripted": {
                "command": bin("byleave-model-scripted"), "network": ["localhost:11434"]
            } },
            "clients": [{ "name": "chat", "account": human::current_user_sid().unwrap() }],
        });
        if let Some(p) = &self.pack_projects {
            cfg["pack_projects"] = p.clone();
        }
        if self.routing.is_some() {
            cfg["orchestrator"] = json!({ "model": "m", "instructions": ORCH });
        }
        if let Some(chat) = &self.chat {
            models["c"] = binding("scripted-chat", chat.clone());
            cfg["chatbot"] = json!({ "model": "c", "instructions": CHAT });
        }
        cfg["models"] = models;
        let path = root.join("byleave.json");
        write_file(&path, &cfg.to_string());
        path
    }
}

/// Start the kernel on `<root>/data` as `byleave run` does: load the
/// configuration, then open the kernel. Either refusing is the start
/// refused.
fn start(root: &Path, cfg: &Path) -> Result<Kernel, String> {
    let config = Config::load(cfg)?;
    Kernel::open(&root.join("data"), config, options()).map_err(|e| e.to_string())
}

fn started(root: &Path, cfg: &Path) -> Kernel {
    start(root, cfg).unwrap_or_else(|e| panic!("the kernel did not start: {e}"))
}

fn refused_start(root: &Path, cfg: &Path) -> String {
    match start(root, cfg) {
        Ok(_) => panic!("the kernel started"),
        Err(e) => e,
    }
}

/// Change the configuration file: `edit` is given its JSON.
fn edit_config(cfg: &Path, edit: impl FnOnce(&mut Value)) {
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(cfg).unwrap()).unwrap();
    edit(&mut text);
    std::fs::write(cfg, text.to_string()).unwrap();
}

fn ok(r: HumanResponse) -> Value {
    match r {
        HumanResponse::Ok { result } => result,
        other => panic!("request failed: {other:?}"),
    }
}

fn submit_req(pack: Option<&str>, project: Option<&str>) -> HumanRequest {
    HumanRequest::SubmitGoal {
        description: "Draw the title screen".into(),
        project: project.map(Into::into),
        simulate: false,
        pack: pack.map(Into::into),
    }
}

fn file_req(under: &str, pack: Option<&str>, project: Option<&str>) -> HumanRequest {
    HumanRequest::FileGoal {
        under: under.into(),
        description: "Draw the next level".into(),
        project: project.map(Into::into),
        simulate: false,
        pack: pack.map(Into::into),
    }
}

fn open_root_req() -> HumanRequest {
    HumanRequest::OpenRoot {
        description: "The game, over the winter".into(),
        budgets: None,
    }
}

fn goal_of(result: &Value) -> String {
    result["goal"]
        .as_str()
        .unwrap_or_else(|| panic!("no goal in {result}"))
        .to_owned()
}

/// The owner submits a goal (the human channel's `submit_goal`).
fn owner_submits(k: &mut Kernel, pack: Option<&str>, project: Option<&str>) -> String {
    goal_of(&ok(k.handle_human(submit_req(pack, project))))
}

/// The model client `chat` submits a goal (its `submit_goal`).
fn client_submits(k: &mut Kernel, pack: Option<&str>, project: Option<&str>) -> String {
    goal_of(&ok(k.handle_client("chat", submit_req(pack, project))))
}

fn of_type(events: &[Event], event_type: &str) -> Vec<Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type)
        .cloned()
        .collect()
}

/// The `goal.submitted` of `goal`, among `events`.
fn submitted_in(events: &[Event], goal: &str) -> Event {
    events
        .iter()
        .find(|e| {
            e.event_type == "goal.submitted"
                && e.goal.is_some_and(|g| g.goal_id.to_string() == goal)
        })
        .unwrap_or_else(|| panic!("no goal.submitted for {goal}"))
        .clone()
}

fn submitted(k: &Kernel, goal: &str) -> Event {
    submitted_in(&k.log().read_all().unwrap(), goal)
}

/// Done when: "The goal gets the configured project, and its
/// `goal.submitted` records `"project_from": "config"` beside `project`",
/// logged with the new `version`.
fn assert_from_config(e: &Event, project: &str, version: u32) {
    assert_eq!(e.payload["project"], json!(project), "{}", e.payload);
    assert_eq!(e.payload["project_from"], json!("config"), "{}", e.payload);
    assert_eq!(e.schema_version, version, "{}", e.payload);
}

/// A goal submitted as today: `project` as given (or none), no
/// `project_from`, and the version it has today.
fn assert_as_today(e: &Event, project: Option<&str>, version: u32) {
    match project {
        Some(p) => assert_eq!(e.payload["project"], json!(p), "{}", e.payload),
        None => assert!(e.payload.get("project").is_none(), "{}", e.payload),
    }
    assert!(e.payload.get("project_from").is_none(), "{}", e.payload);
    assert_eq!(e.schema_version, version, "{}", e.payload);
}

// ---------------------------------------------------------------------------
// The setting: `pack_projects`, and what a kernel refuses to start with.
// ---------------------------------------------------------------------------

/// Done when: "The configuration file takes an optional `pack_projects`: an
/// object mapping a pack's name to a project name, e.g. `"pack_projects":
/// { "game": "rain" }`."
#[test]
fn a_configuration_with_pack_projects_naming_a_loaded_pack_starts() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    started(root.path(), &cfg);
}

/// Done when: "A kernel won't start (the configuration is refused with an
/// error naming the key) if: a key names a pack that isn't loaded."
/// [default in #96]: the error names `pack_projects` and the key.
#[test]
fn pack_projects_naming_a_pack_not_loaded_refuses_the_start_naming_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(json!({ "game": "rain", "garden": "roses" })).write(root.path());
    let e = refused_start(root.path(), &cfg);
    assert!(e.contains("pack_projects"), "{e}");
    assert!(e.contains("garden"), "{e}");
}

/// Done when: "A kernel won't start ... if: a value isn't a valid project
/// name (one plain folder name, as a goal's `project` must be)."
/// [default in #96]: the error names `pack_projects` and the key.
#[test]
fn pack_projects_with_a_value_that_is_not_a_project_name_refuses_the_start() {
    for bad in [
        json!("rain/assets"),
        json!("rain\\assets"),
        json!(".."),
        json!(""),
        json!("C:"),
        json!("con"),
        json!("rain."),
        json!(42),
        json!(null),
    ] {
        let root = tempfile::tempdir().unwrap();
        let cfg = Install::new(json!({ "game": bad })).write(root.path());
        let e = match start(root.path(), &cfg) {
            Ok(_) => panic!("started with `game` → {bad}"),
            Err(e) => e,
        };
        assert!(e.contains("pack_projects"), "{bad}: {e}");
        assert!(e.contains("game"), "{bad}: {e}");
    }
}

/// `byleave run`, stopped when the test ends, passed or failed: a kernel
/// left running holds the test's data open.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Done when: "A kernel won't start ... if a key names a pack that isn't
/// loaded", as the owner meets it: `byleave run` stops with an error naming
/// the key.
#[test]
fn byleave_run_refuses_pack_projects_naming_a_pack_not_loaded() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(json!({ "game": "rain", "garden": "roses" })).write(root.path());
    bin("byleave-agent");
    let mut kernel = Running(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(root.path().join("data"))
            .arg("--config")
            .arg(&cfg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = kernel.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "byleave run did not stop: it started"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    let mut err = String::new();
    kernel
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert!(!status.success(), "byleave run succeeded: {err}");
    assert!(err.contains("pack_projects"), "{err}");
    assert!(err.contains("garden"), "{err}");
}

// ---------------------------------------------------------------------------
// The default applies, for every way a goal reaches a pack.
// ---------------------------------------------------------------------------

/// Done when: "The default applies to a goal submitted for a pack named in
/// `pack_projects`, without a project ... the human's (the human channel's
/// `submit`)." Event versions: "`goal.submitted` version 8 is version 2 with
/// the optional `project_from`."
#[test]
fn the_human_s_goal_for_a_configured_pack_without_a_project_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, Some("game"), None);
    let e = submitted(&k, &goal);
    assert_eq!(e.actor, Actor::Human);
    assert_eq!(e.scope.as_str(), "game");
    assert_from_config(&e, "rain", 8);
}

/// Done when: "... a model client's `submit_goal`."
#[test]
fn a_model_client_s_goal_for_a_configured_pack_without_a_project_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = client_submits(&mut k, Some("game"), None);
    let e = submitted(&k, &goal);
    assert_eq!(
        e.actor,
        Actor::Client {
            name: "chat".into()
        }
    );
    assert_from_config(&e, "rain", 8);
}

/// Done when: "... a goal filed under an open root." Event versions:
/// "`goal.submitted` version 10 is version 6 with the optional
/// `project_from`."
#[test]
fn a_goal_the_owner_files_under_an_open_root_for_a_configured_pack_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let open = goal_of(&ok(k.handle_human(open_root_req())));
    let goal = goal_of(&ok(k.handle_human(file_req(&open, Some("game"), None))));
    let e = submitted(&k, &goal);
    assert_eq!(e.payload["under"], json!(open), "{}", e.payload);
    assert_from_config(&e, "rain", 10);
}

/// Done when: "... a goal filed under an open root", by a model client
/// under a root it opened.
#[test]
fn a_goal_a_model_client_files_under_its_open_root_for_a_configured_pack_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let open = goal_of(&ok(k.handle_client("chat", open_root_req())));
    let goal = goal_of(&ok(
        k.handle_client("chat", file_req(&open, Some("game"), None))
    ));
    let e = submitted(&k, &goal);
    assert_eq!(e.payload["under"], json!(open), "{}", e.payload);
    assert_from_config(&e, "rain", 10);
}

/// The owner's goal for the orchestrator, which routes it with `routing`;
/// the kernel runs until idle. The events, and the owner's goal.
fn routed_install(root: &Path, routing: String, project: Option<&str>) -> (Vec<Event>, String) {
    let cfg = Install::new(game_in_rain())
        .orchestrator(routing)
        .write(root);
    let mut k = started(root, &cfg);
    let goal = owner_submits(&mut k, None, project);
    k.run_until_idle().unwrap();
    (k.log().read_all().unwrap(), goal)
}

/// The goals the orchestrator submitted for `pack`.
fn routed_to(events: &[Event], pack: &str) -> Vec<Event> {
    of_type(events, "goal.submitted")
        .into_iter()
        .filter(|e| e.actor == Actor::Orchestrator && e.scope.as_str() == pack)
        .collect()
}

/// Done when: "... a goal the orchestrator routes, when neither the routing
/// nor anything else names a project for it." Event versions:
/// "`goal.submitted` version 9 is version 3 with the optional
/// `project_from`."
#[test]
fn a_routed_goal_for_a_configured_pack_that_nothing_names_a_project_for_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let (events, parent) = routed_install(
        root.path(),
        route(json!([{ "pack": "game", "description": "Draw the title screen" }])),
        None,
    );
    let routed = routed_to(&events, "game");
    assert_eq!(routed.len(), 1, "the orchestrator routed one goal to game");
    assert_eq!(
        routed[0].payload["parent"],
        json!(parent),
        "{}",
        routed[0].payload
    );
    assert_from_config(&routed[0], "rain", 9);
}

/// Done when: "... a goal the orchestrator routes", in a routing that orders
/// its goals. Event versions: "`goal.submitted` version 11 is version 7 with
/// the optional `project_from`"; "every other goal keeps its version": the
/// goal after it, for `notes`, which has no configured project, is version 7
/// as today.
#[test]
fn a_goal_of_an_ordered_routing_for_a_configured_pack_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = routed_install(
        root.path(),
        route(json!([
            { "id": "art", "pack": "game", "description": "Draw the title screen" },
            { "id": "words", "pack": "notes", "description": "Write the credits",
              "after": ["art"] }
        ])),
        None,
    );
    let game = routed_to(&events, "game");
    assert_eq!(game.len(), 1, "the orchestrator routed one goal to game");
    assert_eq!(game[0].payload["item"], json!(0), "{}", game[0].payload);
    assert_from_config(&game[0], "rain", 11);
    let notes = routed_to(&events, "notes");
    assert_eq!(
        notes.len(),
        1,
        "the goal after it was submitted once it completed"
    );
    assert_eq!(notes[0].payload["item"], json!(1), "{}", notes[0].payload);
    assert_as_today(&notes[0], None, 7);
}

/// The chatbot submits a goal to `game` on the owner's word, with no
/// project. Its rules: the goal-end turn holds the description it wrote, so
/// it is matched first.
#[test]
fn the_chatbot_s_goal_for_a_configured_pack_without_a_project_gets_it() {
    // Done when: "... a model client's `submit_goal` (the MCP server, and
    // the chatbot's `submit_goal`)."
    let root = tempfile::tempdir().unwrap();
    let description = "Draw the title screen for the chatbot";
    let submit = json!({ "op": "submit_goal", "description": description, "pack": "game" });
    let cfg = Install::new(game_in_rain())
        .chatbot(json!([
            { "when_contains": description, "text": reply("Your goal ended.", json!([])) },
            { "when_contains": "SUBMIT-IT", "text": reply("On it.", json!([submit])) }
        ]))
        .write(root.path());
    let mut k = started(root.path(), &cfg);
    ok(k.handle_human(HumanRequest::Say {
        text: "SUBMIT-IT please".into(),
    }));
    k.run_until_idle().unwrap();
    let events = k.log().read_all().unwrap();
    let handled: Vec<Event> = of_type(&events, "chat.handled")
        .into_iter()
        .filter(|e| e.scope.as_str() == "chatbot")
        .collect();
    assert_eq!(handled.len(), 1, "the chatbot asked for its goal");
    let goal = handled[0].payload["results"][0]["result"]["goal"]
        .as_str()
        .unwrap_or_else(|| panic!("the goal was not submitted: {}", handled[0].payload))
        .to_owned();
    let e = submitted_in(&events, &goal);
    assert_eq!(e.scope.as_str(), "game");
    assert_from_config(&e, "rain", 8);
}

/// The configured project is the goal's: its work lands in that project's
/// folder. One role that writes `note.md` through the workspace tool, in the
/// pack `test-pack` (whose project is set by `pack_projects`), with a
/// `projects` folder.
fn workspace_config(projects: &Path, pack_projects: Value) -> Value {
    let write = json!({ "action": { "tool": "workspace.write",
        "arguments": { "path": "note.md", "content": "written by the kernel\n" } } });
    let rules = json!([
        { "when_contains": "Outcome:", "text": work(json!({ "summary": "done" })) },
        { "text": write.to_string() }
    ]);
    json!({
        "pack": "test-pack",
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "roles": [{ "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                    "instructions": "Write the note.", "tools": ["workspace.write"],
                    "output_schema": { "type": "object" } }],
        "tool_dirs": [Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools")],
        "projects": projects,
        "pack_projects": pack_projects
    })
}

fn status_of(k: &mut Kernel, goal: &str) -> String {
    ok(k.handle_human(HumanRequest::GoalResult { goal: goal.into() }))["goal"]["status"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Done when: "The goal gets the configured project": a goal submitted
/// without one for the configured pack works in that project.
#[test]
fn a_goal_given_the_configured_project_works_in_that_project() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let cfg = dir.path().join("byleave.json");
    write_file(
        &cfg,
        &workspace_config(&projects, json!({ "test-pack": "rain" })).to_string(),
    );
    let mut k = started(dir.path(), &cfg);
    let goal = owner_submits(&mut k, None, None);
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, &goal), "produced");
    assert_eq!(
        std::fs::read_to_string(projects.join("rain").join("note.md")).unwrap(),
        "written by the kernel\n"
    );
}

/// Behavior: "A goal's project is fixed at submission. A later change to
/// `pack_projects` (a restart with a new configuration) doesn't change goals
/// already submitted."
#[test]
fn a_goal_s_project_is_fixed_at_submission_across_a_restart_with_a_new_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let cfg = dir.path().join("byleave.json");
    write_file(
        &cfg,
        &workspace_config(&projects, json!({ "test-pack": "rain" })).to_string(),
    );
    // Submitted under `rain`, and the kernel stops before it runs.
    let goal = {
        let mut k = started(dir.path(), &cfg);
        owner_submits(&mut k, None, None)
    };
    // The owner restarts it with the pack's project changed.
    edit_config(&cfg, |c| {
        c["pack_projects"] = json!({ "test-pack": "snow" })
    });
    let mut k = started(dir.path(), &cfg);
    k.run_until_idle().unwrap();
    assert_eq!(status_of(&mut k, &goal), "produced");
    assert!(
        projects.join("rain").join("note.md").is_file(),
        "the goal did not work in the project it was submitted with"
    );
    assert!(
        !projects.join("snow").join("note.md").exists(),
        "the new configuration changed a goal already submitted"
    );
    assert_from_config(&submitted(&k, &goal), "rain", 8);
}

/// Behavior: "The project's folder isn't checked to exist at submission.
/// That's the same as a goal that names a project today."
#[test]
fn a_configured_project_whose_folder_does_not_exist_is_accepted_at_submission() {
    let root = tempfile::tempdir().unwrap();
    let projects = root.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let cfg = Install::new(json!({ "game": "nowhere-yet" })).write(root.path());
    edit_config(&cfg, |c| c["projects"] = json!(projects));
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, Some("game"), None);
    assert!(!projects.join("nowhere-yet").exists());
    assert_from_config(&submitted(&k, &goal), "nowhere-yet", 8);
}

// ---------------------------------------------------------------------------
// The submitter wins; no setting, no change; the orchestrator's goal; the
// order for a routed goal.
// ---------------------------------------------------------------------------

/// Done when: "The submitter wins. A goal that names a project keeps it,
/// even when it differs from the configured one. It is not refused, and
/// there is no `project_from`." The human's goal, version 2 as today.
#[test]
fn the_human_s_goal_naming_another_project_keeps_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, Some("game"), Some("snow"));
    assert_as_today(&submitted(&k, &goal), Some("snow"), 2);
}

/// Done when: "The submitter wins" ... naming the configured project itself
/// is naming it: no `project_from`.
#[test]
fn the_human_s_goal_naming_the_configured_project_has_no_project_from() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, Some("game"), Some("rain"));
    assert_as_today(&submitted(&k, &goal), Some("rain"), 2);
}

/// Done when: "The submitter wins" — a model client's goal.
#[test]
fn a_model_client_s_goal_naming_another_project_keeps_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = client_submits(&mut k, Some("game"), Some("snow"));
    assert_as_today(&submitted(&k, &goal), Some("snow"), 2);
}

/// Done when: "The submitter wins" — a goal filed under an open root keeps
/// version 6.
#[test]
fn a_goal_filed_under_an_open_root_naming_another_project_keeps_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let open = goal_of(&ok(k.handle_human(open_root_req())));
    let goal = goal_of(&ok(k.handle_human(file_req(
        &open,
        Some("game"),
        Some("snow"),
    ))));
    assert_as_today(&submitted(&k, &goal), Some("snow"), 6);
}

/// Behavior: "The order for a routed goal: 1. the project the routing names
/// for that goal." Version 3 as today, no `project_from`.
#[test]
fn a_routed_goal_whose_routing_names_a_project_keeps_it() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = routed_install(
        root.path(),
        route(json!([
            { "pack": "game", "description": "Draw the title screen", "project": "snow" }
        ])),
        None,
    );
    let routed = routed_to(&events, "game");
    assert_eq!(routed.len(), 1, "the orchestrator routed one goal to game");
    assert_as_today(&routed[0], Some("snow"), 3);
}

/// Behavior: "2. else the configured project of its pack; 3. else the
/// parent goal's project, as today. [default] The configured project comes
/// before the inherited one."
#[test]
fn a_routed_goal_for_a_configured_pack_gets_its_project_before_the_parent_s() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = routed_install(
        root.path(),
        route(json!([{ "pack": "game", "description": "Draw the title screen" }])),
        Some("alpha"),
    );
    let routed = routed_to(&events, "game");
    assert_eq!(routed.len(), 1, "the orchestrator routed one goal to game");
    assert_from_config(&routed[0], "rain", 9);
}

/// Behavior: "3. else the parent goal's project, as today": a routed goal
/// for a pack with no configured project inherits it, version 3, no
/// `project_from`.
#[test]
fn a_routed_goal_for_a_pack_not_configured_inherits_the_parent_s_project_as_today() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = routed_install(
        root.path(),
        route(json!([{ "pack": "notes", "description": "Write the credits" }])),
        Some("alpha"),
    );
    let routed = routed_to(&events, "notes");
    assert_eq!(routed.len(), 1, "the orchestrator routed one goal to notes");
    assert_as_today(&routed[0], Some("alpha"), 3);
}

/// Done when: "No setting, no change. A goal for a pack not named in
/// `pack_projects` is submitted exactly as today (same event version, no
/// `project_from`)."
#[test]
fn a_goal_for_a_pack_not_in_pack_projects_is_submitted_as_today() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, Some("notes"), None);
    assert_as_today(&submitted(&k, &goal), None, 2);
    let goal = client_submits(&mut k, Some("notes"), None);
    assert_as_today(&submitted(&k, &goal), None, 2);
}

/// Done when: "A goal for the orchestrator (no pack) gets no default", even
/// with every pack named in `pack_projects`.
#[test]
fn a_goal_for_the_orchestrator_gets_no_default() {
    let root = tempfile::tempdir().unwrap();
    let mut install = Install::new(json!({ "game": "rain", "notes": "ink" }));
    install.routing = Some(route(json!([])));
    let cfg = install.write(root.path());
    let mut k = started(root.path(), &cfg);
    let goal = owner_submits(&mut k, None, None);
    let e = submitted(&k, &goal);
    assert_eq!(e.scope.as_str(), "orchestrator");
    assert_as_today(&e, None, 2);
}

// ---------------------------------------------------------------------------
// The packs read.
// ---------------------------------------------------------------------------

fn pack_in(packs: &Value, name: &str) -> Value {
    packs
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no pack `{name}` in {packs}"))
        .clone()
}

/// Done when: "The packs read (... the human channel's packs view,
/// `PackView`) shows each pack's configured project in a new field
/// `project`, left out when there is none."
#[test]
fn the_packs_read_shows_each_pack_s_configured_project_and_leaves_it_out_when_none() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let packs = ok(k.handle_human(HumanRequest::Packs));
    assert_eq!(pack_in(&packs, "game")["project"], json!("rain"), "{packs}");
    assert!(pack_in(&packs, "notes").get("project").is_none(), "{packs}");

    // `PackView` itself carries it: read and written back, it is kept, and
    // still left out where there is none.
    let typed: Vec<PackView> = serde_json::from_value(packs).unwrap();
    let back = serde_json::to_value(&typed).unwrap();
    assert_eq!(pack_in(&back, "game")["project"], json!("rain"), "{back}");
    assert!(pack_in(&back, "notes").get("project").is_none(), "{back}");
}

/// Done when: the packs read shows the project, as a model client reads it
/// too (its `packs`).
#[test]
fn a_model_client_s_packs_read_shows_the_configured_project() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let mut k = started(root.path(), &cfg);
    let packs = ok(k.handle_client("chat", HumanRequest::Packs));
    assert_eq!(pack_in(&packs, "game")["project"], json!("rain"), "{packs}");
}

// ---------------------------------------------------------------------------
// The real binaries: `byleave run` with `byleave submit` and `byleave pack`,
// `byleave-mcp`, and `byleave-dashboard`.
// ---------------------------------------------------------------------------

fn run_kernel(data: &Path, cfg: &Path) -> Running {
    bin("byleave-agent");
    let mut kernel = Running(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(data)
            .arg("--config")
            .arg(cfg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        if let Ok(Some(status)) = kernel.0.try_wait() {
            let mut err = String::new();
            kernel
                .0
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut err)
                .ok();
            panic!("the kernel stopped ({status}): {err}");
        }
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    ok(human::request(data, request).unwrap())
}

/// Wait for `goal` to finish, so that no role of it is running when the
/// kernel is stopped; then its `goal.submitted`.
fn submitted_on(data: &Path, goal: &str) -> Event {
    let deadline = Instant::now() + Duration::from_secs(60);
    while ask(data, HumanRequest::GoalResult { goal: goal.into() })["finished"] != json!(true) {
        assert!(Instant::now() < deadline, "goal {goal} did not finish");
        std::thread::sleep(Duration::from_millis(200));
    }
    let events: Vec<Event> =
        serde_json::from_value(ask(data, HumanRequest::GoalEvents { goal: goal.into() })).unwrap();
    submitted_in(&events, goal)
}

/// Done when: "... the human (`byleave submit --pack X`)."
#[test]
fn byleave_submit_for_a_configured_pack_without_a_project_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let data = root.path().join("data");
    let _kernel = run_kernel(&data, &cfg);
    let out = Command::new(bin("byleave"))
        .args(["submit", "--data"])
        .arg(&data)
        .args(["--pack", "game", "Draw the title screen"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "byleave submit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let goal = stdout
        .lines()
        .find_map(|l| l.strip_prefix("goal "))
        .unwrap_or_else(|| panic!("no goal in {stdout}"))
        .trim()
        .to_owned();
    let e = submitted_on(&data, &goal);
    assert_eq!(e.actor, Actor::Human);
    assert_from_config(&e, "rain", 8);
}

/// `byleave-dashboard` on `data`, stopped when the test ends; its address
/// and a session on it.
fn dashboard(data: &Path) -> (Running, SocketAddr, String) {
    let mut server = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = server.stdout.take().unwrap();
    let server = Running(server);
    let mut link = String::new();
    BufReader::new(out).read_line(&mut link).unwrap();
    let (host, path) = link
        .trim()
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("no link: {link}"))
        .split_once('/')
        .unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let mut c = TcpStream::connect(addr).unwrap();
    write!(
        c,
        "GET /{path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let token = raw
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap_or_else(|| panic!("no session: {raw}"))
        .to_owned();
    (server, addr, token)
}

fn post(addr: SocketAddr, token: &str, path: &str, body: &str) -> (u16, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        c,
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Authorization: Bearer {token}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    (
        head.split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        body.to_owned(),
    )
}

/// Done when: "... the human (the dashboard's form)." Non-goal: "The
/// dashboard's New goal form may leave the project empty, and the kernel
/// fills it."
#[test]
fn the_dashboard_s_form_for_a_configured_pack_without_a_project_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let data = root.path().join("data");
    let _kernel = run_kernel(&data, &cfg);
    let (_server, addr, token) = dashboard(&data);
    let (status, body) = post(
        addr,
        &token,
        "/api/goals",
        r#"{"description":"Draw the title screen","pack":"game"}"#,
    );
    assert_eq!(status, 200, "{body}");
    let goal = goal_of(&serde_json::from_str(&body).unwrap());
    let e = submitted_on(&data, &goal);
    assert_eq!(e.actor, Actor::Human);
    assert_from_config(&e, "rain", 8);
}

/// `byleave-mcp` on a kernel's client channel, as Claude Code drives it;
/// stopped when the test ends.
struct Mcp {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn start(pipe: &str) -> Self {
        let mut child = Command::new(bin("byleave-mcp"))
            .args(["--pipe", pipe])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Self {
            child,
            input,
            output,
            next: 1,
        };
        mcp.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" }
            }),
        );
        mcp.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        mcp
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply
    }

    /// A tool's text, and whether it is an error.
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let r = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        let result = &r["result"];
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"] == true,
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A tool's JSON, after the untrusted-data line where there is one.
fn tool_json(text: &str) -> Value {
    let body = text.split_once("\n\n").map_or(text, |(_, b)| b);
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

/// Done when: "... a model client's `submit_goal` (the MCP server ...)."
#[test]
fn the_mcp_server_s_submit_goal_for_a_configured_pack_without_a_project_gets_it() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let data = root.path().join("data");
    let _kernel = run_kernel(&data, &cfg);
    let mut mcp = Mcp::start(&human::client_pipe_name(&data).unwrap());
    let (text, error) = mcp.call(
        "submit_goal",
        json!({ "description": "Draw the title screen", "pack": "game" }),
    );
    assert!(!error, "{text}");
    let goal = goal_of(&tool_json(&text));
    let e = submitted_on(&data, &goal);
    assert_eq!(
        e.actor,
        Actor::Client {
            name: "chat".into()
        }
    );
    assert_from_config(&e, "rain", 8);
}

/// The lines of `pack`'s entry in `byleave pack`'s output: its own line and
/// the indented lines under it.
fn pack_block(out: &str, pack: &str) -> String {
    let head = format!("pack `{pack}`");
    let mut lines = out.lines().skip_while(|l| !l.starts_with(&head));
    let first = lines
        .next()
        .unwrap_or_else(|| panic!("no line for `{pack}` in:\n{out}"));
    let mut block = vec![first];
    block.extend(lines.take_while(|l| l.starts_with(char::is_whitespace)));
    block.join("\n")
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .any(|w| w == word)
}

/// Done when: "The packs read (`byleave packs` ...) shows each pack's
/// configured project ..., left out when there is none." [default in #96]:
/// `byleave packs` is `byleave pack`, the command that lists the loaded
/// packs; a pack's entry names its configured project with the word
/// `project` and the project's name, and an entry with none has no
/// `project`.
#[test]
fn byleave_pack_lists_a_pack_s_configured_project_and_none_for_a_pack_without() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Install::new(game_in_rain()).write(root.path());
    let data = root.path().join("data");
    let _kernel = run_kernel(&data, &cfg);
    let out = Command::new(bin("byleave"))
        .args(["pack", "--data"])
        .arg(&data)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "byleave pack failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    let game = pack_block(&out, "game");
    assert!(has_word(&game, "project"), "{game}");
    assert!(has_word(&game, "rain"), "{game}");
    let notes = pack_block(&out, "notes");
    assert!(!has_word(&notes, "project"), "{notes}");
}
