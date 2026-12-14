//! D-108, part 3 (#75, of #72): the kernel's inner paths. Three paths inside
//! the kernel give one goal's work to other models: the earlier results a
//! role is listed and may load (D-79, D-81, D-86), a role's need, which the
//! orchestrator routes (D-48), and the learner, given a role's failed work
//! (FR-LRN-1). Replay sends a recorded input to another binding (FR-AUD-2).
//! Each is closed to a sensitive pack's content toward a hosted model, and
//! each is as today for packs that are not sensitive.
//!
//! Functional tests, written from the brief in #75 before the build. They
//! drive the kernel through the owner's channel (`handle_human`), as `byleave
//! run` does, read what each model was sent from the log (FR-AUD-1), and run
//! `byleave replay` against a running `byleave run`. They run the real
//! binaries, with scripted models. A kernel opens on Windows only (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test d108_inner_paths`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The installation: four packs, `health` and `finance` (sensitive) and
// `notes` and `errands` (not), each with one `writer`. Three model bindings
// on scripted models: `llama` and `gemma` behind an adapter that declares
// only `localhost` (local, #73), and `claude` behind one that declares a
// provider (hosted). A sensitive pack's roles are always on `llama`: the
// start refuses one on a hosted model (#73).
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

/// A request for an earlier goal's whole result. Not held to the schema: it
/// stands for a model that asks whatever the schema lists (#56).
fn ask(handle: &str) -> Value {
    json!({ "text": json!({ "goal_result": handle }).to_string(), "off_schema": true })
}

fn need(text: &str) -> String {
    json!({ "need": { "text": text } }).to_string()
}

fn route(goals: Value) -> String {
    work(json!({ "goals": goals }))
}

fn load(skill: &str) -> String {
    json!({ "skill": skill }).to_string()
}

fn verdict(passed: bool, reasons: &[&str]) -> String {
    work(json!({ "passed": passed, "reasons": reasons }))
}

/// The chatbot's reply, with the requests it makes.
fn reply(text: &str, requests: Value) -> String {
    work(json!({ "reply": text, "requests": requests }))
}

/// A rule matching `needle` that answers `text`.
fn on(needle: &str, text: String) -> Value {
    json!({ "when_contains": needle, "text": text })
}

/// A rule matching `needle` that answers with `rule`'s reply.
fn on_rule(needle: &str, mut rule: Value) -> Value {
    rule["when_contains"] = json!(needle);
    rule
}

const HEALTH: &str = "HEALTH-WRITER";
const FINANCE: &str = "FINANCE-WRITER";
const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-WRITER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";
const LEARNER: &str = "LEARNER-RULE";
const CHAT: &str = "CHATBOT-TALKS";

/// Words of a sensitive goal's work: no hosted model may be sent them.
const WORK_SUMMARY: &str = "SECRET-SUMMARY-8e2f";
const WORK_TEXT: &str = "SECRET-TEXT-4c1d";
/// The words a sensitive goal's model failed with.
const FAILURE: &str = "SECRET-FAILURE-e6f0";
/// Words of a goal that is not sensitive: given as today.
const PLAIN_SUMMARY: &str = "PLAIN-SUMMARY-3a3a";
const PLAIN_TEXT: &str = "PLAIN-TEXT-9b9b";

/// What the owner wrote as a sensitive goal's description: not content.
const DESCRIPTION: &str = "Look over my latest blood test";

/// What a role whose need is not met is told [default wording in #75].
const NEED_REFUSED: &str = "a sensitive pack's need goes only through a local orchestrator";

const OLD_STYLE: &str =
    "---\nname: style\ndescription: How to write notes\n---\nOLD-STYLE: write long notes.\n";
const NEW_STYLE: &str =
    "---\nname: style\ndescription: How to write notes\n---\nNEW-STYLE: write short notes.\n";

fn secret_work() -> String {
    work(json!({ "summary": WORK_SUMMARY, "text": WORK_TEXT }))
}

fn plain_work() -> String {
    work(json!({ "summary": PLAIN_SUMMARY, "text": PLAIN_TEXT }))
}

/// The learner's proposal, valid for the skill `style`.
fn proposal() -> String {
    work(json!({
        "skill": "style",
        "content": NEW_STYLE,
        "rationale": "Three notes failed for being too long."
    }))
}

struct Install {
    llama: Value,
    gemma: Value,
    claude: Value,
    /// The binding of the `notes` writer (`llama` unless set).
    notes_model: &'static str,
    orchestrator: Option<&'static str>,
    learner: Option<&'static str>,
    chatbot: Option<&'static str>,
    /// The binding of a `checker` of each pack's writer, if any.
    checkers: Option<&'static str>,
    /// Merged into the configuration's top level.
    extra: Value,
}

impl Install {
    fn new() -> Self {
        Self {
            llama: json!([]),
            gemma: json!([{ "text": work(json!({ "summary": "replayed on gemma" })) }]),
            claude: json!([{ "text": work(json!({ "summary": "replayed on claude" })) }]),
            notes_model: "llama",
            orchestrator: None,
            learner: None,
            chatbot: None,
            checkers: None,
            extra: json!({}),
        }
    }

    fn llama(mut self, rules: Value) -> Self {
        self.llama = rules;
        self
    }

