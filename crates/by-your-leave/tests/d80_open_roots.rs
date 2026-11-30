//! D-80 exit criteria (`docs/ROADMAP.md`, long-running work under one root
//! goal): a root goal that stays open, goals filed under it by the human or
//! a chat, closing and reopening it, and its own budgets beside the packs'.
//! They run the real binaries, with scripted models. Windows only until the
//! Linux sandbox exists (D-26).
//!
//! A device's key is a software key from `tests/keys`, as in the chat stage
//! B tests: the kernel checks a signature the same way whatever made it.
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human::{self, Elevation};
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, GoalId};
use by_your_leave::protocol::human::{
    EscalationView, HumanRequest, HumanResponse, OpenRootView, RootBudgets, StatusView,
};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
use rsa::signature::{SignatureEncoding, Signer};
use serde_json::{Value, json};
use sha2::Sha256;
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

const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";

/// The usual rules: each pack's role hands in work in one call, and the
/// orchestrator routes one goal to each pack.
fn plain_rules() -> Value {
    json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ORCH, "text": route(json!([
            { "pack": "notes", "description": "Write the note" },
            { "pack": "errands", "description": "Plan the errand" }
        ])) }
    ])
}

/// Two packs, `notes` and `errands`, each with one role woken by its goals,
/// an orchestrator, and one model client, `chat`.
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
            "price": { "input_micros_per_mtok": 1_000_000, "output_micros_per_mtok": 1_000_000 }
        } },
        "orchestrator": { "model": "m", "instructions": ORCH },
        "clients": [{ "name": "chat", "account": human::current_user_sid().unwrap() }]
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

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

fn id(v: &Value) -> GoalId {
    v["goal"].as_str().unwrap().parse().unwrap()
}

fn budgets(spend: Option<u64>, calls: Option<u64>, actions: Option<u64>) -> RootBudgets {
    RootBudgets {
        spend_micros: spend,
        model_calls: calls,
        actions,
    }
}

/// Open a root as the human.
fn open_root(k: &mut Kernel, description: &str, b: Option<RootBudgets>) -> GoalId {
    id(&ok(k.handle_human(HumanRequest::OpenRoot {
        description: description.into(),
        budgets: b,
    })))
}

fn file(pack: Option<&str>, under: GoalId, description: &str) -> HumanRequest {
    HumanRequest::FileGoal {
        under: under.to_string(),
        description: description.into(),
        project: None,
        simulate: false,
        pack: pack.map(str::to_owned),
    }
}

/// File a goal under `under` as the human.
fn file_goal(k: &mut Kernel, pack: Option<&str>, under: GoalId, description: &str) -> GoalId {
    id(&ok(k.handle_human(file(pack, under, description))))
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

fn status(k: &mut Kernel) -> StatusView {
    serde_json::from_value(ok(k.handle_human(HumanRequest::Status))).unwrap()
}

fn root_view(k: &mut Kernel, root: GoalId) -> OpenRootView {
    status(k)
        .open_roots
        .into_iter()
        .find(|r| r.id == root.to_string())
        .unwrap_or_else(|| panic!("root {root} is not listed"))
}

fn result(k: &mut Kernel, goal: GoalId) -> Value {
    ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }))
}

fn holds(k: &mut Kernel) -> Vec<EscalationView> {
    status(k)
        .escalations
        .into_iter()
        .filter(|e| e.kind == "budget")
        .collect()
}

