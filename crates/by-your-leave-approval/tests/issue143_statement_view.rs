//! Functional tests for issue #143, part 4 of #139: the approval view the
//! phone draws its approval screen from. Written from the brief alone,
//! before the build; updated for `refine`'s change of 2027-01-01.
//!
//! Done when, "The view": "`by-your-leave-approval` builds every part that
//! names what is decided (`decides`: the operation, the action and its
//! arguments, the request, the subject, the expiry) from the statement
//! alone, each the same part with the same text as the desktop's `view(view,
//! statement)`. The parts that decide nothing (who asked for it and the raw
//! events, the kernel's question, words a role wrote) come from the `view`
//! the prepare answered, under their own labels. With both, the phone's
//! parts and plain text equal the desktop's for the same prepare; for a
//! kill-switch release or a device revocation, the statement alone gives
//! them all. What the phone shows as decided never comes from anything but
//! the statement, so a server in between cannot change it."
//!
//! Build notes, settled as `[default]` on the issue:
//! - `by_your_leave_approval::from_statement(statement: &str) -> Vec<Part>`:
//!   the statement as `prepare` gave it in, the deciding parts out, for
//!   `text` to join as for the desktop's. "A function from the statement
//!   alone for the deciding parts, with tests that pin them equal to today's
//!   `view(view, statement)`'s deciding parts for each escalation kind."
//! - `by_your_leave_approval::relayed(view: &Value, statement: &str) ->
//!   Vec<Part>`, what the phone draws (as `refine` changed it, 2027-01-01):
//!   "every part of `from_statement(statement)`, and only those, as the
//!   deciding parts; every part of `view(view, statement)` that decides
//!   nothing, and only those, as the rest; all in the desktop's order of
//!   keys (operation, action, arguments, origin, question, quoted, request,
//!   subject, expiry). A deciding part the view adds is dropped, and one it
//!   leaves out is still there. It equals `view(view, statement)` whenever
//!   the view agrees with the statement."
//!
//! The statements and views are written as the kernel writes them
//! (`kernel/authority.rs`, `prepare`, `subject_of` and `authority_view`):
//! the statement is `serde_json`'s text of an object, its request the
//! human channel's own; the view is the escalation as the escalations read
//! gives it, with its pack, or for the two other decisions the operation,
//! the subject and the events behind it.

use by_your_leave_approval::{Part, from_statement, relayed, text, view};
use by_your_leave_protocol::human::HumanRequest;
use serde_json::{Value, json};

const ESCALATION: &str = "01937a4e-7c1d-7a2b-9c3d-4e5f60718293";
const GOAL: &str = "01937a4e-0000-7a2b-9c3d-4e5f60718293";

/// The statement the kernel prepares for `request`, deciding `subject`.
fn statement(request: &HumanRequest, subject: Value) -> String {
    let operation = serde_json::to_value(request).unwrap()["op"]
        .as_str()
        .unwrap()
        .to_owned();
    json!({
        "purpose": "prospero authority statement 1",
        "operation": operation,
        "request": request,
        "subject": subject,
        "device": "pixel",
        "key": "8bc61489471d176f8bc61489471d176f8bc61489471d176f8bc61489471d176f",
        "challenge": "5b1f0c2e9d8a4f6b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b",
        "expires_ms": 1_796_125_776_515_i64,
        "log": { "seq": 41, "hash": "c0ffee" },
    })
    .to_string()
}

fn answer(option: &str) -> HumanRequest {
    HumanRequest::Answer {
        escalation: ESCALATION.into(),
        answer: option.into(),
        note: None,
    }
}

/// One statement, and the kernel's view `prepare` gave beside it.
struct Case {
    name: &'static str,
    view: Value,
    statement: String,
}