    fn gemma(mut self, rules: Value) -> Self {
        self.gemma = rules;
        self
    }

    fn claude(mut self, rules: Value) -> Self {
        self.claude = rules;
        self
    }

    fn notes_on(mut self, binding: &'static str) -> Self {
        self.notes_model = binding;
        self
    }

    fn orchestrator(mut self, binding: &'static str) -> Self {
        self.orchestrator = Some(binding);
        self
    }

    fn learner(mut self, binding: &'static str) -> Self {
        self.learner = Some(binding);
        self
    }

    fn chatbot(mut self, binding: &'static str) -> Self {
        self.chatbot = Some(binding);
        self
    }

    fn checkers(mut self, binding: &'static str) -> Self {
        self.checkers = Some(binding);
        self
    }

    fn extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    /// Write the packs, the skill and `<root>/byleave.json`.
    fn write(&self, root: &Path) -> PathBuf {
        for (pack, marker, model) in [
            ("health", HEALTH, "llama"),
            ("finance", FINANCE, "llama"),
            ("notes", NOTES, self.notes_model),
            ("errands", ERRANDS, "llama"),
        ] {
            let mut roles = vec![json!({
                "name": "writer", "subscribes": ["goal.submitted"], "model": model,
                "instructions": marker, "skills": ["style"],
                "output_schema": { "type": "object", "required": ["summary"] }
            })];
            if let Some(k) = self.checkers {
                roles.push(json!({
                    "name": "checker", "checks": "writer", "model": k,
                    "instructions": format!("{marker}-CHECKER")
                }));
            }
            write_file(
                &root.join("packs").join(pack).join("pack.json"),
                &json!({
                    "format": 1, "name": pack, "version": "1.0.0",
                    "description": format!("The {pack} test pack."),
                    "roles": roles
                })
                .to_string(),
            );
        }
        write_file(
            &root.join("skills").join("style").join("SKILL.md"),
            OLD_STYLE,
        );
        let binding = |adapter: &str, model: &str, rules: &Value| {
            json!({
                "adapter": adapter,
                "settings": { "model": model, "rules": rules },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
                "context_tokens": 32000
            })
        };
        let mut cfg = json!({
            "packs": ["health", "finance", "notes", "errands"],
            "pack_dirs": ["packs"],
            "skill_dirs": ["skills"],
            "sensitive_packs": ["health", "finance"],
            "adapters": {
                "ollama": { "command": bin("byleave-model-scripted"),
                            "network": ["localhost:11434"] },
                "cloudy": { "command": bin("byleave-model-scripted"),
                            "network": ["api.anthropic.com:443"] }
            },
            "models": {
                "llama": binding("ollama", "scripted-llama", &self.llama),
                "gemma": binding("ollama", "scripted-gemma", &self.gemma),
                "claude": binding("cloudy", "scripted-claude", &self.claude)
            }
        });
        if let Some(m) = self.orchestrator {
            cfg["orchestrator"] = json!({ "model": m, "instructions": ORCH });
        }
        if let Some(m) = self.learner {
            cfg["learner"] = json!({ "model": m, "instructions": LEARNER, "after_failures": 3 });
        }
        if let Some(m) = self.chatbot {
            cfg["chatbot"] = json!({ "model": m, "instructions": CHAT });
        }
        for (key, v) in self.extra.as_object().unwrap() {
            cfg[key] = v.clone();
        }
        let path = root.join("byleave.json");
        write_file(&path, &cfg.to_string());
        path
    }
}

fn open(root: &Path, cfg: &Path) -> Kernel {
    let config = Config::load(cfg).unwrap_or_else(|e| panic!("config did not load: {e}"));
    Kernel::open(&root.join("data"), config, options())
        .unwrap_or_else(|e| panic!("kernel did not open: {e}"))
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

fn refused(r: HumanResponse) -> String {
    match r {
        HumanResponse::Error { message } => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

fn id(v: &Value) -> GoalId {
    v["goal"].as_str().unwrap().parse().unwrap()
}

/// The owner submits a goal (to `pack`, or to the orchestrator), and the
/// kernel runs until idle.
fn submit(k: &mut Kernel, pack: Option<&str>, description: &str) -> GoalId {
    let g = id(&ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: pack.map(str::to_owned),
    })));
    k.run_until_idle().unwrap();
    g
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

fn in_scope<'a>(events: &'a [Event], event_type: &str, scope: &str) -> Vec<&'a Event> {
    of_type(events, event_type)
        .into_iter()
        .filter(|e| e.scope.as_str() == scope)
        .collect()
}