fn answer(k: &mut Kernel, escalation: &EscalationView, answer: &str) -> HumanResponse {
    k.handle_human(HumanRequest::Answer {
        escalation: escalation.id.clone(),
        answer: answer.into(),
        note: None,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A device: its name and a software key standing in for its Windows Hello
/// key.
struct Device {
    name: &'static str,
    key: SigningKey<Sha256>,
    public: String,
}

fn device() -> Device {
    let der: &[u8] = include_bytes!("keys/device_a.der");
    let private = rsa::PrivateKey::from_pkcs8_der(der).unwrap();
    let public = rsa::PublicKey::from(&private).to_public_key_der().unwrap();
    Device {
        name: "desktop",
        key: SigningKey::<Sha256>::new(private),
        public: hex(public.as_bytes()),
    }
}

impl Device {
    fn sign(&self, statement: &str) -> String {
        hex(&self.key.sign(statement.as_bytes()).to_bytes())
    }
}

fn prepare(k: &mut Kernel, elevation: Elevation, request: HumanRequest, d: &Device) -> Value {
    ok(k.handle_human_from(
        elevation,
        HumanRequest::Prepare {
            request: Box::new(request),
            device: d.name.into(),
        },
    ))
}

/// Prepare `request`, have the device sign it, and send the signature.
fn signed(k: &mut Kernel, request: HumanRequest, d: &Device) -> HumanResponse {
    let p = prepare(k, Elevation::No, request, d);
    k.handle_human(HumanRequest::Signed {
        challenge: p["challenge"].as_str().unwrap().into(),
        signature: d.sign(p["statement"].as_str().unwrap()),
    })
}

/// Enrol the first device, from an elevated caller, signed by its own key.
fn enrol(k: &mut Kernel, d: &Device) {
    let request = HumanRequest::EnrolDevice {
        name: d.name.into(),
        public_key: d.public.clone(),
        recover: false,
    };
    let p = prepare(k, Elevation::Prompted, request, d);
    ok(k.handle_human_from(
        Elevation::Prompted,
        HumanRequest::Signed {
            challenge: p["challenge"].as_str().unwrap().into(),
            signature: d.sign(p["statement"].as_str().unwrap()),
        },
    ));
}

fn chat() -> Actor {
    Actor::Client {
        name: "chat".into(),
    }
}

// ---------------------------------------------------------------------------
// An open root stays open when every goal under it has finished, and across
// a restart of the kernel.
// ---------------------------------------------------------------------------

#[test]
fn an_open_root_stays_open_when_its_goals_finish_and_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let root;
    let filed;
    {
        let mut k = open(dir.path(), &cfg);
        root = open_root(&mut k, "Launch the game", None);
        filed = [
            file_goal(&mut k, Some("notes"), root, "Write the press note"),
            file_goal(&mut k, Some("errands"), root, "Book the venue"),
        ];
        k.run_until_idle().unwrap();
        for g in filed {
            assert!(k.goal_finished(g), "goal {g} under the root finished");
        }
        assert!(!k.goal_finished(root), "the root stays open");
        let r = result(&mut k, root);
        assert_eq!(r["goal"]["status"], "open", "{r}");
        assert_eq!(r["finished"], false);
        assert_eq!(r["goals"].as_array().unwrap().len(), 2, "{r}");
    }
    let mut k = open(dir.path(), &cfg);
    assert!(!k.goal_finished(root), "still open after a restart");
    let view = root_view(&mut k, root);
    assert!(view.open);
    assert_eq!(
        view.goals,
        filed.iter().map(|g| g.to_string()).collect::<Vec<_>>()
    );
    // A goal can still be filed under it.
    file_goal(&mut k, Some("notes"), root, "Write the launch thanks");
    k.run_until_idle().unwrap();
    assert_eq!(root_view(&mut k, root).goals.len(), 3);
}

// ---------------------------------------------------------------------------
// An open root belongs to no pack and wakes no role. A goal filed under it
// with no pack goes to the orchestrator.
// ---------------------------------------------------------------------------

#[test]
fn an_open_root_wakes_no_role_and_a_goal_filed_with_no_pack_goes_to_the_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Launch the game", None);
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let opened = of_type(&ev, "goal.submitted")[0];
    assert_eq!(opened.scope.as_str(), "kernel", "it belongs to no pack");
    assert_eq!(opened.schema_version, 5);
    assert_eq!(opened.payload["open"], true);
    assert!(
        of_type(&ev, "role.invoked").is_empty(),
        "no role, the orchestrator included, is woken by an open root"
    );
    let view = status(&mut k)
        .goals
        .into_iter()
        .find(|g| g.id == root.to_string())
        .unwrap();
    assert_eq!(view.status, "open");
    assert_eq!(view.pack, "kernel");

    // Filed with no pack: the orchestrator takes it, and the goals it routes
    // have the filed goal as their root, not the open root.
    let request = file_goal(&mut k, None, root, "Get the launch ready");
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let filed = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.goal.unwrap().goal_id == request)
        .unwrap();
    assert_eq!(filed.scope.as_str(), "orchestrator");
    assert_eq!(filed.schema_version, 6);
    assert_eq!(filed.payload["under"], root.to_string());
    assert_eq!(
        filed.goal.unwrap().root_goal_id,
        request,
        "a root of its own"
    );
    let routed: Vec<_> = of_type(&ev, "goal.submitted")
        .into_iter()
        .filter(|e| e.payload["parent"] == request.to_string())
        .collect();
    assert_eq!(routed.len(), 2);
    for e in routed {
        assert_eq!(e.goal.unwrap().root_goal_id, request);
    }
    let r = result(&mut k, request);
    assert_eq!(r["goal"]["status"], "completed", "{r}");
    assert_eq!(r["goal"]["under"], root.to_string(), "{r}");
}