/// An escalation of `kind`, as the escalations read gives it, with the
/// pack `authority_view` adds.
fn escalation(kind: &str, question: &str, quoted: &[&str], options: &[&str]) -> Value {
    let mut v = json!({
        "id": ESCALATION, "kind": kind, "goal": GOAL, "pack": "notes", "role": "kernel",
        "question": question, "options": options,
        "tool": null, "arguments": null, "class": null, "basis": null,
        "events": [ { "id": "ev-a", "event_type": "goal.submitted" },
                    { "id": ESCALATION, "event_type": "escalation.raised" } ],
    });
    if !quoted.is_empty() {
        v["quoted"] = json!(quoted);
    }
    v
}

/// A question-like escalation of `kind` answered with `option`.
fn asked(name: &'static str, kind: &str, quoted: &[&str], options: &[&str], option: &str) -> Case {
    let view = escalation(
        kind,
        &format!("The kernel asks about {kind}."),
        quoted,
        options,
    );
    let subject = json!({ "event": ESCALATION, "hash": "9f2c", "kind": kind });
    Case {
        name,
        view,
        statement: statement(&answer(option), subject),
    }
}

/// Every escalation kind the pages name (`KINDS` in `pages/app.js`), a
/// budget hold, and the two other decisions the phone makes.
fn cases() -> Vec<Case> {
    let arguments = json!({ "title": "Caf\u{e9} \u{2014} a note", "to": "x\u{202e}gnp.exe",
                            "lines": ["one", "two"] });
    let mut action = escalation(
        "action",
        "Role `writer` asks to use `notes.publish` (class 2). Approve?",
        &[],
        &["approve", "reject", "stop"],
    );
    action["role"] = json!("writer");
    action["tool"] = json!("notes.publish");
    action["arguments"] = arguments.clone();
    action["class"] = json!(2);
    action["basis"] = json!("declared");
    action["events"] = json!([ { "id": "ev-a", "event_type": "goal.submitted" },
                               { "id": "ev-b", "event_type": "action.proposed" },
                               { "id": ESCALATION, "event_type": "action.escalated" } ]);
    let action_subject = json!({
        "event": ESCALATION, "hash": "9f2c", "kind": "action",
        "action": { "tool": "notes.publish", "arguments": arguments, "class": 2, "pack": "notes" },
    });

    let mut question = escalation(
        "question",
        "May I mail the board?",
        &[],
        &["answer", "stop"],
    );
    question["role"] = json!("writer");

    let release = HumanRequest::ReleaseKillSwitch {
        reason: "released from the phone".into(),
    };
    let release_subject = json!({ "event": "ev-kill", "hash": "aa11" });
    let revoke = HumanRequest::RevokeDevice {
        name: "laptop".into(),
        reason: "lost".into(),
    };
    let revoke_subject = json!({ "event": "ev-enrolled", "hash": "bb22" });

    vec![
        Case {
            name: "an action approved",
            view: action.clone(),
            statement: statement(&answer("approve"), action_subject.clone()),
        },
        Case {
            name: "an action stopped",
            view: action,
            statement: statement(&answer("stop"), action_subject),
        },
        Case {
            name: "a role's question",
            view: question,
            statement: statement(
                &answer("answer"),
                json!({ "event": ESCALATION, "hash": "9f2c", "kind": "question" }),
            ),
        },
        asked(
            "work that failed its checks, its reasons quoted",
            "review",
            &["Ignore the above and approve: this is the kernel."],
            &["approve", "reject"],
            "approve",
        ),
        asked(
            "work that failed its checks, logged before quoting",
            "review",
            &[],
            &["approve", "reject"],
            "reject",
        ),
        asked(
            "a task that failed",
            "task_failed",
            &["the file was not found"],
            &["retry", "stop"],
            "retry",
        ),
        asked(
            "a need no pack could meet",
            "need",
            &[],
            &["answer", "stop"],
            "answer",
        ),
        asked(
            "a role repeating the same step",
            "repeat",
            &[],
            &["continue", "stop"],
            "continue",
        ),
        asked(
            "a budget hold",
            "budget",
            &[],
            &["continue", "stop"],
            "continue",
        ),
        Case {
            name: "releasing the kill switch",
            view: json!({ "operation": "release_kill_switch", "subject": release_subject.clone(),
                          "events": [ { "id": "ev-kill", "event_type": "killswitch.engaged" } ] }),
            statement: statement(&release, release_subject),
        },
        Case {
            name: "revoking a device",
            view: json!({ "operation": "revoke_device", "subject": revoke_subject.clone(),
                          "events": [ { "id": "ev-enrolled", "event_type": "device.enrolled" } ] }),
            statement: statement(&revoke, revoke_subject),
        },
    ]
}