fn of_goal<'a>(events: &'a [Event], event_type: &str, goal: GoalId) -> Vec<&'a Event> {
    events
        .iter()
        .filter(|e| e.event_type == event_type && e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

/// The request a `model.called` sent, as text.
fn request_text(k: &Kernel, call: &Event) -> String {
    let doc = k
        .log()
        .get_json(call.payload["request"].as_str().unwrap())
        .unwrap()
        .unwrap();
    doc["request"].to_string()
}

/// The text of each model call made for `goal`, in order.
fn calls(k: &Kernel, goal: GoalId) -> Vec<String> {
    let ev = events(k);
    of_goal(&ev, "model.called", goal)
        .into_iter()
        .map(|c| request_text(k, c))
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

/// The `result.loaded` events that carry `goal`'s content.
fn loaded_content_of(ev: &[Event], goal: GoalId) -> Vec<&Event> {
    of_type(ev, "result.loaded")
        .into_iter()
        .filter(|e| e.payload["goal"] == goal.to_string() && e.payload.get("content").is_some())
        .collect()
}

/// The goal submitted to `pack`, the first one.
fn goal_in(ev: &[Event], pack: &str) -> GoalId {
    in_scope(ev, "goal.submitted", pack)
        .first()
        .unwrap_or_else(|| panic!("no goal was submitted to `{pack}`"))
        .goal
        .unwrap()
        .goal_id
}

/// None of a sensitive goal's words, in what a hosted model was sent.
fn assert_no_content(text: &str) {
    for word in [WORK_SUMMARY, WORK_TEXT, FAILURE] {
        assert!(
            !text.contains(word),
            "`{word}` reached a hosted model: {text}"
        );
    }
}

/// A text as it appears inside a request's JSON.
fn escaped(text: &str) -> String {
    let s = Value::String(text.into()).to_string();
    s[1..s.len() - 1].to_owned()
}

/// The role was refused its request for `handle` and told why: a reason it
/// was given names the handle and says the goal is a sensitive pack's
/// [default in #75], and it is in the role's next call.
fn assert_told_refused(k: &Kernel, goal: GoalId, handle: &str) {
    let ev = events(k);
    let reasons: Vec<String> = of_goal(&ev, "role.output_rejected", goal)
        .iter()
        .flat_map(|e| e.payload["reasons"].as_array().cloned().unwrap_or_default())
        .filter_map(|r| r.as_str().map(str::to_owned))
        .collect();
    let why = reasons
        .iter()
        .find(|r| r.contains(&format!("`{handle}`")) && r.contains("sensitive"))
        .unwrap_or_else(|| panic!("no reason names `{handle}` as sensitive: {reasons:?}"));
    let sent = calls(k, goal);
    assert!(sent.len() >= 2, "the role was not invoked again: {sent:#?}");
    assert!(
        sent[1].contains(&escaped(why)),
        "the role was not told {why:?}: {}",
        sent[1]
    );
}

// ---------------------------------------------------------------------------
// Earlier results (D-79, D-81, D-86): a hosted role is listed a sensitive
// earlier goal without its text, and may not load it; a local one is listed
// it and loads it, as today.
// ---------------------------------------------------------------------------

/// Done when: "Earlier results, hosted: a hosted role, in a goal under the
/// same open root as a completed sensitive goal, is listed that goal with its
/// outcome and no text of its result."
/// Behavior: "A sensitive earlier goal shown to a hosted role → its handle,
/// its pack, `completed` or `failed`, and its description; no outcome text
/// [default]."
#[test]
fn a_hosted_role_is_listed_a_sensitive_earlier_goal_with_its_outcome_and_no_text() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([on(HEALTH, secret_work())]))
        .claude(json!([on(NOTES, work(json!({ "summary": "planned" })))]))
        .notes_on("claude")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let blood = file(&mut k, Some("health"), root, DESCRIPTION);
    assert_eq!(status_of(&mut k, blood), "produced");
    let plan = file(&mut k, Some("notes"), root, "Plan the week");

    let sent = calls(&k, plan);
    assert!(!sent.is_empty(), "the hosted role was not invoked");
    for expected in [
        r#"\"handle\":\"e1\""#,
        r#"\"pack\":\"health\""#,
        r#"\"outcome\":\"completed\""#,
        DESCRIPTION,
    ] {
        assert!(
            sent[0].contains(expected),
            "missing {expected:?} in {}",
            sent[0]
        );
    }
    for call in &sent {
        assert_no_content(call);
    }
}

