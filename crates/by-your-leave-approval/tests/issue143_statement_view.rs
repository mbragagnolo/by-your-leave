//! Functional tests for issue #143, part 4 of #139: the approval view from
//! the statement alone, which the phone draws its approval screen from.
//! Written from the brief alone, before the build.
//!
//! Done when, "The view": "`by-your-leave-approval` builds the canonical
//! view from the statement alone. It is the same parts and plain text the
//! desktop shows for the same statement, so the desktop's and the phone's
//! views of one statement are equal." Build notes: "A function from the
//! statement alone, with tests that pin equality with today's `view(view,
//! statement)` for each escalation kind."
//!
//! The function is `by_your_leave_approval::from_statement(statement:
//! &str) -> Vec<Part>`, settled as `[default]` on the issue: the statement
//! in, as the kernel's `prepare` gave it, the parts out, for `text` to join
//! as for the desktop's.
//!
//! The statement carries what is decided (the operation, the request, the
//! subject, with an action's tool, arguments, class and pack, and the
//! expiry) and not the kernel's view beside it: a role's name, the goal,
//! the raw events, the question and the words a role wrote (D-96) are in
//! the view only. So these pin the parts the statement can give: every part
//! the desktop shows that names what is decided is in the phone's view, the
//! same part with the same text, and the phone's view holds no part the
//! desktop does not, in the desktop's order. Whether the phone also shows
//! the view's other parts, and from where, is sent back to `refine` (the
//! report of this stage).
//!
//! The statements and views are written as the kernel writes them
//! (`kernel/authority.rs`, `prepare`, `subject_of` and `authority_view`):
//! the statement is `serde_json`'s text of an object, its request the
//! human channel's own.

use by_your_leave_approval::{Part, from_statement, text, view};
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

fn keys(parts: &[Part]) -> Vec<&'static str> {
    parts.iter().map(|p| p.key).collect()
}

/// The desktop's parts that name what is decided: what the statement holds.
fn decided(parts: &[Part]) -> Vec<Part> {
    parts.iter().filter(|p| p.decides).cloned().collect()
}

#[test]
fn every_part_that_names_what_is_decided_is_the_desktops_for_each_kind() {
    for c in cases() {
        let desktop = view(&c.view, &c.statement);
        let phone = from_statement(&c.statement);
        for d in decided(&desktop) {
            assert!(
                phone.contains(&d),
                "{}: the desktop's part `{}` is not in the phone's view, or differs.\n\
                 desktop: {d:?}\nphone: {phone:?}",
                c.name,
                d.key
            );
        }
    }
}

#[test]
fn the_phones_view_holds_only_the_desktops_parts_in_the_desktops_order() {
    for c in cases() {
        let desktop = view(&c.view, &c.statement);
        let phone = from_statement(&c.statement);
        assert!(
            !phone.is_empty(),
            "{}: the view from the statement is empty",
            c.name
        );
        // A subsequence of the desktop's parts: each one equal, in order.
        let mut rest = desktop.iter();
        for p in &phone {
            assert!(
                rest.any(|d| d == p),
                "{}: the phone's part `{}` is not the desktop's, or is out of order.\n\
                 desktop: {:?}\nphone: {:?}",
                c.name,
                p.key,
                keys(&desktop),
                keys(&phone)
            );
        }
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

/// The two decisions with no escalation behind them: the desktop's view of
/// them is all of what the statement holds, so the two views are equal.
#[test]
fn for_the_kill_switch_and_a_revocation_the_two_views_are_equal() {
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

/// "Words a role wrote" are not in the statement, so the view from it can
/// hold none of them in what it says is decided (D-96).
#[test]
fn the_view_from_the_statement_holds_no_words_a_role_wrote() {
    for c in cases() {
        let phone = from_statement(&c.statement);
        for quoted in c.view["quoted"].as_array().into_iter().flatten() {
            let words = quoted.as_str().unwrap();
            assert!(
                !text(&phone).contains(words),
                "{}: a role's words in the view from the statement: {phone:?}",
                c.name
            );
        }
    }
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
