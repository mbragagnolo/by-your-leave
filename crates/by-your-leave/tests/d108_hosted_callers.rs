//! D-108, part 2 (#74, of #72): what hosted models are told of a sensitive
//! pack's goals. A model client on the client channel (always hosted) and a
//! chatbot bound to a hosted model are told a sensitive goal's id, pack,
//! status and description, and none of its content: no result, no failure
//! reason, no raw events, no escalation's words or arguments. A chatbot
//! bound to a local model is told everything, as today (FR-SENS-3,
//! FR-SENS-4, FR-MCP-7). The owner still sees everything.
//!
//! Functional tests, written from the brief in #74 before the build. They
//! drive the kernel's client channel entry (`Kernel::handle_client`, which
//! the channel calls once it knows the caller), the hosted chatbot through
//! the owner's `Say`, and `byleave-mcp` against a running `byleave run`.
//! They run the real binaries, with scripted models. A kernel opens on
//! Windows only (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test d108_hosted_callers`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Actor, Event, EventLog};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The installation: two packs, `health` (sensitive) and `notes` (not), each
// with a `writer` on the local binding `m` and a `checker` of it on the
// local binding `k`; a model client `chat` on the test's own account; and,
// where a test wants one, the chatbot on the binding `c`, hosted or local.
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
        for p in [
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-tool-scripted",
            "by-your-leave-mcp",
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

fn verdict(passed: bool, reasons: &[&str]) -> String {
    work(json!({ "passed": passed, "reasons": reasons }))
}

/// The chatbot's reply, with the requests it makes.
fn reply(text: &str, requests: Value) -> String {
    work(json!({ "reply": text, "requests": requests }))
}

const HEALTH_WRITER: &str = "HEALTH-WRITER";
const NOTES_WRITER: &str = "NOTES-WRITER";
const HEALTH_CHECKER: &str = "HEALTH-CHECKER";
const NOTES_CHECKER: &str = "NOTES-CHECKER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";
const CHAT: &str = "CHATBOT-TALKS";

/// Words of the work a writer hands in: content no hosted caller may read
/// of a sensitive goal.
const WORK_SUMMARY: &str = "SECRET-SUMMARY-8e2f";
const WORK_TEXT: &str = "SECRET-TEXT-4c1d";
/// Words of an action's arguments, a role's question, a checker's reasons
/// and a model's failure, the same.
const ARGUMENT: &str = "SECRET-ARGUMENT-71aa";
const QUESTION: &str = "SECRET-QUESTION-0b9c";
const REASON: &str = "SECRET-REASON-5d3e";
const FAILURE: &str = "SECRET-FAILURE-e6f0";

/// What the owner or the chatbot writes as a goal's description: not
/// content, and kept for every caller.
const DESCRIPTION: &str = "Look over my latest blood test";

/// The fixed text a hosted caller is shown for a sensitive escalation's
/// question [default in #74].
const FIXED_QUESTION: &str = "A sensitive pack's escalation: read it on the dashboard.";

/// The writer's work, with the secret words.
fn secret_work() -> String {
    work(json!({ "summary": WORK_SUMMARY, "text": WORK_TEXT }))
}

fn proposes_action() -> String {
    json!({ "action": { "tool": "t.publish", "arguments": { "text": ARGUMENT } } }).to_string()
}

fn asks_question() -> String {
    json!({ "question": { "text": QUESTION, "options": ["yes", "no"] } }).to_string()
}

/// Both writers hand in the secret work; both checkers pass it.
fn writers_work() -> Value {
    json!([
        { "when_contains": ORCH, "text": work(json!({ "goals": [
            { "pack": "health", "description": DESCRIPTION }
        ] })) },
        { "when_contains": HEALTH_WRITER, "text": secret_work() },
        { "when_contains": NOTES_WRITER, "text": secret_work() }
    ])
}

/// The writers answer `health` with `health` and `notes` with `notes`.
fn writers(health: String, notes: String) -> Value {
    json!([
        { "when_contains": HEALTH_WRITER, "text": health },
        { "when_contains": NOTES_WRITER, "text": notes }
    ])
}

/// Both writers' model calls fail, with the secret words as the error.
fn writers_fail() -> Value {
    json!([
        { "when_contains": HEALTH_WRITER, "error": FAILURE },
        { "when_contains": NOTES_WRITER, "error": FAILURE }
    ])
}

fn checkers_pass() -> Value {
    json!([{ "text": verdict(true, &[]) }])
}

#[derive(Clone, Copy, PartialEq)]
enum Bot {
    None,
    Hosted,
    Local,
}

struct Install {
    /// The rules of the binding `m` (both writers, and the orchestrator).
    m: Value,
    /// The rules of the binding `k` (both checkers).
    k: Value,
    bot: Bot,
    /// The chatbot's rules, on the binding `c`.
    chat: Value,
    /// Merged into the configuration's top level.
    extra: Value,
}

impl Install {
    fn new(m: Value) -> Self {
        Self {
            m,
            k: checkers_pass(),
            bot: Bot::None,
            chat: json!([]),
            extra: json!({}),
        }
    }

    fn bot(mut self, bot: Bot, chat: Value) -> Self {
        self.bot = bot;
        self.chat = chat;
        self
    }

    fn checkers(mut self, k: Value) -> Self {
        self.k = k;
        self
    }

    fn extra(mut self, extra: Value) -> Self {
        self.extra = extra;
        self
    }

    /// Write the packs, the tools and `<root>/byleave.json`.
    fn write(&self, root: &Path) -> PathBuf {
        for (pack, writer, checker) in [
            ("health", HEALTH_WRITER, HEALTH_CHECKER),
            ("notes", NOTES_WRITER, NOTES_CHECKER),
        ] {
            write_file(
                &root.join("packs").join(pack).join("pack.json"),
                &json!({
                    "format": 1, "name": pack, "version": "1.0.0",
                    "description": format!("The {pack} test pack."),
                    "roles": [
                        {
                            "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                            "instructions": writer,
                            "output_schema": { "type": "object", "required": ["summary"] },
                            "tools": ["t.none", "t.publish"]
                        },
                        { "name": "checker", "checks": "writer", "model": "k",
                          "instructions": checker }
                    ]
                })
                .to_string(),
            );
        }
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
                "tools": [tool("t.none", 0), tool("t.publish", 2)]
            })
            .to_string(),
        );
        let binding = |adapter: &str, model: &str, rules: &Value| {
            json!({
                "adapter": adapter,
                "settings": { "model": model, "rules": rules },
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 },
                "context_tokens": 32000
            })
        };
        // Every pack's model is local: the start refuses a sensitive pack on
        // a hosted one (#73). Only the chatbot's may be hosted.
        let mut adapters = json!({
            "ollama": { "command": bin("byleave-model-scripted"), "network": ["localhost:11434"] }
        });
        let mut models = json!({
            "m": binding("ollama", "scripted-m", &self.m),
            "k": binding("ollama", "scripted-k", &self.k),
        });
        let mut cfg = json!({
            "packs": ["health", "notes"],
            "pack_dirs": ["packs"],
            "tool_dirs": ["tools"],
            "sensitive_packs": ["health"],
            "clients": [{ "name": "chat", "account": human::current_user_sid().unwrap() }],
        });
        match self.bot {
            Bot::None => {}
            Bot::Hosted => {
                adapters["cloudy"] = json!({
                    "command": bin("byleave-model-scripted"),
                    "network": ["api.anthropic.com:443"]
                });
                models["c"] = binding("cloudy", "scripted-chat", &self.chat);
            }
            Bot::Local => models["c"] = binding("ollama", "scripted-chat", &self.chat),
        }
        if self.bot != Bot::None {
            cfg["chatbot"] = json!({ "model": "c", "instructions": CHAT });
        }
        cfg["adapters"] = adapters;
        cfg["models"] = models;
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