// ---------------------------------------------------------------------------
// A goal filed under an open root is shown under it in `status` and counts
// against its budgets. When they run out, the work is held for the human,
// though every goal is within its pack's limits.
// ---------------------------------------------------------------------------

#[test]
fn the_open_roots_budget_holds_the_work_though_every_goal_is_within_its_packs_limits() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(
        &mut k,
        "Launch the game",
        Some(budgets(None, Some(2), None)),
    );
    let a = file_goal(&mut k, Some("notes"), root, "Write the press note");
    let b = file_goal(&mut k, Some("errands"), root, "Book the venue");
    k.run_until_idle().unwrap();
    let view = root_view(&mut k, root);
    assert_eq!(view.goals, [a.to_string(), b.to_string()]);
    assert_eq!(view.budget_model_calls, 2);
    assert_eq!(view.used_model_calls, 2, "both goals count toward it");
    assert!(view.used_spend_micros > 0);

    // A third goal is held, though its pack's root-goal limit (40) is far.
    let c = file_goal(&mut k, Some("notes"), root, "Write the thanks");
    k.run_until_idle().unwrap();
    let held = holds(&mut k);
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].goal.as_deref(), Some(c.to_string().as_str()));
    assert!(
        held[0]
            .question
            .contains(&format!("open root {root}'s own budget:"))
            && held[0].question.contains(&format!("--goal {root}")),
        "{}",
        held[0].question
    );
    assert!(
        matches!(answer(&mut k, &held[0], "continue"),
            HumanResponse::Error { message } if message.contains("still refuses")),
        "continue is refused until the root's budget is raised"
    );

    // Raised for this root alone: a policy change that names it.
    let r = ok(k.handle_human(HumanRequest::SetRootBudget {
        goal: root.to_string(),
        key: "budget.model_calls".into(),
        value: json!(5),
    }));
    assert_eq!(r["changed"], true);
    let ev = events(&k);
    let changed = of_type(&ev, "policy.changed").pop().unwrap();
    assert_eq!(changed.schema_version, 3);
    assert_eq!(changed.payload["goal"], root.to_string());
    assert_eq!(changed.payload["old"], 2);
    assert_eq!(changed.payload["new"], 5);
    ok(answer(&mut k, &held[0], "continue"));
    k.run_until_idle().unwrap();
    assert_eq!(result(&mut k, c)["goal"]["status"], "produced");
    assert_eq!(root_view(&mut k, root).used_model_calls, 3);

    // The pack's own policy did not change.
    let notes = status(&mut k)
        .packs
        .into_iter()
        .find(|p| p.pack == "notes")
        .unwrap();
    assert_eq!(notes.budget_model_calls, 40);
}

// ---------------------------------------------------------------------------
// A goal filed under an open root is held by its pack's root-goal limits as
// a root is today, while the open root's own budget is not spent.
// ---------------------------------------------------------------------------

#[test]
fn each_filed_goal_is_held_by_its_packs_root_goal_limits_as_a_root_is() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    // The pack allows one model call per root goal.
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.model_calls".into(),
        value: json!(1),
        pack: Some("notes".into()),
        global: false,
    }));
    let root = open_root(&mut k, "Launch the game", None);
    // Each filed goal is a root of its own: each gets the pack's one call.
    let a = file_goal(&mut k, Some("notes"), root, "Write the press note");
    let b = file_goal(&mut k, Some("notes"), root, "Write the thanks");
    k.run_until_idle().unwrap();
    for g in [a, b] {
        assert_eq!(result(&mut k, g)["goal"]["status"], "produced");
    }
    assert!(holds(&mut k).is_empty());
    let view = root_view(&mut k, root);
    assert_eq!(view.used_model_calls, 2);
    assert_eq!(view.budget_model_calls, 400, "the installation's default");

    // With the pack's limit at zero, a filed goal is held by the pack's limit,
    // not the root's, which has plenty left.
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "budget.model_calls".into(),
        value: json!(0),
        pack: Some("notes".into()),
        global: false,
    }));
    let c = file_goal(&mut k, Some("notes"), root, "Write one more");
    k.run_until_idle().unwrap();
    let held = holds(&mut k);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].goal.as_deref(), Some(c.to_string().as_str()));
    assert!(
        held[0]
            .question
            .contains("the budget of 0 model calls is reached")
            && !held[0].question.contains("own budget:"),
        "held by the pack's limit: {}",
        held[0].question
    );
}