/// Done when: "Its request to load that result is refused, and the role is
/// told why."
#[test]
fn a_hosted_roles_request_for_a_sensitive_earlier_result_is_refused_and_it_is_told_why() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([on(HEALTH, secret_work())]))
        .claude(json!([
            on(WORK_TEXT, work(json!({ "summary": "it leaked" }))),
            on_rule(NOTES, ask("e1"))
        ]))
        .notes_on("claude")
        .extra(json!({ "max_attempts": 2 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let blood = file(&mut k, Some("health"), root, DESCRIPTION);
    assert_eq!(status_of(&mut k, blood), "produced");
    let plan = file(&mut k, Some("notes"), root, "Plan the week");

    assert!(
        loaded_content_of(&events(&k), blood).is_empty(),
        "the sensitive result was loaded for a hosted role"
    );
    for call in calls(&k, plan) {
        assert_no_content(&call);
    }
    assert_told_refused(&k, plan, "e1");
}

/// Done when: "Earlier results, local: a local role in the same place is
/// listed it as today, and loads it."
#[test]
fn a_local_role_is_listed_a_sensitive_earlier_goal_and_loads_it_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([
            on(WORK_TEXT, work(json!({ "summary": "planned" }))),
            on_rule(ERRANDS, ask("e1")),
            on(HEALTH, secret_work())
        ]))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let blood = file(&mut k, Some("health"), root, DESCRIPTION);
    let plan = file(&mut k, Some("errands"), root, "Plan the week");

    let sent = calls(&k, plan);
    assert_eq!(sent.len(), 2, "{sent:#?}");
    assert!(sent[0].contains(r#"\"handle\":\"e1\""#), "{}", sent[0]);
    assert!(sent[0].contains(WORK_SUMMARY), "{}", sent[0]);
    assert_eq!(loaded_content_of(&events(&k), blood).len(), 1);
    assert!(sent[1].contains(WORK_TEXT), "{}", sent[1]);
    assert_eq!(status_of(&mut k, plan), "produced");
}

/// Behavior: "A sensitive earlier goal shown to a hosted role → ...
/// `completed` or `failed` ...; no outcome text [default]": a failed one is
/// listed failed, without its reason.
#[test]
fn a_hosted_role_is_listed_a_failed_sensitive_earlier_goal_as_failed_with_no_reason() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([{ "when_contains": HEALTH, "error": FAILURE }]))
        .claude(json!([on(NOTES, work(json!({ "summary": "planned" })))]))
        .notes_on("claude")
        .extra(json!({ "max_attempts": 1 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let blood = file(&mut k, Some("health"), root, DESCRIPTION);
    assert_eq!(status_of(&mut k, blood), "failed");
    let plan = file(&mut k, Some("notes"), root, "Plan the week");

    let sent = calls(&k, plan);
    assert!(!sent.is_empty(), "the hosted role was not invoked");
    for expected in [
        r#"\"handle\":\"e1\""#,
        r#"\"pack\":\"health\""#,
        r#"\"outcome\":\"failed\""#,
        DESCRIPTION,
    ] {
        assert!(
            sent[0].contains(expected),
            "missing {expected:?} in {}",
            sent[0]
        );
    }
    for call in &sent {
        assert_no_content(call);
    }
}

/// Done when: "Packs that are not sensitive: every path is as today": a
/// hosted role is listed an earlier goal that is not sensitive with its
/// summary, and loads it.
#[test]
fn a_hosted_role_is_listed_an_earlier_goal_not_sensitive_and_loads_it_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([on(ERRANDS, plain_work())]))
        .claude(json!([
            on(PLAIN_TEXT, work(json!({ "summary": "planned" }))),
            on_rule(NOTES, ask("e1"))
        ]))
        .notes_on("claude")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let errand = file(&mut k, Some("errands"), root, "Plan the errands");
    let plan = file(&mut k, Some("notes"), root, "Plan the week");

    let sent = calls(&k, plan);
    assert_eq!(sent.len(), 2, "{sent:#?}");
    assert!(sent[0].contains(PLAIN_SUMMARY), "{}", sent[0]);
    assert_eq!(loaded_content_of(&events(&k), errand).len(), 1);
    assert!(sent[1].contains(PLAIN_TEXT), "{}", sent[1]);
    assert_eq!(status_of(&mut k, plan), "produced");
}

/// Behavior: "An earlier goal is sensitive when its pack is in
/// `sensitive_packs`": of the goals the orchestrator routed for an earlier
/// request, the one in a sensitive pack is listed to a hosted role without
/// its text, the other with it.
#[test]
fn a_routed_earlier_goal_is_listed_by_its_own_packs_mark() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([
            on(
                ORCH,
                route(json!([
                    { "pack": "health", "description": DESCRIPTION },
                    { "pack": "errands", "description": "Plan the errands" }
                ]))
            ),
            on(HEALTH, secret_work()),
            on(ERRANDS, plain_work())
        ]))
        .claude(json!([on(NOTES, work(json!({ "summary": "planned" })))]))
        .notes_on("claude")
        .orchestrator("llama")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let root = open_root(&mut k, "My year");
    let request = file(&mut k, None, root, "Get my week in order");
    assert_eq!(status_of(&mut k, request), "completed");
    let plan = file(&mut k, Some("notes"), root, "Plan the week");

    let sent = calls(&k, plan);
    assert!(!sent.is_empty(), "the hosted role was not invoked");
    for expected in [
        r#"\"handle\":\"e1.1\""#,
        r#"\"handle\":\"e1.2\""#,
        DESCRIPTION,
        PLAIN_SUMMARY,
    ] {
        assert!(
            sent[0].contains(expected),
            "missing {expected:?} in {}",
            sent[0]
        );
    }
    assert_no_content(&sent[0]);
}

