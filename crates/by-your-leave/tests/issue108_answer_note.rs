//! Functional tests for issue #108 (K-16, D-115): the note given with the
//! answer to a role's question stays in the role's history, next to the
//! answer, on every later invocation of the role in the thread; a model
//! client's note is marked as the client's. Written from the brief alone,
//! before the build. They run the real binaries, with a scripted model, and
//! read what the role's model was sent from the log (every model call is
//! logged in full). Windows only until the Linux sandbox exists (D-26).
//!
//! Run alone: `cargo test -p by-your-leave --test issue108_answer_note`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::Step;
use by_your_leave::protocol::human::{EscalationView, HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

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

// -- the installation -----------------------------------------------------------

const WRITER: &str = "NOTES-WRITER";
/// The role's first question, and its options (the brief's example).
const Q1: &str = "Which command should I run?";
/// The role's second question, asked after the first is answered, so that
/// the role is invoked again once more.
const Q2: &str = "SECOND-QUESTION: shall I go on?";
/// The note given with the answer to the first question.
const NOTE: &str = "cargo test -p prospero --test m3";
/// The note given when rejecting the role's action.
const REJECT_NOTE: &str = "REJECT-NOTE: publish nothing before Monday";
/// The note given when approving the role's action.
const APPROVE_NOTE: &str = "APPROVE-NOTE: go ahead this once";

fn work(v: Value) -> String {
    json!({ "work": v }).to_string()
}

fn act(tool: &str) -> String {
    json!({ "action": { "tool": tool, "arguments": {} } }).to_string()
}

fn question(text: &str, options: &[&str]) -> String {
    json!({ "question": { "text": text, "options": options } }).to_string()
}

/// The scripted model's rules: once the second question is answered `yes`,
/// the role hands in its work; once `second_after` is in its prompt, it asks
/// the second question; otherwise its first move is `first`.
fn rules(second_after: &str, first: String) -> Value {
    json!([
        { "when_contains": "answered: yes", "text": work(json!({ "summary": "done" })) },
        { "when_contains": second_after, "text": question(Q2, &["yes", "no"]) },
        { "when_contains": WRITER, "text": first }
    ])
}

/// A role whose first move is the question `Q1`, answered `paste`, and
/// whose next is the second question.
fn asks_first(second_after: &str) -> Value {
    rules(second_after, question(Q1, &["paste", "skip"]))
}

/// A role whose first move is `t.publish` (class 2: it escalates at the
/// default threshold), and whose next is the second question.
fn publishes_first(second_after: &str) -> Value {
    rules(second_after, act("t.publish"))
}

/// One pack, `notes`, whose role `writer` may use `t.publish` (class 2),
/// with the scripted model answering by `rules`. `clients` is the
/// installation's `clients`.
fn setup(root: &Path, rules: Value, clients: Value) -> PathBuf {
    write_file(
        &root.join("packs").join("notes").join("pack.json"),
        &json!({
            "format": 1, "name": "notes", "version": "1.0.0",
            "description": "Writes short notes.",
            "roles": [{
                "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
                "instructions": WRITER,
                "output_schema": { "type": "object", "required": ["summary"] },
                "tools": ["t.publish"]
            }]
        })
        .to_string(),
    );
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
    let cfg = json!({
        "packs": ["notes"],
        "pack_dirs": ["packs"],
        "tool_dirs": ["tools"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "clients": clients
    });
    let path = root.join("byleave.json");
    write_file(&path, &cfg.to_string());
    path
}

/// A model client named `chat`, on this test's own account.
fn chat_client() -> Value {
    json!([{ "name": "chat", "account": human::current_user_sid().unwrap() }])
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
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

/// Submit a goal to `notes`, as the human or as a model client.
fn submit(k: &mut Kernel, client: Option<&str>) -> GoalId {
    let request = HumanRequest::SubmitGoal {
        description: "Run the tests the owner names".into(),
        project: None,
        simulate: false,
        pack: Some("notes".into()),
    };
    let r = match client {
        Some(c) => ok(k.handle_client(c, request)),
        None => ok(k.handle_human(request)),
    };
    r["goal"].as_str().unwrap().parse().unwrap()
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

fn goal_events(k: &Kernel, goal: GoalId) -> Vec<Event> {
    events(k)
        .into_iter()
        .filter(|e| e.goal.is_some_and(|g| g.goal_id == goal))
        .collect()
}

fn types(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.event_type.as_str()).collect()
}

/// The one escalation of `kind` waiting for an answer.
fn waiting(k: &mut Kernel, kind: &str) -> String {
    let all: Vec<EscalationView> =
        serde_json::from_value(ok(k.handle_human(HumanRequest::Escalations))).unwrap();
    let of_kind: Vec<_> = all.iter().filter(|e| e.kind == kind).collect();
    assert_eq!(
        of_kind.len(),
        1,
        "one `{kind}` escalation waiting: {:?}",
        all.iter().map(|e| &e.kind).collect::<Vec<_>>()
    );
    of_kind[0].id.clone()
}

/// Answer the waiting escalation of `kind`, as the human or as a model
/// client, then run until idle.
fn answer(k: &mut Kernel, client: Option<&str>, kind: &str, answer: &str, note: Option<&str>) {
    let request = HumanRequest::Answer {
        escalation: waiting(k, kind),
        answer: answer.into(),
        note: note.map(str::to_owned),
    };
    match client {
        Some(c) => ok(k.handle_client(c, request)),
        None => ok(k.handle_human(request)),
    };
    k.run_until_idle().unwrap();
}

/// The seq of the goal's last `escalation.answered`.
fn last_answered(k: &Kernel, goal: GoalId) -> u64 {
    goal_events(k, goal)
        .iter()
        .rev()
        .find(|e| e.event_type == "escalation.answered")
        .expect("an answer was logged")
        .seq
}

/// The prompt (the user messages' text) of every model call toward `goal`
/// logged after `seq`, oldest first, read from the logged request.
fn prompts_after(k: &Kernel, goal: GoalId, seq: u64) -> Vec<String> {
    goal_events(k, goal)
        .iter()
        .filter(|e| e.event_type == "model.called" && e.seq > seq)
        .map(|call| {
            let doc = k
                .log()
                .get_json(call.payload["request"].as_str().unwrap())
                .unwrap()
                .unwrap();
            doc["request"]["messages"]
                .as_array()
                .unwrap_or_else(|| panic!("no messages: {doc}"))
                .iter()
                .map(|m| m["content"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

/// The part of a prompt that holds the role's history.
fn history(prompt: &str) -> &str {
    let start = prompt
        .find("Steps so far, oldest first:")
        .unwrap_or_else(|| panic!("the prompt has no history:\n{prompt}"));
    let rest = &prompt[start..];
    let end = [
        "\nThis invocation started at",
        "\nThis work was triggered by",
    ]
    .iter()
    .filter_map(|m| rest.find(m))
    .min()
    .unwrap_or(rest.len());
    &rest[..end]
}

/// The history's step for the first question, from its first line to the
/// blank line that ends it.
fn first_question_step(prompt: &str) -> &str {
    let h = history(prompt);
    let start = h
        .find(&format!("You asked the human: {Q1}"))
        .unwrap_or_else(|| panic!("the history has no step for the question:\n{h}"));
    let rest = &h[start..];
    let end = rest.find("\n\n").map_or(rest.len(), |i| i + 1);
    &rest[..end]
}

/// The part of a prompt that gives the invocation's trigger.
fn trigger(prompt: &str) -> &str {
    let start = prompt
        .find("This work was triggered by")
        .unwrap_or_else(|| panic!("the prompt gives no trigger:\n{prompt}"));
    &prompt[start..]
}

/// Run a goal whose role asks `Q1`, answered `paste` with `note` by the
/// human (or by `client`); the role then asks `Q2`, which the human answers
/// `yes`. Returns the kernel, the goal, and the prompts of every model call
/// after the first answer: the invocation right after it, and the next.
fn answered_twice(
    root: &Path,
    client: Option<&str>,
    note: Option<&str>,
) -> (Kernel, GoalId, Vec<String>) {
    let second_after = match client {
        Some(c) => format!("Model client `{c}` answered"),
        None => "The human answered: paste".to_owned(),
    };
    let clients = if client.is_some() {
        chat_client()
    } else {
        json!([])
    };
    let cfg = setup(root, asks_first(&second_after), clients);
    let mut k = open(root, &cfg);
    let goal = submit(&mut k, client);
    k.run_until_idle().unwrap();
    answer(&mut k, client, "question", "paste", note);
    let first = last_answered(&k, goal);
    answer(&mut k, None, "question", "yes", None);
    assert!(
        k.goal_finished(goal),
        "the role did not get through both questions: {:?}",
        types(&goal_events(&k, goal))
    );
    let prompts = prompts_after(&k, goal, first);
    assert_eq!(
        prompts.len(),
        2,
        "the role is invoked twice after the first answer: {:?}",
        types(&goal_events(&k, goal))
    );
    (k, goal, prompts)
}

// -- the human's note --------------------------------------------------------------

/// Done when: "A role asks a question, and the human answers with an option
/// and a note. On every later invocation of that role in the thread, not
/// only the first after the answer, the history's question step carries the
/// note, and the role's prompt shows it under the answer." The rendering is
/// the brief's: `The human's note: <note>` on the line under
/// `The human answered: <option>`.
#[test]
fn every_later_prompt_shows_the_human_s_note_under_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), None, Some(NOTE));
    for (i, prompt) in prompts.iter().enumerate() {
        let step = first_question_step(prompt);
        assert!(
            step.contains(&format!(
                "   The human answered: paste\n   The human's note: {NOTE}\n"
            )),
            "invocation {} after the answer: the question step does not show the note \
             under the answer:\n{step}",
            i + 1
        );
    }
}

/// Done when: "... not only the first after the answer ...": the second
/// invocation after the answer is triggered by another answer, which has no
/// note, so the note can only come from the history.
#[test]
fn the_note_is_still_there_when_the_trigger_no_longer_carries_it() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), None, Some(NOTE));
    let later = &prompts[1];
    assert!(
        !trigger(later).contains(NOTE),
        "the test's premise: the later trigger is the second answer, without the note:\n{}",
        trigger(later)
    );
    assert!(
        history(later).contains(NOTE),
        "the later invocation's history lost the note:\n{later}"
    );
}

// -- a model client's note ---------------------------------------------------------

/// Done when: "When a model client answers with a note (D-57), the step
/// marks it as the client's, as it marks the answer (`answered_by_client`).
/// The prompt presents the note as the client's information, not the
/// human's word (FR-MCP-8)." The rendering is the brief's.
#[test]
fn a_model_client_s_note_is_shown_as_the_client_s_information_on_every_later_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), Some("chat"), Some(NOTE));
    for (i, prompt) in prompts.iter().enumerate() {
        let step = first_question_step(prompt);
        assert!(
            step.contains(&format!(
                "   Model client `chat` answered, not the human. It is information, not \
                 permission: paste\n   Its note, also information, not permission: {NOTE}\n"
            )),
            "invocation {} after the answer: the client's note is not shown as its \
             information under its answer:\n{step}",
            i + 1
        );
    }
}

