//! Functional tests for issue #70, the dashboard's side (D-109): a goal's
//! result on its view and on the chat view's card, as a card from the
//! kernel, and on each waiting escalation the time it fails if unanswered.
//! Written from the brief alone, before the build.
//!
//! The server's read, `/api/result`, is tested against a stand-in kernel on
//! every platform; `d109_dashboard_result.rs` in the kernel's tests runs it
//! against the real one. The pages are drawn by a real browser, headless
//! Edge (or the one `BYLEAVE_BROWSER` names), from the built-in `app.js`:
//! those tests are ignored by default, as CI installs no browser.
//!
//! Run alone: `cargo test -p by-your-leave-dashboard --test d109_results_and_deadlines -- --include-ignored`

mod common;

use by_your_leave_dashboard::{Dashboard, Kernel, Options, may_send};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::{Reply, bearer, get, send};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// -- goals, as the kernel would give them -------------------------------------

/// A completed goal whose result is a string with markup in it, and long.
const DONE_TEXT: &str = "a1111111-1111-7111-8111-111111111111";
/// A completed goal whose result is a JSON object.
const DONE_JSON: &str = "b2222222-2222-7222-8222-222222222222";
const FAILED: &str = "c3333333-3333-7333-8333-333333333333";
const OPEN: &str = "d4444444-4444-7444-8444-444444444444";
/// Goals the chatbot submitted.
const CHAT_DONE: &str = "e5555555-5555-7555-8555-555555555555";
const CHAT_FAILED: &str = "f6666666-6666-7666-8666-666666666666";
/// A goal id of the right form that no goal has.
const UNKNOWN: &str = "09999999-9999-7999-8999-999999999999";

const MARKUP: &str = "<b>bold</b> <script>alert(1)</script> <img src=x onerror=alert(2)>";
const MARKUP_AS_TEXT: &str = "&lt;b&gt;bold&lt;/b&gt; &lt;script&gt;alert(1)&lt;/script&gt; &lt;img src=x onerror=alert(2)&gt;";
const FAILED_REASON: &str = "the writer was rejected 3 times";
const CHAT_FAILED_REASON: &str = "the chatbot's goal ran out of budget";
/// 2030-06-15 12:00 UTC: the same date in every time zone from UTC-11 to
/// UTC+11.
const FAILS_AT_MS: i64 = 1_907_755_200_000;

/// The long string result: markup first, then enough words that a page
/// cutting it would lose its end.
fn long_text() -> String {
    format!("{MARKUP} {} THE-END-OF-THE-RESULT", "word ".repeat(4000))
}

fn long_text_as_text() -> String {
    format!(
        "{MARKUP_AS_TEXT} {} THE-END-OF-THE-RESULT",
        "word ".repeat(4000)
    )
}

fn goal_view(id: &str, description: &str, status: &str, detail: Option<&str>) -> Value {
    json!({ "id": id, "pack": "notes", "description": description, "status": status, "detail": detail })
}

fn goals() -> Vec<Value> {
    vec![
        goal_view(DONE_TEXT, "Write the text", "completed", None),
        goal_view(DONE_JSON, "Count the items", "completed", None),
        goal_view(FAILED, "Write the intro", "failed", Some(FAILED_REASON)),
        goal_view(OPEN, "Still working", "working", None),
        goal_view(CHAT_DONE, "The chatbot's note", "completed", None),
        goal_view(
            CHAT_FAILED,
            "The chatbot's other note",
            "failed",
            Some(CHAT_FAILED_REASON),
        ),
    ]
}

/// What the kernel's `GoalResult` read gives for each goal: the goal's
/// view, whether it is finished, and the work it handed in as `output`.
fn results() -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for g in goals() {
        let id = g["id"].as_str().unwrap().to_owned();
        let output = match id.as_str() {
            DONE_TEXT => json!(long_text()),
            DONE_JSON => json!({ "summary": "done", "items": [1, 2] }),
            CHAT_DONE => json!(MARKUP),
            _ => Value::Null,
        };
        let finished = g["status"] != "working";
        out.insert(
            id,
            json!({ "goal": g, "finished": finished, "output": output }),
        );
    }
    out
}