/// Done when: "Earlier results, hosted" through the other path the brief
/// names (D-86): a hosted role in a routed goal that comes after a sensitive
/// goal is given no text of its result, and its request for it is refused,
/// with the reason.
#[test]
fn a_hosted_role_after_a_sensitive_routed_goal_is_given_none_of_it_and_refused_it() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([
            on(
                ORCH,
                route(json!([
                    { "id": "blood", "pack": "health", "description": DESCRIPTION },
                    { "pack": "notes", "description": "Plan the week", "after": ["blood"] }
                ]))
            ),
            on(HEALTH, secret_work())
        ]))
        .claude(json!([
            on(WORK_TEXT, work(json!({ "summary": "it leaked" }))),
            on_rule(NOTES, ask("b1"))
        ]))
        .notes_on("claude")
        .orchestrator("llama")
        .extra(json!({ "max_attempts": 2 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, None, "Get my week in order");
    let ev = events(&k);
    let blood = goal_in(&ev, "health");
    let plan = goal_in(&ev, "notes");

    let sent = calls(&k, plan);
    assert!(!sent.is_empty(), "the hosted role was not invoked");
    for call in &sent {
        assert_no_content(call);
    }
    assert!(loaded_content_of(&ev, blood).is_empty());
    assert_told_refused(&k, plan, "b1");
}

/// Done when: "Earlier results, local ... as today" through the same path: a
/// local role after a sensitive routed goal is given its result.
#[test]
fn a_local_role_after_a_sensitive_routed_goal_is_given_its_result_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(json!([
            on(
                ORCH,
                route(json!([
                    { "id": "blood", "pack": "health", "description": DESCRIPTION },
                    { "pack": "errands", "description": "Plan the week", "after": ["blood"] }
                ]))
            ),
            on(ERRANDS, work(json!({ "summary": "planned" }))),
            on(HEALTH, secret_work())
        ]))
        .orchestrator("llama")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, None, "Get my week in order");
    let plan = goal_in(&events(&k), "errands");
    let sent = calls(&k, plan);
    assert!(!sent.is_empty(), "the local role was not invoked");
    assert!(sent[0].contains(WORK_TEXT), "{}", sent[0]);
}

// ---------------------------------------------------------------------------
// Needs (D-48): a sensitive role's need goes only through a local
// orchestrator, and only to sensitive packs.
// ---------------------------------------------------------------------------

/// The writers' rules for needs. `health` needs the lab's hours, routed to
/// `targets`; `notes` needs a slot, routed to `errands`. A role resumed says
/// whether its need was met; a goal routed for a need (its description
/// holds `ROUTED-GOAL`), and every other writer, hands in work.
fn need_rules(targets: Value) -> Value {
    json!([
        on(
            "It was met.",
            work(json!({ "summary": "with what it needed" }))
        ),
        on("It was not met.", work(json!({ "summary": "without it" }))),
        on("ROUTED-GOAL", work(json!({ "summary": "open at nine" }))),
        on(FINANCE, work(json!({ "summary": "open at nine" }))),
        on(ERRANDS, work(json!({ "summary": "Saturday at ten" }))),
        on("NEED-LAB", route(targets)),
        on(
            "NEED-SLOT",
            route(json!([
                { "pack": "errands", "description": "Find a free slot" }
            ]))
        ),
        on(HEALTH, need("NEED-LAB: the lab's opening hours")),
        on(NOTES, need("NEED-SLOT: a free slot on Saturday"))
    ])
}

fn to_finance() -> Value {
    json!([{ "pack": "finance", "description": "ROUTED-GOAL: find the lab's hours" }])
}

/// Done when: "Needs, hosted orchestrator: a sensitive role's need with a
/// hosted orchestrator is not met, and the role is told why (the need's
/// outcome, D-48). The orchestrator is not invoked on it."
#[test]
fn a_sensitive_roles_need_with_a_hosted_orchestrator_is_not_met_and_the_orchestrator_is_not_invoked()
 {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(to_finance()))
        .claude(need_rules(to_finance()))
        .orchestrator("claude")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("health"), "Book the blood test");
    let ev = events(&k);

    assert_eq!(in_scope(&ev, "task.blocked", "health").len(), 1);
    assert!(
        in_scope(&ev, "role.invoked", "orchestrator").is_empty(),
        "the hosted orchestrator was invoked on a sensitive need"
    );
    assert!(in_scope(&ev, "goal.submitted", "finance").is_empty());
    let resumed = in_scope(&ev, "task.resumed", "health");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].payload["met"], false);
    // The role was told, and carried on without it.
    let sent = calls(&k, goal);
    let last = sent.last().unwrap();
    assert!(last.contains("It was not met."), "{last}");
    let r = ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }));
    assert_eq!(r["output"]["summary"], "without it", "{r}");
}

/// What the user sees: "A role's need not met: the role is told "a
/// sensitive pack's need goes only through a local orchestrator" [default
/// wording]."
#[test]
fn a_sensitive_roles_unmet_need_is_told_it_goes_only_through_a_local_orchestrator() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(to_finance()))
        .claude(need_rules(to_finance()))
        .orchestrator("claude")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("health"), "Book the blood test");
    let ev = events(&k);
    let resumed = in_scope(&ev, "task.resumed", "health");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].payload["reason"], NEED_REFUSED);
    let sent = calls(&k, goal);
    assert!(
        sent.last().unwrap().contains(NEED_REFUSED),
        "{}",
        sent.last().unwrap()
    );
}

/// Done when: "Packs that are not sensitive: every path is as today": a
/// need of a pack that is not sensitive goes to the hosted orchestrator and
/// is routed.
#[test]
fn a_need_not_sensitive_with_a_hosted_orchestrator_is_routed_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(to_finance()))
        .claude(need_rules(to_finance()))
        .orchestrator("claude")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("notes"), "Write the invitation");
    let ev = events(&k);
    assert_eq!(in_scope(&ev, "role.invoked", "orchestrator").len(), 1);
    assert_eq!(in_scope(&ev, "goal.submitted", "errands").len(), 1);
    let resumed = in_scope(&ev, "task.resumed", "notes");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].payload["met"], true);
    let r = ok(k.handle_human(HumanRequest::GoalResult {
        goal: goal.to_string(),
    }));
    assert_eq!(r["output"]["summary"], "with what it needed", "{r}");
}