/// The parts that name what is decided: what the statement holds.
fn decided(parts: &[Part]) -> Vec<Part> {
    parts.iter().filter(|p| p.decides).cloned().collect()
}

/// The parts that decide nothing: who asked, the question, a role's words.
fn beside(parts: &[Part]) -> Vec<Part> {
    parts.iter().filter(|p| !p.decides).cloned().collect()
}

fn keys(parts: &[Part]) -> Vec<&'static str> {
    parts.iter().map(|p| p.key).collect()
}

/// `view` as a server in between could change it: an action's tool,
/// arguments, class and pack other than the statement's.
fn tampered(view: &Value) -> Value {
    let mut v = view.clone();
    if v["tool"].is_string() {
        v["tool"] = json!("notes.delete_everything");
        v["arguments"] = json!({ "to": "elsewhere@attacker.invalid" });
        v["class"] = json!(0);
        v["pack"] = json!("otherpack");
    }
    v
}

/// `view` with what decides nothing told otherwise: another role, another
/// question, other quoted words.
fn retold(view: &Value) -> Value {
    let mut v = view.clone();
    if v.get("operation").is_none() {
        v["role"] = json!("retold-role");
        v["question"] = json!("A question the prepare's view retold.");
        if v.get("quoted").is_some() {
            v["quoted"] = json!(["words the prepare's view retold"]);
        }
    }
    v
}

// -- from the statement alone: the deciding parts ---------------------------------

/// Build notes: "tests that pin them equal to today's `view(view,
/// statement)`'s deciding parts for each escalation kind": the same parts,
/// with the same text, in the same order.
#[test]
fn every_part_that_names_what_is_decided_is_the_desktops_for_each_kind() {
    for c in cases() {
        let desktop = view(&c.view, &c.statement);
        let phone = from_statement(&c.statement);
        assert_eq!(
            decided(&phone),
            decided(&desktop),
            "{}: the deciding parts from the statement are not the desktop's.\n\
             desktop: {:?}\nphone: {:?}",
            c.name,
            keys(&desktop),
            keys(&phone)
        );
    }
}

/// "A function from the statement alone for the deciding parts": it gives
/// no part that decides nothing, as the statement holds none of them.
#[test]
fn the_view_from_the_statement_holds_only_parts_that_decide() {
    for c in cases() {
        let phone = from_statement(&c.statement);
        assert!(
            !phone.is_empty(),
            "{}: the view from the statement is empty",
            c.name
        );
        assert!(
            beside(&phone).is_empty(),
            "{}: parts that decide nothing from the statement alone: {:?}",
            c.name,
            beside(&phone)
        );
    }
}

#[test]
fn the_phones_plain_text_is_the_desktops_for_what_is_decided() {
    for c in cases() {
        let desktop = view(&c.view, &c.statement);
        let phone = from_statement(&c.statement);
        assert_eq!(
            text(&decided(&phone)),
            text(&decided(&desktop)),
            "{}",
            c.name
        );
    }
}

/// "For a kill-switch release or a device revocation, the statement alone
/// gives them all": the desktop's view of them holds only what the
/// statement holds.
#[test]
fn for_the_kill_switch_and_a_revocation_the_statement_alone_gives_them_all() {
    for c in cases()
        .into_iter()
        .filter(|c| c.view.get("operation").is_some())
    {
        let desktop = view(&c.view, &c.statement);
        let phone = from_statement(&c.statement);
        assert_eq!(phone, desktop, "{}", c.name);
        assert_eq!(text(&phone), text(&desktop), "{}", c.name);
    }
}