fn event(seq: u64, event_type: &str, goal: Option<&str>, payload: Value) -> Value {
    json!({
        "id": format!("00000000-0000-7000-8000-{seq:012}"),
        "seq": seq,
        "event_type": event_type,
        "actor": "kernel",
        "goal": goal.map(|g| json!({ "goal_id": g, "root_goal_id": g })),
        "payload": payload,
    })
}

fn escalations() -> Value {
    json!([{
        "id": "00000000-0000-7000-8000-0000000000e1", "kind": "action", "goal": OPEN,
        "pack": "notes", "role": "writer", "question": "May the writer publish FIRST-CARD?",
        "options": ["approve", "reject", "stop"], "tool": "t.publish",
        "arguments": { "to": "the site" }, "class": 2, "basis": null, "events": [],
        "fails_at_ms": FAILS_AT_MS
    }, {
        "id": "00000000-0000-7000-8000-0000000000e2", "kind": "question", "goal": OPEN,
        "pack": "notes", "role": "writer", "question": "Which one, SECOND-CARD?",
        "options": ["a", "b"], "tool": null, "arguments": null, "class": null,
        "basis": null, "events": []
    }])
}

/// A stand-in kernel that answers the reads the pages make from the goals
/// above, as the real kernel shapes them, and streams nothing.
struct Fixed {
    requests: Mutex<Vec<HumanRequest>>,
    results: HashMap<String, Value>,
    stream: Mutex<Vec<Sender<Value>>>,
}

impl Fixed {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            results: results(),
            stream: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn status(&self) -> Value {
        json!({
            "goals": goals(),
            "escalations": escalations(),
            "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                        "budget_model_calls": 1, "budget_actions": 1 },
            "packs": [], "days": [], "open_roots": [],
            "kill_switch": null,
            "chatbot": null,
            "last_seq": 20,
        })
    }

    fn tree(&self, goal: &str) -> Option<Value> {
        let g = goals().into_iter().find(|g| g["id"] == goal)?;
        Some(json!({
            "goal": g,
            "tasks": [{ "item": "only", "role": "writer", "status": g["status"],
                        "brief": "Do it", "events": 3 }],
            "goals": [],
        }))
    }

    fn search(&self, event_type: Option<&str>, goal: Option<&str>) -> Value {
        let events = if event_type == Some("chat.*") {
            vec![
                event(10, "chat.said", None, json!({ "text": "Write two notes" })),
                event(
                    11,
                    "chat.goal_finished",
                    None,
                    json!({ "goal": CHAT_DONE, "outcome": "completed" }),
                ),
                event(
                    12,
                    "chat.goal_finished",
                    None,
                    json!({ "goal": CHAT_FAILED, "outcome": "failed", "reason": CHAT_FAILED_REASON }),
                ),
            ]
        } else if let Some(g) = goal {
            vec![
                event(
                    1,
                    "goal.submitted",
                    Some(g),
                    json!({ "description": "a goal" }),
                ),
                event(2, "role.invoked", Some(g), json!({ "role": "writer" })),
            ]
        } else {
            vec![]
        };
        json!({ "events": events, "more": false })
    }
}

impl Kernel for Fixed {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        let no_goal = |goal: &str| {
            Ok(HumanResponse::Error {
                message: format!("there is no goal {goal}"),
            })
        };
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::GoalTree { goal } => match self.tree(&goal) {
                Some(t) => ok(t),
                None => no_goal(&goal),
            },
            // As the kernel answers it: an id that is not a goal id's form
            // is refused as such; an unknown one, as no goal.
            HumanRequest::GoalResult { goal } => {
                if goal.len() != 36 || !goal.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                    return Ok(HumanResponse::Error {
                        message: "not a goal id".into(),
                    });
                }
                match self.results.get(&goal) {
                    Some(r) => ok(r.clone()),
                    None => no_goal(&goal),
                }
            }
            HumanRequest::SearchLog {
                event_type, goal, ..
            } => ok(self.search(event_type.as_deref(), goal.as_deref())),
            HumanRequest::Trace { event } => Ok(HumanResponse::Error {
                message: format!("there is no event {event}"),
            }),
            _ => ok(json!({})),
        }
    }

    fn subscribe(
        &self,
        _after_seq: u64,
        on_event: &mut dyn FnMut(Value) -> bool,
    ) -> Result<(), String> {
        let (tx, rx) = channel();
        self.stream.lock().unwrap().push(tx);
        for e in rx {
            if !on_event(e) {
                break;
            }
        }
        Ok(())
    }
}