/// Done when: "Needs, local orchestrator: the need is routed. ... One that
/// sends it to a sensitive pack is carried out."
#[test]
fn a_sensitive_need_routed_by_a_local_orchestrator_to_a_sensitive_pack_is_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(to_finance()))
        .orchestrator("llama")
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, Some("health"), "Book the blood test");
    let ev = events(&k);
    assert_eq!(in_scope(&ev, "role.invoked", "orchestrator").len(), 1);
    assert_eq!(of_type(&ev, "goals.routed").len(), 1);
    let sub = in_scope(&ev, "goal.submitted", "finance");
    assert_eq!(sub.len(), 1);
    assert_eq!(sub[0].payload["parent"], goal.to_string());
    let resumed = in_scope(&ev, "task.resumed", "health");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0].payload["met"], true);
}

/// Done when: "A routing that sends it to a pack that is not sensitive is
/// refused (the routing's errors, as `route_errors` gives today)."
#[test]
fn a_sensitive_need_routed_to_a_pack_not_sensitive_is_refused_as_an_invalid_routing() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(json!([
            { "pack": "notes", "description": "ROUTED-GOAL: find the lab's hours" }
        ])))
        .orchestrator("llama")
        .extra(json!({ "max_attempts": 1 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Book the blood test");
    let ev = events(&k);
    assert!(!in_scope(&ev, "role.invoked", "orchestrator").is_empty());
    assert!(
        !in_scope(&ev, "role.output_rejected", "orchestrator").is_empty(),
        "the routing was not refused"
    );
    assert!(of_type(&ev, "goals.routed").is_empty());
    assert!(in_scope(&ev, "goal.submitted", "notes").is_empty());
}

/// Behavior: "A local orchestrator routing a sensitive need to several
/// packs, one of them not sensitive → the whole routing is refused, as any
/// invalid routing is today."
#[test]
fn a_sensitive_need_routed_to_several_packs_one_not_sensitive_is_refused_whole() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new()
        .llama(need_rules(json!([
            { "pack": "finance", "description": "ROUTED-GOAL: find the lab's hours" },
            { "pack": "notes", "description": "ROUTED-GOAL: note the lab's hours" }
        ])))
        .orchestrator("llama")
        .extra(json!({ "max_attempts": 1 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Book the blood test");
    let ev = events(&k);
    assert!(
        !in_scope(&ev, "role.output_rejected", "orchestrator").is_empty(),
        "the routing was not refused"
    );
    assert!(of_type(&ev, "goals.routed").is_empty());
    assert!(in_scope(&ev, "goal.submitted", "finance").is_empty());
    assert!(in_scope(&ev, "goal.submitted", "notes").is_empty());
}

/// #72's edge case: "A sensitive role's need, with no orchestrator → Not
/// met, as today with no orchestrator": it is answered as a need of a pack
/// that is not sensitive is.
#[test]
fn a_sensitive_roles_need_with_no_orchestrator_is_answered_as_today() {
    let dir = tempfile::tempdir().unwrap();
    // With no orchestrator a need is not in the schema: these stand for a
    // model that proposes one anyway. Both needs have the same text.
    let needs = |marker: &str| json!({ "when_contains": marker, "off_schema": true, "text": need("NEED: a slot") });
    let cfg = Install::new()
        .llama(json!([
            on("It was not met.", work(json!({ "summary": "without it" }))),
            needs(HEALTH),
            needs(NOTES)
        ]))
        .extra(json!({ "max_attempts": 1 }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let sensitive = submit(&mut k, Some("health"), "Book the blood test");
    let plain = submit(&mut k, Some("notes"), "Write the invitation");
    let ev = events(&k);
    let reasons = |g: GoalId| -> Vec<Value> {
        of_goal(&ev, "role.output_rejected", g)
            .iter()
            .map(|e| e.payload["reasons"].clone())
            .collect()
    };
    assert_eq!(reasons(sensitive), reasons(plain));
    let resumed = |pack: &str| -> Vec<Value> {
        in_scope(&ev, "task.resumed", pack)
            .iter()
            .map(|e| json!([e.payload["met"], e.payload["reason"]]))
            .collect()
    };
    assert_eq!(resumed("health"), resumed("notes"));
    assert_eq!(status_of(&mut k, sensitive), status_of(&mut k, plain));
    assert!(in_scope(&ev, "goal.submitted", "finance").is_empty());
}

// ---------------------------------------------------------------------------
// The learner (FR-LRN-1): a hosted learner is not woken by a sensitive
// pack's failures; they still count.
// ---------------------------------------------------------------------------

/// Each writer loads `style` and writes by it; each checker, on `gemma`,
/// fails every work. The learner, on `learner`, proposes a new `style`.
fn learning(learner: &'static str) -> Install {
    let learner_rules = json!([on(LEARNER, proposal())]);
    let gemma = json!([
        on(LEARNER, proposal()),
        { "text": verdict(false, &["the note is too long"]) }
    ]);
    Install::new()
        .llama(json!([
            on("OLD-STYLE", work(json!({ "summary": "WORK-A" }))),
            { "text": load("style") }
        ]))
        .gemma(gemma)
        .claude(learner_rules)
        .checkers("gemma")
        .learner(learner)
}

/// Done when: "The learner, hosted: a hosted learner is not woken by a
/// sensitive pack's failures. The failures are counted, and no learner goal
/// is submitted."
#[test]
fn a_hosted_learner_is_not_woken_by_a_sensitive_packs_failures() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning("claude").write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Write a health note");
    let ev = events(&k);
    assert_eq!(
        in_scope(&ev, "check.failed", "health").len(),
        3,
        "the failures were not all logged"
    );
    assert!(
        in_scope(&ev, "goal.submitted", "learner").is_empty(),
        "a learner goal was submitted to the hosted learner"
    );
    assert!(in_scope(&ev, "role.invoked", "learner").is_empty());
}

/// Non-goal: "Do not drop a sensitive pack's failures from the counts the
/// learner keeps. Only the waking changes." The failures a hosted learner
/// was not woken by are counted: once the learner is local, it is woken
/// with them (on start, as the kernel catches up on any hook it has not
/// handled, or on the next failure: the brief does not say which).
#[test]
fn a_sensitive_packs_failures_still_count_once_the_learner_is_local() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning("claude").write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Write a health note");
    let first: Vec<String> = in_scope(&events(&k), "check.failed", "health")
        .iter()
        .map(|e| e.id.to_string())
        .collect();
    assert_eq!(first.len(), 3);
    drop(k);

    edit_config(&cfg, |c| c["learner"]["model"] = json!("gemma"));
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Write another health note");
    let ev = events(&k);
    let learn = in_scope(&ev, "goal.submitted", "learner");
    assert!(!learn.is_empty(), "the local learner was not woken");
    assert_eq!(learn[0].payload["learn"]["pack"], "health");
    let given: Vec<&str> = learn[0].payload["learn"]["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["event"].as_str().unwrap())
        .collect();
    for f in &first {
        assert!(given.contains(&f.as_str()), "failure {f} was dropped");
    }
}

/// Done when: "The learner, local: a local learner is woken as today."
#[test]
fn a_local_learner_is_woken_by_a_sensitive_packs_failures_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning("gemma").write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("health"), "Write a health note");
    let ev = events(&k);
    let learn = in_scope(&ev, "goal.submitted", "learner");
    assert_eq!(learn.len(), 1);
    assert_eq!(learn[0].payload["learn"]["pack"], "health");
    assert_eq!(
        learn[0].payload["learn"]["failures"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(of_type(&ev, "knowledge.proposed").len(), 1);
}

/// Done when: "Packs that are not sensitive: every path is as today": a
/// hosted learner is woken by a pack that is not sensitive.
#[test]
fn a_hosted_learner_is_woken_by_failures_not_sensitive_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = learning("claude").write(dir.path());
    let mut k = open(dir.path(), &cfg);
    submit(&mut k, Some("notes"), "Write a note");
    let ev = events(&k);
    let learn = in_scope(&ev, "goal.submitted", "learner");
    assert_eq!(learn.len(), 1);
    assert_eq!(learn[0].payload["learn"]["pack"], "notes");
    assert_eq!(of_type(&ev, "knowledge.proposed").len(), 1);
}

// ---------------------------------------------------------------------------
// Replay (FR-AUD-2): a sensitive pack's invocation is replayed only on a
// local binding, or on its recorded responses.
// ---------------------------------------------------------------------------

fn replay(k: &mut Kernel, invocation: &Event, model: Option<&str>) -> HumanResponse {
    k.handle_human(HumanRequest::Replay {
        invocation: invocation.id.to_string(),
        model: model.map(str::to_owned),
    })
}

/// An installation where `health` and `notes` have each run one goal; the
/// kernel, and each goal's writer invocation.
fn replay_setup(root: &Path) -> (Kernel, Event, Event) {
    let cfg = Install::new()
        .llama(json!([on(HEALTH, secret_work()), on(NOTES, plain_work())]))
        .write(root);
    let mut k = open(root, &cfg);
    let blood = submit(&mut k, Some("health"), DESCRIPTION);
    let note = submit(&mut k, Some("notes"), "Write a note");
    let ev = events(&k);
    let health = of_goal(&ev, "role.invoked", blood)[0].clone();
    let notes = of_goal(&ev, "role.invoked", note)[0].clone();
    (k, health, notes)
}

/// Done when: "Replay: `byleave replay INVOCATION --model B` of a sensitive
/// pack's invocation, with B hosted, is refused, naming B."
#[test]
fn replaying_a_sensitive_invocation_on_a_hosted_binding_is_refused_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, health, _) = replay_setup(dir.path());
    let before = of_type(&events(&k), "replay.finished").len();
    let msg = refused(replay(&mut k, &health, Some("claude")));
    assert!(msg.contains("claude"), "{msg}");
    assert_eq!(of_type(&events(&k), "replay.finished").len(), before);
}

/// Done when: "With B local, it runs."
#[test]
fn replaying_a_sensitive_invocation_on_a_local_binding_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, health, _) = replay_setup(dir.path());
    let r = ok(replay(&mut k, &health, Some("gemma")));
    assert_eq!(r["model"], "gemma", "{r}");
    assert_eq!(r["proposal"]["work"]["summary"], "replayed on gemma", "{r}");
}