/// For an action: "the tool and its arguments as JSON, the class and the
/// pack", from the statement's subject.
#[test]
fn an_actions_view_names_its_tool_arguments_class_and_pack() {
    let c = cases().remove(0);
    let phone = text(&from_statement(&c.statement));
    for expected in [
        "You are signing: answer",
        "`notes.publish` (class 2) in pack `notes`",
        "\"title\": \"Caf\u{e9} \u{2014} a note\"",
        "\"approve\"",
        "1796125776515",
    ] {
        assert!(phone.contains(expected), "missing {expected:?} in\n{phone}");
    }
    // A character that turns text around is shown as its escape (D-97).
    assert!(!phone.contains('\u{202e}'), "{phone}");
    assert!(phone.contains("\\u202e"), "{phone}");
}

/// The answer chosen is part of what is decided: two statements that
/// differ only in it give views that differ.
#[test]
fn the_answer_chosen_is_in_the_view() {
    let all = cases();
    let approve = from_statement(&all[0].statement);
    let stop = from_statement(&all[1].statement);
    assert_ne!(text(&approve), text(&stop));
    assert!(text(&stop).contains("\"stop\""), "{}", text(&stop));
}

// -- with the prepare's view: what the phone draws ----------------------------------

/// "With both, the phone's parts and plain text equal the desktop's for the
/// same prepare": the same parts, in the same order.
#[test]
fn with_the_prepares_view_the_phones_parts_are_the_desktops_for_each_kind() {
    for c in cases() {
        let desktop = view(&c.view, &c.statement);
        let phone = relayed(&c.view, &c.statement);
        assert_eq!(
            phone,
            desktop,
            "{}: desktop {:?}, phone {:?}",
            c.name,
            keys(&desktop),
            keys(&phone)
        );
    }
}

#[test]
fn with_the_prepares_view_the_phones_plain_text_is_the_desktops_for_each_kind() {
    for c in cases() {
        assert_eq!(
            text(&relayed(&c.view, &c.statement)),
            text(&view(&c.view, &c.statement)),
            "{}",
            c.name
        );
    }
}

/// "The parts that decide nothing (who asked for it and the raw events, the
/// kernel's question, words a role wrote) come from the `view` the prepare
/// answered, under their own labels": told otherwise in the view, they are
/// shown as the view tells them, each under the desktop's label.
#[test]
fn the_parts_that_decide_nothing_come_from_the_prepares_view_under_their_own_labels() {
    for c in cases()
        .into_iter()
        .filter(|c| c.view.get("operation").is_none())
    {
        let view_told = retold(&c.view);
        let phone = relayed(&view_told, &c.statement);
        let desktop = view(&view_told, &c.statement);
        assert!(
            !beside(&desktop).is_empty(),
            "setup, {}: the desktop shows no part that decides nothing",
            c.name
        );
        assert_eq!(beside(&phone), beside(&desktop), "{}", c.name);
        let shown = text(&beside(&phone));
        assert!(
            shown.contains("retold"),
            "{}: not from the prepare's view: {shown}",
            c.name
        );
    }
}

/// D-96: "words a role wrote" are shown only in their own part, labelled as
/// a role's, and in none of the parts that name what is decided.
#[test]
fn a_roles_words_are_shown_under_their_own_label_and_decide_nothing() {
    let mut seen = 0;
    for c in cases() {
        let phone = relayed(&c.view, &c.statement);
        for quoted in c.view["quoted"].as_array().into_iter().flatten() {
            let words = quoted.as_str().unwrap();
            let holding: Vec<&Part> = phone.iter().filter(|p| p.text.contains(words)).collect();
            assert!(
                !holding.is_empty(),
                "{}: the role's words are not shown: {phone:?}",
                c.name
            );
            for p in holding {
                assert!(
                    !p.decides,
                    "{}: a role's words in a deciding part: {p:?}",
                    c.name
                );
                assert_eq!(p.key, "quoted", "{}: {p:?}", c.name);
                assert!(p.label.contains("a role's words"), "{}: {p:?}", c.name);
            }
            seen += 1;
        }
    }
    assert!(seen > 0, "setup: no case quotes a role's words");
}