/// The owner submits a goal to `pack`, and the kernel runs until idle.
fn owner_submits(k: &mut Kernel, pack: &str) -> String {
    let r = ok(k.handle_human(HumanRequest::SubmitGoal {
        description: DESCRIPTION.into(),
        project: None,
        simulate: false,
        pack: Some(pack.into()),
    }));
    k.run_until_idle().unwrap();
    r["goal"].as_str().unwrap().to_owned()
}

/// A model client's request, as `chat`.
fn as_client(k: &mut Kernel, request: HumanRequest) -> HumanResponse {
    k.handle_client("chat", request)
}

fn result_req(goal: &str) -> HumanRequest {
    HumanRequest::GoalResult { goal: goal.into() }
}

fn events_req(goal: &str) -> HumanRequest {
    HumanRequest::GoalEvents { goal: goal.into() }
}

fn say(k: &mut Kernel, text: &str) {
    ok(k.handle_human(HumanRequest::Say { text: text.into() }));
    k.run_until_idle().unwrap();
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

fn in_chat<'a>(events: &'a [Event], event_type: &str) -> Vec<&'a Event> {
    of_type(events, event_type)
        .into_iter()
        .filter(|e| e.scope.as_str() == "chatbot")
        .collect()
}

fn client(name: &str) -> Actor {
    Actor::Client { name: name.into() }
}