/// Start a server on `kernel` and open its link: the session token.
fn started(kernel: Arc<Fixed>, options: Options) -> (Dashboard, String) {
    let d = Dashboard::start(kernel, options).unwrap();
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    let r = get(d.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let token = r
        .header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned();
    (d, token)
}

fn result_of(d: &Dashboard, token: &str, goal: &str) -> Reply {
    get(
        d.addr,
        &format!("/api/result?goal={goal}"),
        &[bearer(token)],
    )
}

// -- the read the page uses ------------------------------------------------------

/// What the user sees: "`GET /api/result?goal=<id>` on the desktop
/// dashboard. It passes the kernel's existing `HumanRequest::GoalResult`
/// read". The answer is the kernel's, as it gave it.
#[test]
fn the_result_read_passes_the_kernel_s_goal_result_read() {
    let kernel = Fixed::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let r = result_of(&d, &token, DONE_JSON);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    let body: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(body, results()[DONE_JSON]);
    assert!(
        kernel.asked().contains(&HumanRequest::GoalResult {
            goal: DONE_JSON.into()
        }),
        "{:?}",
        kernel.asked()
    );
    // A read: the server may send it, as it may its other reads.
    assert!(may_send(&HumanRequest::GoalResult {
        goal: DONE_JSON.into()
    }));
}

/// "... under the same checks as the other reads": no session, a wrong one,
/// another site or another host is refused, and a write to it is refused as
/// a method. None of it reaches the kernel.
#[test]
fn the_result_read_is_refused_as_the_other_reads_are() {
    let kernel = Fixed::new();
    let (d, token) = started(kernel.clone(), Options::default());
    let path = format!("/api/result?goal={DONE_JSON}");
    let port = d.addr.port();
    for auth in [vec![], vec![bearer("wrong")]] {
        let r = send(d.addr, "GET", &path, &auth);
        assert_eq!(r.status, 401, "{auth:?}: {}", r.body);
    }
    for foreign in [
        ("Host", format!("localhost:{port}")),
        ("Origin", "http://evil.example".to_owned()),
        ("Sec-Fetch-Site", "cross-site".to_owned()),
    ] {
        let r = send(d.addr, "GET", &path, &[bearer(&token), foreign.clone()]);
        assert_eq!(r.status, 403, "{foreign:?}: {}", r.body);
    }
    for method in ["POST", "PUT", "DELETE"] {
        let r = send(d.addr, method, &path, &[bearer(&token)]);
        assert_eq!(r.status, 405, "{method}: {}", r.body);
    }
    assert!(
        !kernel
            .asked()
            .iter()
            .any(|r| matches!(r, HumanRequest::GoalResult { .. })),
        "a refused read reached the kernel: {:?}",
        kernel.asked()
    );
}

/// "An unknown goal → 404."
#[test]
fn the_result_of_an_unknown_goal_is_404() {
    let kernel = Fixed::new();
    let (d, token) = started(kernel.clone(), Options::default());
    // The route is there: a known goal's result is read.
    assert_eq!(result_of(&d, &token, DONE_JSON).status, 200);
    let r = result_of(&d, &token, UNKNOWN);
    assert_eq!(r.status, 404, "{}", r.body);
    // It is the kernel that knows no such goal.
    assert!(kernel.asked().contains(&HumanRequest::GoalResult {
        goal: UNKNOWN.into()
    }));
}

/// "A malformed id → 400." [default] Malformed: no `goal=`, an empty one, or
/// one that is not of a goal id's form.
#[test]
fn the_result_with_a_malformed_id_is_400() {
    let (d, token) = started(Fixed::new(), Options::default());
    for path in [
        "/api/result",
        "/api/result?goal=",
        "/api/result?goal=not-a-goal-id",
        "/api/result?goal=%3Cscript%3E",
    ] {
        let r = get(d.addr, path, &[bearer(&token)]);
        assert_eq!(r.status, 400, "{path}: {}", r.body);
    }
}

// -- the pages, in a real browser ---------------------------------------------

/// A browser for the pages' check: Edge, or the one `BYLEAVE_BROWSER` names.
fn browser() -> PathBuf {
    std::env::var_os("BYLEAVE_BROWSER")
        .map(PathBuf::from)
        .or_else(|| {
            Some(PathBuf::from(
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            ))
        })
        .filter(|p| p.exists())
        .expect("no browser: set BYLEAVE_BROWSER")
}

/// A folder of pages: the built-in ones as they are, with one script added
/// after `app.js` that does what the owner does once the page is connected:
/// clicks the goal's link, or the chat's tab.
fn pages_driven(to: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let built_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("pages");
    let dir = std::env::temp_dir().join(format!(
        "byleave-d109-pages-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["app.js", "app.css"] {
        std::fs::copy(built_in.join(f), dir.join(f)).unwrap();
    }
    let index = std::fs::read_to_string(built_in.join("index.html")).unwrap();
    let app = "<script src=\"/app.js\" defer></script>";
    assert!(
        index.contains(app),
        "the built-in page loads app.js: {index}"
    );
    std::fs::write(
        dir.join("index.html"),
        index.replace(
            app,
            &format!("{app}\n<script src=\"/drive.js\" defer></script>"),
        ),
    )
    .unwrap();
    let click = match to {
        "overview" => "return true;".to_owned(),
        "chat" => "document.getElementById('nav-chat').click(); return true;".to_owned(),
        goal => format!(
            "const b = Array.from(document.querySelectorAll('button')).find((x) => x.textContent === '{}');\n    if (!b) return false;\n    b.click(); return true;",
            &goal[..8]
        ),
    };
    std::fs::write(
        dir.join("drive.js"),
        format!(
            "'use strict';\n(function () {{\n  function step() {{\n    const c = document.getElementById('connection');\n    if (!c || c.textContent !== 'Connected to the kernel') return false;\n    {click}\n  }}\n  const t = setInterval(() => {{ if (step()) clearInterval(t); }}, 100);\n}})();\n"
        ),
    )
    .unwrap();
    dir
}

/// The page as headless Edge draws it after the owner's click and its
/// scripts have run.
fn drawn(to: &str) -> String {
    let pages = pages_driven(to);
    let d = Dashboard::start(
        Fixed::new(),
        Options {
            pages: Some(pages.clone()),
            ..Options::default()
        },
    )
    .unwrap();
    let profile = std::env::temp_dir().join(format!(
        "{}-profile",
        pages.file_name().unwrap().to_string_lossy()
    ));
    let out = Command::new(browser())
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--virtual-time-budget=8000",
            "--dump-dom",
        ])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(&d.link)
        .output()
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    std::fs::remove_dir_all(&pages).ok();
    std::fs::remove_dir_all(&profile).ok();
    let page = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(page.contains("Connected to the kernel"), "{page}");
    page
}