// ---------------------------------------------------------------------------
// Depth counts from the goal filed under the open root: a chain of needs
// stops where it would with no open root.
// ---------------------------------------------------------------------------

#[test]
fn depth_counts_from_the_filed_goal() {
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
    // The same loop, with no open root and under one.
    let run = |under: bool| -> Vec<u64> {
        let dir = tempfile::tempdir().unwrap();
        let cfg = setup(dir.path(), rules.clone());
        let mut k = open(dir.path(), &cfg);
        let start = if under {
            let root = open_root(&mut k, "Long work", None);
            file_goal(&mut k, Some("notes"), root, "Start the loop")
        } else {
            id(&ok(k.handle_human(HumanRequest::SubmitGoal {
                description: "Start the loop".into(),
                project: None,
                simulate: false,
                pack: Some("notes".into()),
            })))
        };
        k.run_until_idle().unwrap();
        let ev = events(&k);
        let tree: Vec<&Event> = of_type(&ev, "goal.submitted")
            .into_iter()
            .filter(|e| e.goal.unwrap().root_goal_id == start)
            .collect();
        assert!(
            tree.iter()
                .all(|e| k.goal_finished(e.goal.unwrap().goal_id))
        );
        tree.iter()
            .map(|e| e.payload["depth"].as_u64().unwrap_or(0))
            .collect()
    };
    let plain = run(false);
    assert_eq!(plain, [0, 1, 2, 3]);
    assert_eq!(run(true), plain, "the open root uses no level");
}

// ---------------------------------------------------------------------------
// The human changes an open root's budget while it is open: a policy change
// that names the root, signed once a device is enrolled. A root a model
// client opens has the default.
// ---------------------------------------------------------------------------

