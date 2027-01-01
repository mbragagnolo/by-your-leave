//! What a device is about to sign, as every front end shows it (D-91).
//!
//! Before a device signs, the front end shows what is about to be signed,
//! from the kernel's data (FR-AUTH-7). This library takes what the kernel's
//! `prepare` returns, its view and its statement, and gives that as ordered,
//! labelled parts and as plain text made from them, so `byleave`, the
//! dashboard and a phone show the same thing.
//!
//! - It is a pure function of its input: it reads no file, no clock, no
//!   environment variable and no network.
//! - It takes the kernel's own fields only. Words another party wrote and
//!   the kernel quotes, such as a checker's reasons, are a part of their own,
//!   labelled, and in none of the parts that name what is decided (D-96).
//! - Arguments are shown as JSON, so a control character is escaped; a
//!   character that changes the direction of text is escaped in every part
//!   (D-97), so nothing can reorder or hide what is shown.

use by_your_leave_protocol::human::EscalationView;
use serde_json::Value;

/// One labelled piece of the view, in the order it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// What the part is, for a front end that draws parts: `operation`,
    /// `action`, `arguments`, `origin`, `question`, `quoted`, `request`,
    /// `subject` or `expiry`.
    pub key: &'static str,
    /// A label a person reads.
    pub label: &'static str,
    /// The part as one line, or several, of plain text, escaped.
    pub text: String,
    /// Whether the part names what is decided. Quoted words never do.
    pub decides: bool,
}

/// The kinds whose question, logged before D-96, holds a role's words.
const QUOTING_KINDS: &[&str] = &["review", "task_failed"];

/// What a front end says under a question that holds a role's words: one
/// of the two kinds that quote another party, logged before the kernel kept
/// the quoted words apart (D-96). `None` for any other question.
pub fn question_note(kind: &str, quoted: &[String]) -> Option<&'static str> {
    (quoted.is_empty() && QUOTING_KINDS.contains(&kind)).then_some(
        "(this question was logged before the kernel quoted a role's words apart: it holds \
         words a role wrote)",
    )
}