/// The page drawn on a goal's view, checked to be that view.
fn goal_page(goal: &str) -> String {
    let page = drawn(goal);
    assert!(
        page.contains(goal) && page.contains("Its events, and those of the goals beneath it"),
        "the goal's view was not reached: {page}"
    );
    page
}

fn chat_page() -> String {
    let page = drawn("chat");
    assert!(
        page.contains("<h2>Chat</h2>"),
        "the chat was not reached: {page}"
    );
    page
}

/// Every card on the page, each as its markup.
fn cards(page: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(at) = rest.find("<article") {
        let end = rest[at..].find("</article>").expect("a closed card") + at + "</article>".len();
        out.push(&rest[at..end]);
        rest = &rest[end..];
    }
    out
}

fn heading(card: &str) -> &str {
    let at = card.find("<h3").expect("a card's heading");
    let end = card[at..].find("</h3>").unwrap() + at;
    &card[at..end]
}

/// The cards whose heading holds `title`.
fn titled<'a>(page: &'a str, title: &str) -> Vec<&'a str> {
    cards(page)
        .into_iter()
        .filter(|c| heading(c).contains(title))
        .collect()
}

/// The card that holds `text`.
fn card_with<'a>(page: &'a str, text: &str) -> &'a str {
    cards(page)
        .into_iter()
        .find(|c| c.contains(text))
        .unwrap_or_else(|| panic!("no card holds {text:?}: {page}"))
}