/// The exact input an invocation was given (FR-AUD-1).
fn input(k: &Kernel, invoked: &Event) -> Value {
    let ev = events(k);
    let started = ev
        .iter()
        .find(|e| e.event_type == "role.started" && e.caused_by == Some(invoked.id))
        .expect("the invocation started");
    k.log()
        .get_json(started.payload["input"].as_str().unwrap())
        .unwrap()
        .unwrap()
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

/// A field a hosted caller is not shown: absent, null or empty.
fn is_withheld(v: &Value, key: &str) -> bool {
    match v.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

/// None of the secret words a sensitive goal's roles wrote.
fn assert_no_content(text: &str) {
    for word in [WORK_SUMMARY, WORK_TEXT, ARGUMENT, QUESTION, REASON, FAILURE] {
        assert!(
            !text.contains(word),
            "`{word}` reached a hosted caller: {text}"
        );
    }
}

/// A goal's entry in a status read, by id.
fn goal_in(status: &Value, goal: &str) -> Value {
    status["goals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == goal)
        .unwrap_or_else(|| panic!("no goal {goal} in {status}"))
        .clone()
}

/// The escalation waiting in `goal`, from an escalations list.
fn escalation_of(list: &Value, goal: &str) -> Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|e| e["goal"] == goal)
        .unwrap_or_else(|| panic!("no escalation of {goal} in {list}"))
        .clone()
}

// ---------------------------------------------------------------------------
// The chatbot's goal-end turn (D-100): a hosted chatbot is told a sensitive
// goal ended, and nothing of what it made; a local one is told all of it.
// ---------------------------------------------------------------------------

/// The chatbot, `bot`, submits a goal to `pack` on the owner's word, and is
/// told when it ends. Its rules: the goal-end turn is the only one whose
/// conversation holds the description it wrote, so it is matched first.
/// Returns the kernel, the goal, the goal-end turn's logged input and the
/// request its model was sent.
fn chatbot_told_of(
    root: &Path,
    bot: Bot,
    pack: &str,
    m: Value,
    extra: Value,
) -> (Kernel, String, Value, String) {
    let submit = json!({ "op": "submit_goal", "description": DESCRIPTION, "pack": pack });
    let cfg = Install::new(m)
        .bot(
            bot,
            json!([
                { "when_contains": DESCRIPTION, "text": reply("Your goal ended.", json!([])) },
                { "when_contains": "SUBMIT-IT", "text": reply("On it.", json!([submit])) }
            ]),
        )
        .extra(extra)
        .write(root);
    let mut k = open(root, &cfg);
    say(&mut k, "SUBMIT-IT please");
    let ev = events(&k);
    let handled = in_chat(&ev, "chat.handled");
    assert_eq!(handled.len(), 1, "the chatbot asked for its goal");
    let goal = handled[0].payload["results"][0]["result"]["goal"]
        .as_str()
        .unwrap_or_else(|| panic!("the goal was submitted: {}", handled[0].payload))
        .to_owned();
    let told = in_chat(&ev, "chat.goal_finished");
    assert_eq!(told.len(), 1, "the chatbot was told its goal ended");
    let invoked = in_chat(&ev, "role.invoked")
        .into_iter()
        .find(|e| e.caused_by == Some(told[0].id))
        .expect("the chatbot was invoked on the goal's end");
    let input = input(&k, invoked);
    let call = in_chat(&ev, "model.called")
        .into_iter()
        .find(|e| e.caused_by == Some(invoked.id))
        .expect("the goal-end turn called its model");
    let sent = request_text(&k, call);
    (k, goal, input, sent)
}

/// The kernel's turn for `goal` in a goal-end input's conversation.
fn goal_turn(input: &Value, goal: &str) -> Value {
    input["context"]["conversation"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|t| t["goal"]["id"] == goal)
        .unwrap_or_else(|| panic!("no turn for {goal}: {input}"))
        .clone()
}

// Done when: "A hosted chatbot submits a goal to a sensitive pack, and the
// goal completes. The chatbot's logged input for its goal-end turn holds the
// goal's id, pack, outcome and description."
#[test]
fn a_hosted_chatbot_is_told_a_sensitive_goals_id_pack_outcome_and_description() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, input, _) =
        chatbot_told_of(dir.path(), Bot::Hosted, "health", writers_work(), json!({}));
    let turn = goal_turn(&input, &goal);
    assert_eq!(turn["from"], "kernel");
    assert_eq!(turn["goal"]["id"], goal);
    assert_eq!(turn["goal"]["pack"], "health");
    assert_eq!(turn["goal"]["outcome"], "completed");
    assert_eq!(turn["goal"]["description"], DESCRIPTION);
}

// Done when: "It holds none of the result: no text of the work appears
// anywhere in the logged input."
#[test]
fn a_hosted_chatbot_is_told_none_of_a_sensitive_goals_result() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, input, sent) =
        chatbot_told_of(dir.path(), Bot::Hosted, "health", writers_work(), json!({}));
    assert_no_content(&input.to_string());
    // Nor does the request its hosted model was sent (FR-SENS-3).
    assert_no_content(&sent);
}

// Done when: "The same, with the chatbot bound to a local model: its
// goal-end input holds the result, as today." [FR-SENS-4]
#[test]
fn a_local_chatbot_is_told_a_sensitive_goals_result_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, input, _) =
        chatbot_told_of(dir.path(), Bot::Local, "health", writers_work(), json!({}));
    let turn = goal_turn(&input, &goal);
    assert_eq!(turn["goal"]["outcome"], "completed");
    assert_eq!(turn["goal"]["result"]["untrusted"], true);
    let data = turn["goal"]["result"]["data"].to_string();
    assert!(data.contains(WORK_TEXT), "{data}");
    assert!(data.contains(WORK_SUMMARY), "{data}");
}