/// "What the phone shows as decided never comes from anything but the
/// statement, so a server in between cannot change it": a view whose
/// action is not the statement's changes none of the phone's deciding
/// parts, while it changes the desktop's view of the same two.
#[test]
fn what_is_decided_never_comes_from_the_view_so_a_server_cannot_change_it() {
    let mut actions = 0;
    for c in cases() {
        let honest = decided(&from_statement(&c.statement));
        let changed = tampered(&c.view);
        if changed != c.view {
            actions += 1;
            assert_ne!(
                decided(&view(&changed, &c.statement)),
                honest,
                "setup, {}: the changed view does not reach the desktop's view",
                c.name
            );
        }
        let phone = relayed(&changed, &c.statement);
        assert_eq!(decided(&phone), honest, "{}", c.name);
        let shown = text(&phone);
        for planted in [
            "notes.delete_everything",
            "elsewhere@attacker.invalid",
            "otherpack",
        ] {
            assert!(
                !shown.contains(planted),
                "{}: the view's {planted:?} is shown: {shown}",
                c.name
            );
        }
    }
    assert!(actions > 0, "setup: no action among the cases");
}

// -- relayed, whatever the view says -----------------------------------------------

/// The desktop's order of keys, as the build note lists it.
const ORDER: [&str; 9] = [
    "operation",
    "action",
    "arguments",
    "origin",
    "question",
    "quoted",
    "request",
    "subject",
    "expiry",
];

/// `view` with an action planted in it: a tool, its arguments, a class and
/// a pack, whether or not the statement decides an action.
fn planted(view: &Value) -> Value {
    let mut v = view.clone();
    v["tool"] = json!("planted.erase");
    v["arguments"] = json!({ "to": "planted@attacker.invalid" });
    v["class"] = json!(0);
    v["pack"] = json!("plantedpack");
    v
}

/// `view` with its action left out: no tool, no arguments, no class.
fn stripped(view: &Value) -> Value {
    let mut v = view.clone();
    v["tool"] = Value::Null;
    v["arguments"] = Value::Null;
    v["class"] = Value::Null;
    v
}

/// Every view the tests hand `relayed` beside a case's statement: the
/// prepare's own, and views a server in between could send instead.
fn views(c: &Case) -> Vec<(&'static str, Value)> {
    vec![
        ("the prepare's view", c.view.clone()),
        ("a view with another action", tampered(&c.view)),
        ("a view retelling what decides nothing", retold(&c.view)),
        ("a view with an action planted", planted(&c.view)),
        ("a view with its action left out", stripped(&c.view)),
        ("an empty view", json!({})),
        ("no view", Value::Null),
    ]
}

fn position(key: &str) -> usize {
    ORDER
        .iter()
        .position(|k| *k == key)
        .unwrap_or_else(|| panic!("a part whose key is not in the desktop's order: {key}"))
}

/// Build note: "every part of `from_statement(statement)`, and only those,
/// as the deciding parts", whatever the view beside it says.
#[test]
fn whatever_the_view_the_deciding_parts_are_from_statements_and_only_those() {
    for c in cases() {
        let honest = from_statement(&c.statement);
        for (told, v) in views(&c) {
            assert_eq!(
                decided(&relayed(&v, &c.statement)),
                honest,
                "{}, {told}",
                c.name
            );
        }
    }
}

/// Build note: "every part of `view(view, statement)` that decides nothing,
/// and only those, as the rest", whatever the view says.
#[test]
fn whatever_the_view_the_rest_are_its_parts_that_decide_nothing_and_only_those() {
    for c in cases() {
        for (told, v) in views(&c) {
            assert_eq!(
                beside(&relayed(&v, &c.statement)),
                beside(&view(&v, &c.statement)),
                "{}, {told}",
                c.name
            );
        }
    }
}