/// Done when: "With no `--model` (recorded responses), it runs."
#[test]
fn replaying_a_sensitive_invocation_on_its_recorded_responses_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, health, _) = replay_setup(dir.path());
    let r = ok(replay(&mut k, &health, None));
    assert_eq!(r["identical"], true, "{r}");
}

/// Done when: "Packs that are not sensitive: every path is as today": an
/// invocation of a pack that is not sensitive replays on a hosted binding.
#[test]
fn replaying_an_invocation_not_sensitive_on_a_hosted_binding_runs_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _, notes) = replay_setup(dir.path());
    let r = ok(replay(&mut k, &notes, Some("claude")));
    assert_eq!(r["model"], "claude", "{r}");
    assert_eq!(
        r["proposal"]["work"]["summary"], "replayed on claude",
        "{r}"
    );
}

/// The chatbot, on the local `gemma`, submits a goal to `health` on the
/// owner's word and is told its result when it ends. The kernel, the
/// chatbot's first invocation (on the owner's words) and its goal-end one.
fn chatbot_setup(root: &Path) -> (Kernel, Event, Event) {
    let submit = json!({ "op": "submit_goal", "description": DESCRIPTION, "pack": "health" });
    let cfg = Install::new()
        .llama(json!([on(HEALTH, secret_work())]))
        .gemma(json!([
            on(DESCRIPTION, reply("Your goal ended.", json!([]))),
            on("SUBMIT-IT", reply("On it.", json!([submit])))
        ]))
        .claude(json!([{ "text": reply("Hello.", json!([])) }]))
        .chatbot("gemma")
        .write(root);
    let mut k = open(root, &cfg);
    ok(k.handle_human(HumanRequest::Say {
        text: "SUBMIT-IT please".into(),
    }));
    k.run_until_idle().unwrap();
    let ev = events(&k);
    let invoked = in_scope(&ev, "role.invoked", "chatbot");
    let told = in_scope(&ev, "chat.goal_finished", "chatbot");
    assert_eq!(told.len(), 1, "the chatbot was told its goal ended");
    let end = invoked
        .iter()
        .find(|e| e.caused_by == Some(told[0].id))
        .expect("the chatbot was invoked on the goal's end");
    // Its input held the sensitive result: the chatbot is local (FR-SENS-4).
    let started = ev
        .iter()
        .find(|e| e.event_type == "role.started" && e.caused_by == Some(end.id))
        .expect("the goal-end turn started");
    let input = k
        .log()
        .get_json(started.payload["input"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(input.to_string().contains(WORK_TEXT), "{input}");
    let (first, end) = (invoked[0].clone(), (*end).clone());
    (k, first, end)
}

/// Behavior: "A replay of the chatbot's own invocation holding sensitive
/// content (with a local chatbot) against a hosted binding → refused
/// [default]: its input held a sensitive result."
#[test]
fn replaying_a_local_chatbots_turn_that_held_a_sensitive_result_on_a_hosted_binding_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _, end) = chatbot_setup(dir.path());
    let msg = refused(replay(&mut k, &end, Some("claude")));
    assert!(msg.contains("claude"), "{msg}");
}