// Behavior: "A failed sensitive goal → its outcome `failed`, with no reason
// [default]: a reason may quote a role."
#[test]
fn a_hosted_chatbot_is_told_a_failed_sensitive_goal_failed_with_no_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, input, sent) = chatbot_told_of(
        dir.path(),
        Bot::Hosted,
        "health",
        writers_fail(),
        json!({ "max_attempts": 1 }),
    );
    let turn = goal_turn(&input, &goal);
    assert_eq!(turn["goal"]["outcome"], "failed");
    assert!(
        is_withheld(&turn["goal"], "reason"),
        "a sensitive goal's failure reason reached a hosted chatbot: {turn}"
    );
    // The reason the owner reads in the log is nowhere in what it was told.
    let ev = events(&k);
    let failed = of_type(&ev, "goal.failed")
        .into_iter()
        .find(|e| e.goal.is_some_and(|g| g.goal_id.to_string() == goal))
        .expect("the goal failed");
    let reason = failed.payload["reason"].as_str().unwrap();
    assert!(!reason.is_empty());
    assert!(!input.to_string().contains(reason), "{input}");
    assert!(!sent.contains(reason));
    assert_no_content(&input.to_string());
}

// Done when: "A goal of a pack that is not sensitive: every answer is as
// today, for every caller." The hosted chatbot's goal-end turn.
#[test]
fn a_hosted_chatbot_is_told_the_result_of_a_goal_not_sensitive_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, input, _) =
        chatbot_told_of(dir.path(), Bot::Hosted, "notes", writers_work(), json!({}));
    let turn = goal_turn(&input, &goal);
    assert_eq!(turn["goal"]["pack"], "notes");
    assert_eq!(turn["goal"]["result"]["untrusted"], true);
    assert!(
        turn["goal"]["result"]["data"]
            .to_string()
            .contains(WORK_TEXT)
    );
}

// ---------------------------------------------------------------------------
// The chatbot's reads: `goal_result` and `goal_events` go through the filter
// a model client's do (D-90), and a hosted chatbot gets a hosted caller's
// answers.
// ---------------------------------------------------------------------------

/// The owner submits a goal to `pack`, which completes; then the chatbot,
/// `bot`, asks the kernel for `requests(goal)` on the owner's next word.
/// Returns the kernel, the goal and the results of the chatbot's requests.
fn chatbot_reads(
    root: &Path,
    bot: Bot,
    pack: &str,
    requests: impl Fn(&str) -> Value,
) -> (Kernel, String, Vec<Value>) {
    let cfg = Install::new(writers_work()).bot(bot, json!([])).write(root);
    let mut k = open(root, &cfg);
    let goal = owner_submits(&mut k, pack);
    drop(k);
    // The goal's id is known only now: the chatbot's rules are set again.
    let asks = requests(&goal);
    edit_config(cfg.as_path(), |c| {
        c["models"]["c"]["settings"]["rules"] = json!([{ "text": reply("Reading.", asks) }]);
    });
    let mut k = open(root, &cfg);
    say(&mut k, "READ-IT");
    let ev = events(&k);
    let handled = in_chat(&ev, "chat.handled");
    assert_eq!(handled.len(), 1, "the chatbot's requests were run");
    let results = handled[0].payload["results"].as_array().unwrap().clone();
    (k, goal, results)
}

/// A `goal_result` answer that withholds a sensitive goal: its view without
/// `detail`, `"output": null` and `"withheld": "sensitive"`.
fn assert_result_withheld(r: &Value, goal: &str, status: &str) {
    assert_eq!(r["goal"]["id"], goal, "{r}");
    assert_eq!(r["goal"]["pack"], "health", "{r}");
    assert_eq!(r["goal"]["description"], DESCRIPTION, "{r}");
    assert_eq!(r["goal"]["status"], status, "{r}");
    assert!(is_withheld(&r["goal"], "detail"), "{r}");
    assert_eq!(r["finished"], true, "{r}");
    assert!(r.get("output").is_some(), "`output` is there, null: {r}");
    assert_eq!(r["output"], Value::Null, "{r}");
    assert_eq!(r["withheld"], "sensitive", "{r}");
    assert_no_content(&r.to_string());
}

// Done when: "A hosted chatbot's `goal_result` request on a sensitive goal
// answers with "output": null and "withheld": "sensitive", and with the
// goal's view without `detail`."
#[test]
fn a_hosted_chatbots_goal_result_on_a_sensitive_goal_is_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, results) = chatbot_reads(
        dir.path(),
        Bot::Hosted,
        "health",
        |g| json!([{ "op": "goal_result", "goal": g }]),
    );
    assert!(results[0].get("error").is_none(), "{}", results[0]);
    assert_result_withheld(&results[0]["result"], &goal, "completed");
}