#[test]
fn a_roots_budget_is_changed_by_the_human_signed_once_a_device_is_enrolled() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);

    // A model client opens a root with the default budgets, and may not set
    // others.
    let by_chat = id(&ok(k.handle_client(
        "chat",
        HumanRequest::OpenRoot {
            description: "Chat's work".into(),
            budgets: None,
        },
    )));
    let view = root_view(&mut k, by_chat);
    assert_eq!(
        (
            view.budget_spend_micros,
            view.budget_model_calls,
            view.budget_actions
        ),
        (10_000_000, 400, 400)
    );
    assert_eq!(view.client.as_deref(), Some("chat"));
    let message = refused(k.handle_client(
        "chat",
        HumanRequest::OpenRoot {
            description: "More".into(),
            budgets: Some(budgets(Some(1), None, None)),
        },
    ));
    assert!(message.contains("human's"), "{message}");
    let message = refused(k.handle_client(
        "chat",
        HumanRequest::SetRootBudget {
            goal: by_chat.to_string(),
            key: "budget.model_calls".into(),
            value: json!(1000),
        },
    ));
    assert!(message.contains("not open to a model client"), "{message}");
    let ev = events(&k);
    let refusals: Vec<_> = of_type(&ev, "client.refused")
        .into_iter()
        .map(|e| e.payload["operation"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(refusals, ["open_root", "set_root_budget"]);

    // The installation's default for new roots is a global policy.
    ok(k.handle_human(HumanRequest::SetPolicy {
        key: "open_root.budget.model_calls".into(),
        value: json!(50),
        pack: None,
        global: true,
    }));
    assert_eq!(root_view(&mut k, by_chat).budget_model_calls, 50);

    // Once a device is enrolled, an unsigned change is refused and logged;
    // a signed one holds the signature and names the root.
    let d = device();
    enrol(&mut k, &d);
    let root = open_root(&mut k, "Launch the game", None);
    let change = HumanRequest::SetRootBudget {
        goal: root.to_string(),
        key: "budget.actions".into(),
        value: json!(7),
    };
    let message = refused(k.handle_human(change.clone()));
    assert!(message.contains("must be signed"), "{message}");
    assert!(
        of_type(&events(&k), "authority.refused")
            .iter()
            .any(|e| e.payload["operation"] == "set_root_budget")
    );
    ok(signed(&mut k, change, &d));
    let ev = events(&k);
    let changed = of_type(&ev, "policy.changed").pop().unwrap();
    assert_eq!(changed.schema_version, 3);
    assert_eq!(changed.payload["goal"], root.to_string());
    assert_eq!(changed.payload["signed"]["device"], d.name);
    assert_eq!(root_view(&mut k, root).budget_actions, 7);

    // Opening with budgets sets policy too: signed, with them in the event.
    let open = HumanRequest::OpenRoot {
        description: "The expansion".into(),
        budgets: Some(budgets(Some(5_000_000), None, None)),
    };
    let message = refused(k.handle_human(open.clone()));
    assert!(message.contains("must be signed"), "{message}");
    let opened = id(&ok(signed(&mut k, open, &d)));
    let ev = events(&k);
    let e = of_type(&ev, "goal.submitted").pop().unwrap();
    assert_eq!(e.goal.unwrap().goal_id, opened);
    assert_eq!(e.payload["budgets"]["spend_micros"], 5_000_000);
    assert_eq!(e.payload["signed"]["device"], d.name);
    assert_eq!(root_view(&mut k, opened).budget_spend_micros, 5_000_000);
    // Opening with the defaults decides nothing, and needs no signature.
    open_root(&mut k, "Something small", None);
    // Every signature holds, each spent once (one statement, one event).
    ok(k.handle_human(HumanRequest::Verify));
}

// ---------------------------------------------------------------------------
// A model client files a goal under a root it submitted. Filing under any
// other root is refused, and the refusal is logged.
// ---------------------------------------------------------------------------

#[test]
fn a_model_client_files_only_under_a_root_it_opened() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let mine = id(&ok(k.handle_client(
        "chat",
        HumanRequest::OpenRoot {
            description: "Chat's work".into(),
            budgets: None,
        },
    )));
    let theirs = open_root(&mut k, "The owner's work", None);

    let filed = id(&ok(
        k.handle_client("chat", file(Some("notes"), mine, "Write the note"))
    ));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let e = of_type(&ev, "goal.submitted")
        .into_iter()
        .find(|e| e.goal.unwrap().goal_id == filed)
        .unwrap();
    assert_eq!(e.actor, chat());
    assert_eq!(root_view(&mut k, mine).goals, [filed.to_string()]);

    let message = refused(k.handle_client("chat", file(Some("notes"), theirs, "Sneak in")));
    assert!(message.contains("only under a root it opened"), "{message}");
    let refusal = of_type(&events(&k), "client.refused")
        .pop()
        .unwrap()
        .clone();
    assert_eq!(refusal.payload["operation"], "file_goal");
    assert_eq!(refusal.payload["subject"], theirs.to_string());
    assert!(root_view(&mut k, theirs).goals.is_empty());

    // Closing too: only its own.
    let message = refused(k.handle_client(
        "chat",
        HumanRequest::CloseRoot {
            goal: theirs.to_string(),
            reason: None,
        },
    ));
    assert!(message.contains("only a root it opened"), "{message}");
    ok(k.handle_client(
        "chat",
        HumanRequest::CloseRoot {
            goal: mine.to_string(),
            reason: Some("done".into()),
        },
    ));
    assert!(!root_view(&mut k, mine).open);
}

// ---------------------------------------------------------------------------
// A closed root takes no new goal, and the goals already under it run to
// their end.
// ---------------------------------------------------------------------------

#[test]
fn a_closed_root_takes_no_new_goal_and_its_goals_run_to_their_end() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Launch the game", None);
    let running = file_goal(&mut k, Some("notes"), root, "Write the press note");
    // Closed before the filed goal has run.
    let r = ok(k.handle_human(HumanRequest::CloseRoot {
        goal: root.to_string(),
        reason: Some("launched".into()),
    }));
    assert_eq!(r["closed"], root.to_string());
    let ev = events(&k);
    let closed = of_type(&ev, "goal.closed")[0];
    assert_eq!(closed.goal.unwrap().goal_id, root);
    assert_eq!(closed.payload["reason"], "launched");
    assert!(k.goal_finished(root), "a closed root is finished");

    let message = refused(k.handle_human(file(Some("notes"), root, "One more")));
    assert!(message.contains("closed"), "{message}");
    k.run_until_idle().unwrap();
    assert_eq!(result(&mut k, running)["goal"]["status"], "produced");
    let view = root_view(&mut k, root);
    assert!(!view.open);
    assert_eq!(view.goals, [running.to_string()]);
    assert_eq!(result(&mut k, root)["goal"]["status"], "closed");
    // Closed, not cancelled: a cancel is refused.
    let message = refused(k.handle_human(HumanRequest::CancelGoal {
        goal: root.to_string(),
        reason: "stop".into(),
    }));
    assert!(message.contains("closed, not cancelled"), "{message}");
}