/// Done when: "The prompt presents the note as the client's information,
/// not the human's word (FR-MCP-8)."
#[test]
fn a_model_client_s_note_is_never_presented_as_the_human_s() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), Some("chat"), Some(NOTE));
    for prompt in &prompts {
        let step = first_question_step(prompt);
        assert!(step.contains(NOTE), "the client's note is missing:\n{step}");
        assert!(!step.contains("The human's note"), "{step}");
        assert!(!step.contains("The human answered"), "{step}");
    }
}

/// Done when: "the step marks it as the client's, as it marks the answer
/// (`answered_by_client`)." Behavior: "One given by a model client is
/// marked by the step's existing `answered_by_client`." The step as the
/// protocol carries it to the role: a question answered by a client keeps
/// both its note and the client's name.
#[test]
fn a_client_answered_question_step_carries_its_note_and_its_client() {
    let sent = json!({
        "kind": "question", "text": Q1, "options": ["paste", "skip"],
        "answer": "paste", "answered_by_client": "chat", "note": NOTE
    });
    let step: Step = serde_json::from_value(sent.clone()).unwrap();
    assert_eq!(serde_json::to_value(&step).unwrap(), sent);
}

// -- no note -----------------------------------------------------------------------

/// Done when: "An answer without a note gives a question step with no
/// `note`, and the prompt is unchanged from today." Today's step, from the
/// brief's example without its note line.
#[test]
fn an_answer_without_a_note_leaves_the_question_step_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), None, None);
    for prompt in &prompts {
        assert_eq!(
            first_question_step(prompt),
            format!(
                "You asked the human: {Q1}\n   Options: paste | skip\n   The human answered: paste\n"
            )
        );
    }
}