// Done when: "Its `goal_events` request is refused, with the reason
// "sensitive goal"." Behavior: "A refused `goal_events` → logged as any
// refused client request is."
#[test]
fn a_hosted_chatbots_goal_events_on_a_sensitive_goal_is_refused_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, results) = chatbot_reads(
        dir.path(),
        Bot::Hosted,
        "health",
        |g| json!([{ "op": "goal_events", "goal": g }]),
    );
    let error = results[0]["error"]
        .as_str()
        .unwrap_or_else(|| panic!("the request was answered: {}", results[0]));
    assert!(error.contains("sensitive goal"), "{error}");
    assert!(results[0].get("result").is_none());
    let ev = events(&k);
    let logged = of_type(&ev, "client.refused");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].actor, client("chatbot"));
    assert_eq!(logged[0].payload["operation"], "goal_events");
    assert!(
        logged[0].payload["reason"]
            .as_str()
            .unwrap()
            .contains("sensitive goal")
    );
    assert_no_content(&results[0].to_string());
    let _ = goal;
}

// Behavior: "Caller → hosted or local: the chatbot → by its binding's
// adapter." A local chatbot reads a sensitive goal's result in full.
#[test]
fn a_local_chatbots_goal_result_on_a_sensitive_goal_holds_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, results) = chatbot_reads(
        dir.path(),
        Bot::Local,
        "health",
        |g| json!([{ "op": "goal_result", "goal": g }, { "op": "goal_events", "goal": g }]),
    );
    let r = &results[0]["result"];
    assert_eq!(r["goal"]["id"], goal);
    assert!(r["output"].to_string().contains(WORK_TEXT), "{r}");
    assert!(is_withheld(r, "withheld"), "{r}");
    // Its events are answered (cut to a length the chatbot is given, as
    // today), not refused.
    assert!(results[1].get("error").is_none(), "{}", results[1]);
    assert!(!results[1]["result"].is_null(), "{}", results[1]);
}

// Done when: "In `Status` to a hosted caller, a sensitive goal's `detail` is
// withheld (null). Its description and status stay." The hosted chatbot's
// status read.
#[test]
fn a_hosted_chatbots_status_withholds_a_sensitive_goals_detail() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, goal, results) = chatbot_reads(
        dir.path(),
        Bot::Hosted,
        "health",
        |_| json!([{ "op": "status" }]),
    );
    let g = goal_in(&results[0]["result"], &goal);
    assert_eq!(g["description"], DESCRIPTION);
    assert_eq!(g["status"], "completed");
    assert_eq!(g["detail"], Value::Null, "{g}");
}

// Behavior: "Packs → `PackView` with `sensitive`, for every caller (the mark
// is not secret)."
#[test]
fn every_caller_reads_each_packs_sensitive_mark() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new(writers_work())
        .bot(
            Bot::Hosted,
            json!([{ "text": reply("Here.", json!([{ "op": "packs" }])) }]),
        )
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    say(&mut k, "which packs?");
    let ev = events(&k);
    let from_chatbot = in_chat(&ev, "chat.handled")[0].payload["results"][0]["result"].clone();
    let from_client = ok(as_client(&mut k, HumanRequest::Packs));
    let from_owner = ok(k.handle_human(HumanRequest::Packs));
    for (who, packs) in [
        ("the hosted chatbot", from_chatbot),
        ("a model client", from_client),
        ("the owner", from_owner),
    ] {
        let mark = |name: &str| {
            packs
                .as_array()
                .unwrap_or_else(|| panic!("{who}: {packs}"))
                .iter()
                .find(|p| p["name"] == name)
                .unwrap_or_else(|| panic!("{who}: no {name} in {packs}"))["sensitive"]
                .clone()
        };
        assert_eq!(mark("health"), true, "{who}");
        assert_eq!(mark("notes"), false, "{who}");
    }
}

// ---------------------------------------------------------------------------
// A model client on the client channel: always hosted [default], whatever
// the installation's models are. Here every model is local, and there is no
// chatbot.
// ---------------------------------------------------------------------------

/// An installation with no hosted model at all, and a goal the owner
/// submitted to `pack`, run until idle.
fn client_setup(root: &Path, install: Install, pack: &str) -> (Kernel, String) {
    let cfg = install.write(root);
    let mut k = open(root, &cfg);
    let goal = owner_submits(&mut k, pack);
    (k, goal)
}

// Done when: "A model client (always hosted) gets the same answers over the
// client channel." `goal_result`.
#[test]
fn a_model_clients_goal_result_on_a_sensitive_goal_is_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "health");
    let r = ok(as_client(&mut k, result_req(&goal)));
    assert_result_withheld(&r, &goal, "completed");
}

// Done when: "A model client (always hosted) gets the same answers over the
// client channel." `goal_events`, refused and logged.
#[test]
fn a_model_clients_goal_events_on_a_sensitive_goal_is_refused_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "health");
    let message = refused(as_client(&mut k, events_req(&goal)));
    assert!(message.contains("sensitive goal"), "{message}");
    let ev = events(&k);
    let logged = of_type(&ev, "client.refused");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].actor, client("chat"));
    assert_eq!(logged[0].payload["operation"], "goal_events");
}