/// Beside it: the chatbot's turn that held nothing sensitive replays on the
/// hosted binding, as today.
#[test]
fn replaying_a_chatbots_turn_that_held_nothing_sensitive_on_a_hosted_binding_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, first, _) = chatbot_setup(dir.path());
    let r = ok(replay(&mut k, &first, Some("claude")));
    assert_eq!(r["model"], "claude", "{r}");
}

/// A kernel the test started, stopped when the test ends, passed or failed:
/// one left running would outlive the test run.
struct Stopped(std::process::Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start `byleave run` on `<root>/data`, waiting until its channel answers.
fn byleave_run(root: &Path, cfg: &Path) -> Stopped {
    let data = root.join("data");
    let mut kernel = Stopped(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(&data)
            .arg("--config")
            .arg(cfg)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(&data).is_err() {
        if let Ok(Some(status)) = kernel.0.try_wait() {
            let mut err = String::new();
            use std::io::Read;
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

/// What the user sees: "`byleave replay`: refused with "invocation X is a
/// sensitive pack's: replay it on a local binding, not `B`" [default
/// wording]."
#[test]
fn byleave_replay_refuses_a_sensitive_invocation_on_a_hosted_binding_in_words() {
    let dir = tempfile::tempdir().unwrap();
    let (k, health, notes) = replay_setup(dir.path());
    drop(k);
    let cfg = dir.path().join("byleave.json");
    let kernel = byleave_run(dir.path(), &cfg);
    let replay_cli = |invocation: &Event| {
        Command::new(bin("byleave"))
            .args(["replay", "--data"])
            .arg(dir.path().join("data"))
            .arg(invocation.id.to_string())
            .args(["--model", "claude"])
            .output()
            .unwrap()
    };
    let out = replay_cli(&health);
    let plain = replay_cli(&notes);
    drop(kernel);

    assert!(!out.status.success(), "the replay ran");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let expected = format!(
        "invocation {} is a sensitive pack's: replay it on a local binding, not `claude`",
        health.id
    );
    assert!(stderr.contains(&expected), "{stderr}");
    // The same command on an invocation that is not sensitive runs.
    assert!(
        plain.status.success(),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
}