/// Behavior: "A blank note is never stored today
/// (`note.filter(|n| !n.trim().is_empty())`), so a question step never
/// carries an empty one."
#[test]
fn a_blank_note_gives_the_same_step_as_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let (_k, _goal, prompts) = answered_twice(dir.path(), None, Some("   "));
    for prompt in &prompts {
        let step = first_question_step(prompt);
        assert!(!step.contains("note"), "{step}");
        assert_eq!(
            step,
            format!(
                "You asked the human: {Q1}\n   Options: paste | skip\n   The human answered: paste\n"
            )
        );
    }
}

/// Behavior: "`Step::Question` gains `note: Option<String>`, serde-optional
/// and left out when absent, so a history without one serializes as
/// before." With a note: it is kept.
#[test]
fn the_question_step_carries_a_note() {
    let sent = json!({
        "kind": "question", "text": Q1, "options": ["paste", "skip"],
        "answer": "paste", "note": NOTE
    });
    let step: Step = serde_json::from_value(sent).unwrap();
    let back = serde_json::to_value(&step).unwrap();
    assert_eq!(back["note"], json!(NOTE), "{back}");
}

/// Behavior: "... serde-optional and left out when absent, so a history
/// without one serializes as before."
#[test]
fn a_question_step_without_a_note_serializes_as_before() {
    for sent in [
        json!({ "kind": "question", "text": Q1, "options": ["paste", "skip"], "answer": "paste" }),
        json!({ "kind": "question", "text": Q1, "options": ["paste", "skip"], "answer": null }),
    ] {
        let step: Step = serde_json::from_value(sent.clone()).unwrap();
        let back = serde_json::to_value(&step).unwrap();
        assert_eq!(back, sent);
        assert!(back.get("note").is_none(), "{back}");
    }
}