// Done when: "In `Status` to a hosted caller, a sensitive goal's `detail` is
// withheld (null). Its description and status stay."
#[test]
fn status_to_a_model_client_withholds_a_sensitive_goals_detail_and_keeps_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "health");
    let status = ok(as_client(&mut k, HumanRequest::Status));
    let g = goal_in(&status, &goal);
    assert_eq!(g["pack"], "health");
    assert_eq!(g["description"], DESCRIPTION);
    assert_eq!(g["status"], "completed");
    assert_eq!(g["detail"], Value::Null, "{g}");
    // The owner's own status still has it.
    let mine = ok(k.handle_human(HumanRequest::Status));
    assert!(goal_in(&mine, &goal)["detail"].is_string());
}

// Behavior: "A failed sensitive goal → its outcome `failed`, with no reason
// [default]." In `goal_result` and `Status` to a model client.
#[test]
fn a_failed_sensitive_goal_reads_failed_with_no_reason_to_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(
        dir.path(),
        Install::new(writers_fail()).extra(json!({ "max_attempts": 1 })),
        "health",
    );
    let mine = ok(k.handle_human(HumanRequest::Status));
    let reason = goal_in(&mine, &goal)["detail"]
        .as_str()
        .expect("the owner reads why it failed")
        .to_owned();
    assert_eq!(goal_in(&mine, &goal)["status"], "failed");

    let r = ok(as_client(&mut k, result_req(&goal)));
    assert_result_withheld(&r, &goal, "failed");
    assert!(!r.to_string().contains(&reason), "{r}");
    let status = ok(as_client(&mut k, HumanRequest::Status));
    let g = goal_in(&status, &goal);
    assert_eq!(g["status"], "failed");
    assert_eq!(g["detail"], Value::Null, "{g}");
}

// Behavior: "A root goal whose child goals include a sensitive one → the
// child's entry in `goals` is withheld the same way."
#[test]
fn a_sensitive_child_goal_is_withheld_in_its_roots_goals() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new(writers_work())
        .extra(json!({ "orchestrator": { "model": "m", "instructions": ORCH } }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    // To no pack: the orchestrator routes it to `health`, one goal deeper.
    let root = ok(as_client(
        &mut k,
        HumanRequest::SubmitGoal {
            description: "Route this".into(),
            project: None,
            simulate: false,
            pack: None,
        },
    ))["goal"]
        .as_str()
        .unwrap()
        .to_owned();
    k.run_until_idle().unwrap();
    let mine = ok(k.handle_human(result_req(&root)));
    let child = mine["goals"]
        .as_array()
        .and_then(|g| g.iter().find(|c| c["goal"]["pack"] == "health"))
        .unwrap_or_else(|| panic!("the orchestrator routed a goal to health: {mine}"))["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let r = ok(as_client(&mut k, result_req(&root)));
    assert_eq!(r["goal"]["id"], root);
    let entry = r["goals"]
        .as_array()
        .and_then(|g| g.iter().find(|c| c["goal"]["id"] == child))
        .unwrap_or_else(|| panic!("the child is in the root's goals: {r}"))
        .clone();
    assert_result_withheld(&entry, &child, "completed");
}

// Behavior: "Goal → sensitive when its pack is in `sensitive_packs` at the
// time of the read." A goal that ran before its pack was marked.
#[test]
fn a_goal_is_withheld_once_its_pack_is_marked_whenever_it_ran() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new(writers_work())
        .extra(json!({ "sensitive_packs": [] }))
        .write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = owner_submits(&mut k, "health");
    let before = ok(as_client(&mut k, result_req(&goal)));
    assert!(before["output"].to_string().contains(WORK_TEXT), "{before}");
    drop(k);

    edit_config(&cfg, |c| c["sensitive_packs"] = json!(["health"]));
    let mut k = open(dir.path(), &cfg);
    let after = ok(as_client(&mut k, result_req(&goal)));
    assert_result_withheld(&after, &goal, "completed");
}

// Behavior: "Goal → sensitive when its pack is in `sensitive_packs` at the
// time of the read." A goal that ran while its pack was marked, read once it
// no longer is.
#[test]
fn a_goal_reads_in_full_once_its_pack_is_no_longer_marked() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new(writers_work()).write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = owner_submits(&mut k, "health");
    let before = ok(as_client(&mut k, result_req(&goal)));
    assert_eq!(before["output"], Value::Null, "{before}");
    drop(k);

    edit_config(&cfg, |c| c["sensitive_packs"] = json!([]));
    let mut k = open(dir.path(), &cfg);
    let after = ok(as_client(&mut k, result_req(&goal)));
    assert!(after["output"].to_string().contains(WORK_TEXT), "{after}");
    assert!(is_withheld(&after, "withheld"), "{after}");
}