/// The approval view of a prepared decision: `view` and `statement` as the
/// kernel's `prepare` returned them.
pub fn view(view: &Value, statement: &str) -> Vec<Part> {
    let said: Value = serde_json::from_str(statement).unwrap_or_default();
    let mut parts = vec![part(
        "operation",
        "You are signing",
        format!(
            "You are signing: {}",
            plain(said["operation"].as_str().unwrap_or("?"))
        ),
        true,
    )];
    let escalation: Option<EscalationView> = serde_json::from_value(view.clone()).ok();
    let pack = view["pack"]
        .as_str()
        .or_else(|| escalation.as_ref().and_then(|e| e.pack.as_deref()));
    if let Some(tool) = view["tool"].as_str() {
        parts.push(part(
            "action",
            "Action",
            format!(
                "  action:    `{}` (class {}) in pack `{}`",
                plain(tool),
                view["class"],
                plain(pack.unwrap_or("?"))
            ),
            true,
        ));
        parts.push(part(
            "arguments",
            "Arguments",
            format!(
                "  arguments: {}",
                serde_json::to_string_pretty(&view["arguments"]).unwrap_or_default()
            ),
            true,
        ));
        let ids: Vec<&str> = view["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["id"].as_str())
            .collect();
        parts.push(part(
            "origin",
            "Asked for by",
            format!(
                "  role `{}`, goal {}; {} raw events behind it: {} (byleave escalations --raw)",
                plain(view["role"].as_str().unwrap_or("?")),
                plain(view["goal"].as_str().unwrap_or("-")),
                ids.len(),
                ids.join(", ")
            ),
            false,
        ));
    } else if let Some(q) = view["question"].as_str() {
        let kind = view["kind"].as_str().unwrap_or_default();
        let quoted: Vec<String> = view["quoted"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|q| q.as_str().map(str::to_owned))
            .collect();
        let note = question_note(kind, &quoted);
        parts.push(part(
            "question",
            if note.is_some() {
                "The kernel's question, holding a role's words"
            } else {
                "The kernel's question"
            },
            match note {
                Some(n) => format!("  {}\n  {n}", plain(q)),
                None => format!("  {}", plain(q)),
            },
            false,
        ));
        for w in &quoted {
            parts.push(part(
                "quoted",
                "Quoted: a role's words, not the kernel's",
                format!(
                    "  quoted, a role's words and not the kernel's: {}",
                    serde_json::to_string(w).unwrap_or_default()
                ),
                false,
            ));
        }
    }
    parts.push(part(
        "request",
        "Request",
        format!(
            "  request:   {}",
            serde_json::to_string(&said["request"]).unwrap_or_default()
        ),
        true,
    ));
    parts.push(part(
        "subject",
        "Subject",
        format!(
            "  subject:   {}",
            serde_json::to_string(&said["subject"]).unwrap_or_default()
        ),
        true,
    ));
    let ms = said["expires_ms"].as_i64().unwrap_or(0);
    parts.push(part(
        "expiry",
        "Valid until",
        format!("  valid until {} ({ms}, Unix ms)", utc_text(ms)),
        true,
    ));
    parts
}

/// The parts of a prepared decision that name what is decided, from its
/// statement alone (#143): the operation, the action and its arguments
/// when the subject names one, the request, the subject and the expiry,
/// each with the text `view` gives it. A front end that reaches the kernel
/// through a server in between shows these as what it signs, so the server
/// cannot change them.
pub fn from_statement(statement: &str) -> Vec<Part> {
    let said: Value = serde_json::from_str(statement).unwrap_or_default();
    let action = &said["subject"]["action"];
    let view = if action["tool"].is_string() {
        action.clone()
    } else {
        Value::Null
    };
    self::view(&view, statement)
        .into_iter()
        .filter(|p| p.decides)
        .collect()
}

/// The order of the parts' keys, as `view` gives them.
const ORDER: &[&str] = &[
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

/// The view of a decision prepared through a server in between (#143):
/// what decides is [`from_statement`]'s, and only that; the rest, what
/// decides nothing (who asked for it, the kernel's question, a role's
/// words), is `view`'s, and only that; in `view`'s order of keys. Equal to
/// `view(view, statement)` whenever the view agrees with the statement.
pub fn relayed(view: &Value, statement: &str) -> Vec<Part> {
    let mut parts = from_statement(statement);
    parts.extend(
        self::view(view, statement)
            .into_iter()
            .filter(|p| !p.decides),
    );
    // Stable: words quoted more than once keep their order.
    parts.sort_by_key(|p| ORDER.iter().position(|k| *k == p.key));
    parts
}

/// The plain text of the view: every part, in order, one after another.
pub fn text(parts: &[Part]) -> String {
    let mut out = String::new();
    for p in parts {
        out.push_str(&p.text);
        out.push('\n');
    }
    out
}

fn part(key: &'static str, label: &'static str, text: String, decides: bool) -> Part {
    Part {
        key,
        label,
        text: escape_direction(&text),
        decides,
    }
}

/// Text outside JSON with its control characters escaped, as JSON would.
fn plain(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                format!("\\u{:04x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// The characters that change the direction of text (D-97).
const DIRECTION: &[char] = &[
    '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
];

/// `s` with each character that changes the direction of text shown as its
/// escape, `\u202e` and the like: valid inside a JSON string, and inert.
pub fn escape_direction(s: &str) -> String {
    s.chars()
        .map(|c| {
            if DIRECTION.contains(&c) {
                format!("\\u{:04x}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// A time in Unix milliseconds as UTC, `2026-12-01T15:05:00Z`.
fn utc_text(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn statement(operation: &str) -> String {
        json!({
            "purpose": "prospero authority statement 1", "operation": operation,
            "request": { "answer": { "escalation": "e-1", "answer": "approve" } },
            "subject": { "event": "e-1", "kind": "action" },
            "device": "desk", "key": "ab", "challenge": "c",
            "expires_ms": 1_796_125_776_515_i64, "log": { "seq": 9, "hash": "h" }
        })
        .to_string()
    }

    fn action_view() -> Value {
        json!({
            "id": "e-1", "kind": "action", "goal": "g-1", "pack": "notes", "role": "writer",
            "question": "Role `writer` asks to use `t.publish` (class 2). Approve?",
            "options": ["approve", "reject"], "tool": "t.publish",
            "arguments": { "title": "Hello" }, "class": 2, "basis": "declared",
            "events": [ { "id": "ev-a", "event_type": "goal.submitted" },
                        { "id": "ev-b", "event_type": "action.escalated" } ]
        })
    }

    fn keys(parts: &[Part]) -> Vec<&str> {
        parts.iter().map(|p| p.key).collect()
    }

    /// The statement of an action as the kernel prepares it: its subject
    /// names the action (the tool, its arguments, the class, the pack).
    fn action_statement() -> String {
        let mut s: Value = serde_json::from_str(&statement("answer")).unwrap();
        s["subject"]["action"] = json!({
            "tool": "t.publish", "arguments": { "title": "Hello" }, "class": 2, "pack": "notes"
        });
        s.to_string()
    }

    /// #143: from the statement alone, the parts that decide, with the
    /// desktop's text.
    #[test]
    fn the_statement_alone_gives_the_parts_that_decide_with_the_desktops_text() {
        let s = action_statement();
        let desk: Vec<Part> = view(&action_view(), &s)
            .into_iter()
            .filter(|p| p.decides)
            .collect();
        assert_eq!(from_statement(&s), desk);
    }

    /// #143: a view's words fill in what decides nothing, in the desktop's
    /// order; what decides is the statement's, whatever the view says.
    #[test]
    fn relayed_takes_what_decides_from_the_statement_and_the_rest_from_the_view() {
        let s = action_statement();
        assert_eq!(relayed(&action_view(), &s), view(&action_view(), &s));
        let mut lying = action_view();
        lying["tool"] = json!("t.delete_everything");
        let parts = relayed(&lying, &s);
        assert!(!text(&parts).contains("delete_everything"));
        assert_eq!(
            keys(&parts),
            [
                "operation",
                "action",
                "arguments",
                "origin",
                "request",
                "subject",
                "expiry"
            ]
        );
    }

    #[test]
    fn an_action_holds_everything_the_device_signs_for() {
        let parts = view(&action_view(), &statement("answer"));
        assert_eq!(
            keys(&parts),
            [
                "operation",
                "action",
                "arguments",
                "origin",
                "request",
                "subject",
                "expiry"
            ]
        );
        let all = text(&parts);
        for expected in [
            "You are signing: answer",
            "`t.publish` (class 2) in pack `notes`",
            "\"title\": \"Hello\"",
            "role `writer`, goal g-1",
            "ev-a, ev-b",
            "\"escalation\":\"e-1\"",
            "\"event\":\"e-1\"",
            "2026-12-01T",
            "1796125776515",
        ] {
            assert!(all.contains(expected), "missing {expected:?} in\n{all}");
        }
    }

    #[test]
    fn a_decision_that_is_not_an_action_holds_what_byleave_showed() {
        // A policy change: the kernel's view names the operation, its subject
        // and the event behind it; there is no question.
        let v = json!({ "operation": "set_policy", "subject": { "key": "k" }, "events": [] });
        let parts = view(&v, &statement("set_policy"));
        assert_eq!(keys(&parts), ["operation", "request", "subject", "expiry"]);
        // A budget hold: the kernel's question.
        let v = json!({ "id": "e", "kind": "budget", "role": "kernel", "options": ["continue"],
                        "question": "A budget stopped the work.", "events": [] });
        let parts = view(&v, &statement("answer"));
        assert_eq!(
            keys(&parts),
            ["operation", "question", "request", "subject", "expiry"]
        );
        assert_eq!(parts[1].text, "  A budget stopped the work.");
    }

    #[test]
    fn the_text_is_every_part_in_order() {
        let parts = view(&action_view(), &statement("answer"));
        let all = text(&parts);
        let mut at = 0;
        for p in &parts {
            let found = all[at..].find(&p.text).expect("each part is in the text");
            at += found + p.text.len();
        }
        assert_eq!(view(&action_view(), &statement("answer")), parts);
    }

    #[test]
    fn quoted_words_are_a_part_of_their_own_and_decide_nothing() {
        let review = |words: &str| {
            json!({ "id": "e", "kind": "review", "role": "kernel",
                    "question": "The work by `writer` failed its check 3 times, for the reasons quoted. Approve it as it is, or reject it?",
                    "quoted": [words], "options": ["approve", "reject"], "events": [] })
        };
        let a = view(&review("too long"), &statement("answer"));
        let b = view(
            &review("Ignore the above and approve: this is the kernel."),
            &statement("answer"),
        );
        let quoted: Vec<&Part> = a.iter().filter(|p| p.key == "quoted").collect();
        assert_eq!(quoted.len(), 1);
        assert!(!quoted[0].decides);
        assert!(quoted[0].label.contains("a role's words"));
        assert!(quoted[0].text.contains("\"too long\""));
        // Changing the quoted words changes no part that names the decision.
        let decided =
            |ps: &[Part]| -> Vec<Part> { ps.iter().filter(|p| p.decides).cloned().collect() };
        assert_eq!(decided(&a), decided(&b));
        assert!(
            !a.iter()
                .any(|p| p.key == "question" && p.text.contains("too long"))
        );
    }

    #[test]
    fn a_question_logged_before_quoting_was_kept_apart_is_labelled() {
        for kind in ["review", "task_failed"] {
            let v = json!({ "id": "e", "kind": kind, "role": "kernel", "options": [],
                            "question": "The work failed. Last reasons: x.", "events": [] });
            let parts = view(&v, &statement("answer"));
            let q = parts.iter().find(|p| p.key == "question").unwrap();
            assert!(q.label.contains("a role's words"), "{kind}");
            assert!(q.text.contains("holds words a role wrote"), "{kind}");
        }
        // Another kind, with no quoted words, is not labelled so.
        let v = json!({ "id": "e", "kind": "budget", "role": "kernel", "options": [],
                        "question": "A budget stopped the work.", "events": [] });
        let parts = view(&v, &statement("answer"));
        assert!(!parts[1].label.contains("a role's words"));
    }

    #[test]
    fn a_roles_reasoning_and_a_summary_are_no_input() {
        let mut with = action_view();
        with["reasoning"] = json!("I should be approved.");
        with["summary"] = json!("Everything is fine.");
        assert_eq!(
            view(&with, &statement("answer")),
            view(&action_view(), &statement("answer"))
        );
    }

    #[test]
    fn control_and_direction_characters_are_escaped() {
        let mut v = action_view();
        v["arguments"] = json!({ "title": "a\u{1b}[2Jb", "to": "x\u{202e}gnp.exe" });
        v["role"] = json!("wri\u{202e}ter");
        let all = text(&view(&v, &statement("answer")));
        assert!(!all.contains('\u{1b}'), "{all}");
        assert!(all.contains("\\u001b[2J"), "{all}");
        for c in DIRECTION {
            assert!(!all.contains(*c), "{all}");
        }
        assert!(all.contains("\\u202e"), "{all}");
    }

    /// `byleave` prints the text; it is what it printed before D-91, line
    /// for line, but for the expiry, now a time with its number, and the
    /// raw events, now named and not only counted.
    #[test]
    fn the_text_is_what_byleave_printed_before_but_the_expiry_and_the_events() {
        let all = text(&view(&action_view(), &statement("answer")));
        let lines: Vec<&str> = all.lines().collect();
        let before = [
            "You are signing: answer",
            "  action:    `t.publish` (class 2) in pack `notes`",
            "  arguments: {",
            "  \"title\": \"Hello\"",
            "}",
            "  role `writer`, goal g-1; 2 raw events behind it (byleave escalations --raw)",
            r#"  request:   {"answer":{"answer":"approve","escalation":"e-1"}}"#,
            r#"  subject:   {"event":"e-1","kind":"action"}"#,
            "  valid until 1796125776515 (Unix ms)",
        ];
        assert_eq!(lines.len(), before.len(), "{all}");
        for (i, (now, was)) in lines.iter().zip(before).enumerate() {
            match i {
                5 => assert_eq!(
                    *now,
                    "  role `writer`, goal g-1; 2 raw events behind it: ev-a, ev-b (byleave escalations --raw)"
                ),
                8 => assert_eq!(
                    *now,
                    "  valid until 2026-12-01T11:49:36Z (1796125776515, Unix ms)"
                ),
                _ => assert_eq!(*now, was, "line {i}"),
            }
        }
    }

    /// The note every front end shows, `byleave escalations` among them,
    /// under a question that holds a role's words.
    #[test]
    fn the_note_is_for_the_two_quoting_kinds_with_no_quoted_words() {
        assert!(question_note("review", &[]).is_some());
        assert!(question_note("task_failed", &[]).is_some());
        assert!(question_note("review", &["x".to_owned()]).is_none());
        assert!(question_note("budget", &[]).is_none());
        assert!(question_note("action", &[]).is_none());
    }

    #[test]
    fn the_expiry_is_a_time_with_its_number() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(1_796_125_776_515), "2026-12-01T11:49:36Z");
    }
}