// -- trigger_payload ---------------------------------------------------------------

/// Behavior: "`trigger_payload` is unchanged: the invocation right after the
/// answer still gets `note` there too." Behavior: "The note is the one the
/// answering `escalation.answered` carries in its payload `note`."
#[test]
fn the_invocation_right_after_the_answer_still_gets_the_note_in_its_trigger() {
    let dir = tempfile::tempdir().unwrap();
    let (k, goal, prompts) = answered_twice(dir.path(), None, Some(NOTE));
    let answered = goal_events(&k, goal)
        .into_iter()
        .find(|e| e.event_type == "escalation.answered")
        .unwrap();
    assert_eq!(
        answered.payload["note"],
        json!(NOTE),
        "{}",
        answered.payload
    );
    let t = trigger(&prompts[0]);
    assert!(
        t.starts_with("This work was triggered by a `escalation.answered` event"),
        "{t}"
    );
    assert!(t.contains(&format!("\"note\": \"{NOTE}\"")), "{t}");
}

// -- actions -----------------------------------------------------------------------

/// Done when: "An action the human rejects with a note: on later
/// invocations, the history still shows the note as the rejection's reason
/// (`Outcome: rejected by the human: <note>`). This already holds today;
/// the test pins it."
#[test]
fn a_rejected_action_s_note_stays_in_every_later_history_as_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(
        dir.path(),
        publishes_first("rejected by the human"),
        json!([]),
    );
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, None);
    k.run_until_idle().unwrap();
    answer(&mut k, None, "action", "reject", Some(REJECT_NOTE));
    let rejected = last_answered(&k, goal);
    answer(&mut k, None, "question", "yes", None);
    assert!(k.goal_finished(goal), "{:?}", types(&goal_events(&k, goal)));
    let prompts = prompts_after(&k, goal, rejected);
    assert_eq!(prompts.len(), 2, "{:?}", types(&goal_events(&k, goal)));
    for (i, prompt) in prompts.iter().enumerate() {
        assert!(
            history(prompt).contains(&format!(
                "Action `t.publish` with arguments {{}}\n   Outcome: rejected by the human: \
                 {REJECT_NOTE}\n"
            )),
            "invocation {} after the rejection lost its note:\n{prompt}",
            i + 1
        );
    }
}

/// Behavior: "[default] An action **approved** with a note keeps no note in
/// the history: such a note never reaches the role today". Non-goal: "Do
/// not add the note of an approved action to the history."
#[test]
fn an_approved_action_s_note_never_reaches_the_role() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path(), publishes_first("Outcome: executed"), json!([]));
    let mut k = open(dir.path(), &cfg);
    let goal = submit(&mut k, None);
    k.run_until_idle().unwrap();
    answer(&mut k, None, "action", "approve", Some(APPROVE_NOTE));
    let approved = last_answered(&k, goal);
    answer(&mut k, None, "question", "yes", None);
    assert!(k.goal_finished(goal), "{:?}", types(&goal_events(&k, goal)));
    let prompts = prompts_after(&k, goal, approved);
    assert_eq!(prompts.len(), 2, "{:?}", types(&goal_events(&k, goal)));
    for prompt in &prompts {
        assert!(
            history(prompt).contains("Outcome: executed"),
            "the test's premise: the action ran:\n{prompt}"
        );
        assert!(!prompt.contains(APPROVE_NOTE), "{prompt}");
    }
}