// ---------------------------------------------------------------------------
// A sensitive goal's waiting escalation, in `Escalations` and in `Status`,
// to a hosted caller.
// ---------------------------------------------------------------------------

/// The fields kept for a hosted caller are the owner's, unchanged; the
/// question is the fixed text; the rest is withheld.
fn assert_escalation_withheld(hosted: &Value, owner: &Value) {
    for key in [
        "id",
        "kind",
        "goal",
        "pack",
        "role",
        "options",
        "tool",
        "fails_at_ms",
    ] {
        assert_eq!(hosted.get(key), owner.get(key), "`{key}`: {hosted}");
    }
    assert_eq!(hosted["question"], FIXED_QUESTION, "{hosted}");
    for key in ["arguments", "quoted", "basis", "events"] {
        assert!(is_withheld(hosted, key), "`{key}` reached it: {hosted}");
    }
    assert_no_content(&hosted.to_string());
}

/// An installation whose `health` writer waits on an escalation: the owner's
/// goal, its escalation as the owner reads it, and the kernel.
fn waiting(root: &Path, install: Install) -> (Kernel, String, Value) {
    let (mut k, goal) = client_setup(root, install, "health");
    let owner = escalation_of(&ok(k.handle_human(HumanRequest::Escalations)), &goal);
    (k, goal, owner)
}

// Done when: "A sensitive goal's waiting escalation, in `Escalations` ... to
// a hosted caller: keeps `id`, `kind`, `goal`, `pack`, `role`, `options`,
// `tool` and `fails_at_ms`; has `question` replaced by "A sensitive pack's
// escalation: read it on the dashboard." [default]; withholds `arguments`,
// `quoted`, `basis` and `events` (empty or null)." An action's.
#[test]
fn a_sensitive_action_escalation_in_escalations_is_withheld_from_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, owner) = waiting(
        dir.path(),
        Install::new(writers(proposes_action(), proposes_action())),
    );
    assert_eq!(owner["kind"], "action");
    assert!(owner["arguments"].to_string().contains(ARGUMENT));
    let hosted = escalation_of(&ok(as_client(&mut k, HumanRequest::Escalations)), &goal);
    assert_escalation_withheld(&hosted, &owner);
}

// Done when: the same, "in `Status`".
#[test]
fn a_sensitive_action_escalation_in_status_is_withheld_from_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, owner) = waiting(
        dir.path(),
        Install::new(writers(proposes_action(), proposes_action())),
    );
    let status = ok(as_client(&mut k, HumanRequest::Status));
    let hosted = escalation_of(&status["escalations"], &goal);
    assert_escalation_withheld(&hosted, &owner);
}

// Done when: the same, for a role's question: its words are the role's.
#[test]
fn a_sensitive_question_escalation_is_withheld_from_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, owner) = waiting(
        dir.path(),
        Install::new(writers(asks_question(), asks_question())),
    );
    assert_eq!(owner["kind"], "question");
    assert!(owner["question"].as_str().unwrap().contains(QUESTION));
    let hosted = escalation_of(&ok(as_client(&mut k, HumanRequest::Escalations)), &goal);
    assert_escalation_withheld(&hosted, &owner);
}

// Done when: the same, for work that failed its checks: the checker's
// reasons are `quoted`.
#[test]
fn a_sensitive_review_escalation_withholds_the_quoted_reasons_from_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal, owner) = waiting(
        dir.path(),
        Install::new(writers_work())
            .checkers(json!([{ "text": verdict(false, &[REASON]) }]))
            .extra(json!({ "max_failed_checks": 1 })),
    );
    assert_eq!(owner["kind"], "review");
    assert!(owner["quoted"].to_string().contains(REASON), "{owner}");
    let hosted = escalation_of(&ok(as_client(&mut k, HumanRequest::Escalations)), &goal);
    assert_escalation_withheld(&hosted, &owner);
}

// ---------------------------------------------------------------------------
// A goal of a pack that is not sensitive: every answer as today, for every
// caller.
// ---------------------------------------------------------------------------

// Done when: "A goal of a pack that is not sensitive: every answer is as
// today, for every caller." `goal_result` and `Status`.
#[test]
fn a_goal_not_sensitive_reads_in_full_to_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "notes");
    let r = ok(as_client(&mut k, result_req(&goal)));
    assert_eq!(r, ok(k.handle_human(result_req(&goal))));
    assert!(r["output"].to_string().contains(WORK_TEXT), "{r}");
    assert!(is_withheld(&r, "withheld"), "{r}");
    let status = ok(as_client(&mut k, HumanRequest::Status));
    let mine = ok(k.handle_human(HumanRequest::Status));
    assert_eq!(goal_in(&status, &goal), goal_in(&mine, &goal));
    assert!(goal_in(&status, &goal)["detail"].is_string());
}