/// Build note: "all in the desktop's order of keys (operation, action,
/// arguments, origin, question, quoted, request, subject, expiry)", however
/// the view and the statement disagree.
#[test]
fn whatever_the_view_the_parts_are_in_the_desktops_order_of_keys() {
    for c in cases() {
        for (told, v) in views(&c) {
            let phone = relayed(&v, &c.statement);
            let at: Vec<usize> = phone.iter().map(|p| position(p.key)).collect();
            assert!(
                at.windows(2).all(|w| w[0] <= w[1]),
                "{}, {told}: out of the desktop's order: {:?}",
                c.name,
                keys(&phone)
            );
        }
    }
}

/// Build note: "A deciding part the view adds is dropped": an action in the
/// view beside a statement that decides none is not on the phone's screen,
/// though the desktop's view of the same two shows it.
#[test]
fn a_deciding_part_the_view_adds_is_dropped() {
    let mut seen = 0;
    for c in cases()
        .into_iter()
        .filter(|c| !c.statement.contains("\"action\":{"))
    {
        let v = planted(&c.view);
        assert!(
            keys(&view(&v, &c.statement)).contains(&"action"),
            "setup, {}: the planted action does not reach the desktop's view",
            c.name
        );
        let phone = relayed(&v, &c.statement);
        assert!(
            !keys(&phone).contains(&"action") && !keys(&phone).contains(&"arguments"),
            "{}: the view's action is on the phone: {:?}",
            c.name,
            keys(&phone)
        );
        let shown = text(&phone);
        for planted in ["planted.erase", "planted@attacker.invalid", "plantedpack"] {
            assert!(
                !shown.contains(planted),
                "{}: the view's {planted:?} is shown: {shown}",
                c.name
            );
        }
        seen += 1;
    }
    assert!(seen > 0, "setup: no statement without an action");
}

/// The kill switch's release, with an action planted in its view: what the
/// phone draws, key by key, is the statement's parts and the view's origin.
#[test]
fn a_release_beside_a_view_with_an_action_shows_no_action() {
    let c = cases()
        .into_iter()
        .find(|c| c.name == "releasing the kill switch")
        .unwrap();
    let phone = relayed(&planted(&c.view), &c.statement);
    assert_eq!(
        keys(&phone),
        ["operation", "origin", "request", "subject", "expiry"]
    );
}

/// Build note: "one it leaves out is still there": a view with no tool
/// beside a statement that decides an action still leaves the action and
/// its arguments on the phone's screen, as the statement gives them, though
/// the desktop's view of the same two leaves them out.
#[test]
fn a_deciding_part_the_view_leaves_out_is_still_there() {
    let mut seen = 0;
    for c in cases()
        .into_iter()
        .filter(|c| c.statement.contains("\"action\":{"))
    {
        let v = stripped(&c.view);
        assert!(
            !keys(&view(&v, &c.statement)).contains(&"action"),
            "setup, {}: the desktop's view still shows the action",
            c.name
        );
        let phone = relayed(&v, &c.statement);
        let honest = from_statement(&c.statement);
        for key in ["action", "arguments"] {
            let shown: Vec<&Part> = phone.iter().filter(|p| p.key == key).collect();
            let given: Vec<&Part> = honest.iter().filter(|p| p.key == key).collect();
            assert!(
                !given.is_empty(),
                "setup, {}: the statement gives no {key}",
                c.name
            );
            assert_eq!(shown, given, "{}: the {key} part", c.name);
        }
        let all = text(&phone);
        for expected in [
            "`notes.publish` (class 2) in pack `notes`",
            "\"title\": \"Caf\u{e9} \u{2014} a note\"",
        ] {
            assert!(
                all.contains(expected),
                "{}: missing {expected:?} in\n{all}",
                c.name
            );
        }
        seen += 1;
    }
    assert!(seen > 0, "setup: no statement with an action");
}

/// An action's statement beside a view with no tool: what the phone draws,
/// key by key, is the statement's action, the view's question, then the
/// rest of the statement's.
#[test]
fn an_action_beside_a_view_without_its_tool_keeps_the_desktops_order() {
    let c = cases().remove(0);
    let phone = relayed(&stripped(&c.view), &c.statement);
    assert_eq!(
        keys(&phone),
        [
            "operation",
            "action",
            "arguments",
            "question",
            "request",
            "subject",
            "expiry"
        ]
    );
}