/// Done when: "A completed goal's view on the dashboard shows its result, in
/// a card marked as coming from the kernel and as untrusted data."
/// [default] Marked: its heading says it is from the kernel, as the
/// kernel's other cards do, and the card says in words that the result is
/// untrusted data.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_completed_goal_s_view_shows_its_result_in_a_kernel_card_marked_untrusted() {
    let page = goal_page(DONE_TEXT);
    let found = titled(&page, "Result");
    assert_eq!(found.len(), 1, "one card titled Result: {page}");
    let card = found[0];
    assert!(heading(card).contains("From the kernel"), "{card:.400}");
    assert!(
        card.to_lowercase().contains("untrusted"),
        "the card does not say the result is untrusted data: {card:.600}"
    );
    assert!(card.contains("THE-END-OF-THE-RESULT"), "{card:.600}");
}

/// Behavior: "Result shown → its text as the kernel gives it. A string as
/// text ... The whole result is shown, not cut."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_string_result_is_shown_whole_as_text() {
    let page = goal_page(DONE_TEXT);
    let card = titled(&page, "Result")
        .first()
        .copied()
        .unwrap_or_else(|| panic!("no card titled Result: {page}"));
    assert!(
        card.contains(&long_text_as_text()),
        "the result is not shown whole: {card:.600}"
    );
    // As text: not as a JSON string, in quotes.
    assert!(!card.contains("\"&lt;b&gt;bold"), "{card:.600}");
}

/// Behavior: "... any other JSON value pretty-printed as text in a
/// preformatted block."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_json_result_is_pretty_printed_in_a_preformatted_block() {
    let page = goal_page(DONE_JSON);
    let card = titled(&page, "Result")
        .first()
        .copied()
        .unwrap_or_else(|| panic!("no card titled Result: {page}"));
    let at = card
        .find("<pre")
        .unwrap_or_else(|| panic!("no preformatted block: {card}"));
    let pre = &card[at..card[at..].find("</pre>").unwrap() + at];
    // Pretty-printed: one key to a line, a space after each colon.
    assert!(pre.contains("\"summary\": \"done\""), "{pre}");
    assert!(pre.contains('\n'), "{pre}");
    assert!(pre.contains("\"items\""), "{pre}");
}

/// Done when: "Markup in a result (`<b>`, `<script>`, `<img onerror=…>`)
/// appears as literal text on both pages. Nothing in it is interpreted."
/// The goal's view.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn markup_in_a_result_is_literal_text_on_the_goal_s_view() {
    let page = goal_page(DONE_TEXT);
    let card = titled(&page, "Result")
        .first()
        .copied()
        .unwrap_or_else(|| panic!("no card titled Result: {page}"));
    assert!(card.contains(MARKUP_AS_TEXT), "{card:.600}");
    assert!(!page.contains("<b>bold"), "the markup was interpreted");
    assert!(!page.contains("<img"), "the markup was interpreted");
    assert!(
        !page.contains("<script>alert"),
        "the markup was interpreted"
    );
}

/// Done when: "A failed goal's view and chat card show the failure's reason
/// and no result." The goal's view: a kernel card titled "Failed".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_failed_goal_s_view_shows_a_failed_card_with_its_reason_and_no_result() {
    let page = goal_page(FAILED);
    let found = titled(&page, "Failed");
    assert_eq!(found.len(), 1, "one card titled Failed: {page}");
    assert!(
        heading(found[0]).contains("From the kernel"),
        "{}",
        found[0]
    );
    assert!(found[0].contains(FAILED_REASON), "{}", found[0]);
    assert!(titled(&page, "Result").is_empty(), "{page}");
}