// Done when: the same, `goal_events`.
#[test]
fn a_goal_not_sensitive_gives_its_events_to_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "notes");
    let theirs = ok(as_client(&mut k, events_req(&goal)));
    assert!(!theirs.as_array().unwrap().is_empty());
    assert_eq!(theirs, ok(k.handle_human(events_req(&goal))));
    assert!(of_type(&events(&k), "client.refused").is_empty());
}

// Done when: the same, an escalation.
#[test]
fn an_escalation_not_sensitive_reads_in_full_to_a_model_client() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Install::new(writers(proposes_action(), proposes_action())).write(dir.path());
    let mut k = open(dir.path(), &cfg);
    let goal = owner_submits(&mut k, "notes");
    let owner = escalation_of(&ok(k.handle_human(HumanRequest::Escalations)), &goal);
    let hosted = escalation_of(&ok(as_client(&mut k, HumanRequest::Escalations)), &goal);
    assert_eq!(hosted, owner);
    assert!(hosted["arguments"].to_string().contains(ARGUMENT));
}

// Non-goal: "Do not change what the owner sees on the human channel or the
// dashboard: everything, as today."
#[test]
fn the_owner_still_reads_a_sensitive_goal_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, goal) = client_setup(dir.path(), Install::new(writers_work()), "health");
    let r = ok(k.handle_human(result_req(&goal)));
    assert!(r["output"].to_string().contains(WORK_TEXT), "{r}");
    assert!(is_withheld(&r, "withheld"), "{r}");
    let ev = ok(k.handle_human(events_req(&goal)));
    assert!(!ev.as_array().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// `byleave-mcp` against a running `byleave run`, as Claude Code drives it.
// [FR-MCP-1, FR-MCP-7]
// ---------------------------------------------------------------------------

/// `byleave run`, stopped on every exit: a kernel left running holds the
/// test's data open.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run_kernel(data: &Path, cfg: &Path) -> Running {
    bin("byleave-agent");
    let kernel = Running(
        Command::new(bin("byleave"))
            .args(["run", "--data"])
            .arg(data)
            .arg("--config")
            .arg(cfg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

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

/// Wait, on the kernel's event stream, for `goal` to complete.
fn wait_for_completion(data: &Path, goal: &str) {
    let mut found = false;
    human::subscribe(data, 0, |e| {
        if e["event_type"] == "goal.completed" && e.to_string().contains(goal) {
            found = true;
            false
        } else {
            true
        }
    })
    .unwrap();
    assert!(found, "the kernel stopped first");
}

/// A running kernel and `byleave-mcp` on its client channel; a goal the MCP
/// client submitted to `health`, completed.
fn mcp_with_a_completed_sensitive_goal(root: &Path) -> (Running, Mcp, String) {
    let cfg = Install::new(writers_work()).write(root);
    let data = root.join("data");
    let kernel = run_kernel(&data, &cfg);
    let pipe = human::client_pipe_name(&data).unwrap();
    let mut mcp = Mcp::start(&pipe);
    let (text, error) = mcp.call(
        "submit_goal",
        json!({ "description": DESCRIPTION, "pack": "health" }),
    );
    assert!(!error, "{text}");
    let goal = tool_json(&text)["goal"].as_str().unwrap().to_owned();
    wait_for_completion(&data, &goal);
    (kernel, mcp, goal)
}

// Done when: "The MCP server's result tool returns a reference (the goal's
// id) and its completion status, with no content (FR-MCP-7)."
#[test]
fn the_mcp_result_tool_gives_a_sensitive_goals_id_and_status_and_no_content() {
    let dir = tempfile::tempdir().unwrap();
    let (_kernel, mut mcp, goal) = mcp_with_a_completed_sensitive_goal(dir.path());
    let (text, error) = mcp.call("goal_result", json!({ "goal": goal }));
    assert!(!error, "{text}");
    assert_no_content(&text);
    let r = tool_json(&text);
    assert_eq!(r["goal"]["id"], goal);
    assert_eq!(r["goal"]["status"], "completed");
    assert_eq!(r["finished"], true);
    assert_eq!(r["output"], Value::Null, "{r}");
    assert_eq!(r["withheld"], "sensitive", "{r}");
}

// #72 edge case: "An MCP client asks for a sensitive goal's events →
// Refused, logged as a refused client request."
#[test]
fn the_mcp_events_tool_is_refused_on_a_sensitive_goal_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    let (kernel, mut mcp, goal) = mcp_with_a_completed_sensitive_goal(dir.path());
    let (text, error) = mcp.call("goal_events", json!({ "goal": goal }));
    assert!(error, "answered: {text}");
    assert!(text.contains("sensitive goal"), "{text}");
    assert_no_content(&text);
    drop(mcp);
    drop(kernel);
    let log = EventLog::open(dir.path().join("data").join("log.db")).unwrap();
    let all = log.read_all().unwrap();
    let logged: Vec<&Event> = all
        .iter()
        .filter(|e| e.event_type == "client.refused")
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].actor, client("chat"));
    assert_eq!(logged[0].payload["operation"], "goal_events");
}