// ---------------------------------------------------------------------------
// Reopening is refused to a model client. With a device enrolled, an
// unsigned reopening is refused. A reopening sets the root's budgets, and
// its spend from before the closing still counts in its total.
// ---------------------------------------------------------------------------

#[test]
fn only_the_human_reopens_signed_with_new_budgets_and_the_old_spend_counts() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let root = id(&ok(k.handle_client(
        "chat",
        HumanRequest::OpenRoot {
            description: "Chat's work".into(),
            budgets: None,
        },
    )));
    ok(k.handle_client("chat", file(Some("notes"), root, "Write the note")));
    k.run_until_idle().unwrap();
    ok(k.handle_client(
        "chat",
        HumanRequest::CloseRoot {
            goal: root.to_string(),
            reason: None,
        },
    ));
    let before = root_view(&mut k, root);
    assert_eq!(before.used_model_calls, 1);

    let reopen = HumanRequest::ReopenRoot {
        goal: root.to_string(),
        budgets: budgets(None, Some(1), None),
    };
    let message = refused(k.handle_client("chat", reopen.clone()));
    assert!(message.contains("not open to a model client"), "{message}");
    assert_eq!(
        of_type(&events(&k), "client.refused")[0].payload["operation"],
        "reopen_root"
    );

    let d = device();
    enrol(&mut k, &d);
    let message = refused(k.handle_human(reopen.clone()));
    assert!(message.contains("must be signed"), "{message}");
    assert!(!root_view(&mut k, root).open);

    ok(signed(&mut k, reopen, &d));
    let ev = events(&k);
    let e = of_type(&ev, "goal.reopened")[0];
    assert_eq!(e.goal.unwrap().goal_id, root);
    assert_eq!(e.payload["signed"]["device"], d.name);
    assert_eq!(
        e.payload["budgets"],
        json!({ "spend_micros": 10_000_000, "model_calls": 1, "actions": 400 }),
        "named ones set, the others kept"
    );
    let view = root_view(&mut k, root);
    assert!(view.open);
    assert_eq!(view.budget_model_calls, 1);
    assert_eq!(
        view.used_model_calls, 1,
        "the spend from before still counts"
    );

    // So the next goal filed under it is held at once.
    let next = id(&ok(
        k.handle_client("chat", file(Some("notes"), root, "Write another"))
    ));
    k.run_until_idle().unwrap();
    let held = holds(&mut k);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].goal.as_deref(), Some(next.to_string().as_str()));
    // Every signature holds, each spent once (one statement, one event).
    ok(k.handle_human(HumanRequest::Verify));
}

// ---------------------------------------------------------------------------
// What a goal under a root still open refers to is kept from expiring; once
// the root is closed, retention applies to it as to any finished goal
// (D-60, D-80).
// ---------------------------------------------------------------------------

#[test]
fn an_open_root_keeps_its_goals_results_from_expiring() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), plain_rules());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "Launch the game", None);
    let filed = file_goal(&mut k, Some("notes"), root, "Write the press note");
    k.run_until_idle().unwrap();
    assert!(k.goal_finished(filed));
    let retention = |k: &mut Kernel, days: u64| {
        ok(k.handle_human(HumanRequest::SetPolicy {
            key: "retention.days".into(),
            value: json!(days),
            pack: None,
            global: true,
        }))
    };
    // Expire everything not in use: the finished goal's result stays, since
    // its root is still open.
    retention(&mut k, 0);
    assert_eq!(result(&mut k, filed)["output"]["summary"], "a note");
    // Closed, it goes the way of any finished goal's.
    ok(k.handle_human(HumanRequest::CloseRoot {
        goal: root.to_string(),
        reason: None,
    }));
    retention(&mut k, 1);
    retention(&mut k, 0);
    assert!(
        result(&mut k, filed)["output"].is_null(),
        "{}",
        result(&mut k, filed)
    );
}