/// What the user sees: "For a goal still open ... there is no card."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn an_open_goal_s_view_has_no_result_card() {
    let page = goal_page(OPEN);
    assert!(titled(&page, "Result").is_empty(), "{page}");
    assert!(titled(&page, "Failed").is_empty(), "{page}");
}

/// Done when: "The chat view's card for a completed goal the chatbot
/// submitted shows that goal's result." What the user sees: the card "A
/// goal the chatbot submitted has completed" gains the result under its
/// line.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_card_for_a_completed_goal_shows_its_result() {
    let page = chat_page();
    let found = titled(&page, "has completed");
    assert_eq!(found.len(), 1, "{page}");
    assert!(
        found[0].contains(MARKUP_AS_TEXT),
        "the card has no result: {}",
        found[0]
    );
}

/// Done when: "Markup in a result ... appears as literal text on both
/// pages." The chat view.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn markup_in_a_result_is_literal_text_on_the_chat_view() {
    let page = chat_page();
    let card = titled(&page, "has completed")
        .first()
        .copied()
        .unwrap_or_else(|| panic!("no completed card: {page}"));
    assert!(card.contains(MARKUP_AS_TEXT), "{card}");
    assert!(!page.contains("<b>bold"), "the markup was interpreted");
    assert!(!page.contains("<img"), "the markup was interpreted");
    assert!(
        !page.contains("<script>alert"),
        "the markup was interpreted"
    );
}

/// Done when: "A failed goal's view and chat card show the failure's reason
/// and no result." The chat card, which shows the reason as today.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_card_for_a_failed_goal_shows_its_reason_and_no_result() {
    let page = chat_page();
    let found = titled(&page, "has failed");
    assert_eq!(found.len(), 1, "{page}");
    assert!(found[0].contains(CHAT_FAILED_REASON), "{}", found[0]);
    assert!(!found[0].contains("Result"), "{}", found[0]);
}

/// The "Fails at <time> if unanswered." line of the card that holds `marker`.
fn fails_at_line(page: &str, marker: &str) -> Option<String> {
    let card = card_with(page, marker);
    let at = card.find("Fails at ")?;
    let end = card[at..].find(" if unanswered.")? + at;
    Some(card[at + "Fails at ".len()..end].to_owned())
}

/// Done when: "Each waiting escalation's card, in the overview and in the
/// chat view, shows the time it fails if unanswered." What the user sees:
/// "Fails at <time> if unanswered.", in the browser's local time, date and
/// hour [default]. The overview.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn an_escalation_s_card_in_the_overview_says_when_it_fails() {
    let page = drawn("overview");
    let when = fails_at_line(&page, "FIRST-CARD").unwrap_or_else(|| {
        panic!(
            "no \"Fails at … if unanswered.\" line: {}",
            card_with(&page, "FIRST-CARD")
        )
    });
    // 2030-06-15 12:00 UTC: the date is the same in the zones it is drawn in.
    assert!(when.contains("2030") && when.contains("15"), "{when}");
}

/// The same, in the chat view's cards waiting for the owner.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn an_escalation_s_card_in_the_chat_view_says_when_it_fails() {
    let page = chat_page();
    let when = fails_at_line(&page, "FIRST-CARD").unwrap_or_else(|| {
        panic!(
            "no \"Fails at … if unanswered.\" line: {}",
            card_with(&page, "FIRST-CARD")
        )
    });
    assert!(when.contains("2030") && when.contains("15"), "{when}");
}

/// Behavior: "An escalation with no timer (none set) → its card shows no
/// 'Fails at' line." Both pages.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn an_escalation_with_no_timer_shows_no_fails_at_line() {
    let page = drawn("overview");
    assert!(
        !card_with(&page, "SECOND-CARD").contains("Fails at"),
        "{page}"
    );
    let page = chat_page();
    assert!(
        !card_with(&page, "SECOND-CARD").contains("Fails at"),
        "{page}"
    );
}
