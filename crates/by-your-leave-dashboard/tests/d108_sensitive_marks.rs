//! Functional tests for issue #76, the dashboard's side of sensitive packs
//! (D-108): the "sensitive" mark beside a sensitive pack's goals in the
//! overview, the line on a sensitive goal's view, and the chat view's line
//! saying which kind the chatbot's model is. Written from the brief alone,
//! before the build.
//!
//! The pages are drawn by a real browser, headless Edge (or the one
//! `BYLEAVE_BROWSER` names), from the built-in `app.js`, against a stand-in
//! kernel that answers the reads as the real one shapes them. They are
//! ignored by default, as CI installs no browser.
//!
//! Run alone: `cargo test -p by-your-leave-dashboard --test d108_sensitive_marks -- --include-ignored`

mod common;

use by_your_leave_dashboard::{Dashboard, Kernel, Options};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::get;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// -- the installation, as the kernel's reads would give it ---------------------

/// A completed goal of the sensitive pack, `health`.
const HEALTH: &str = "a1111111-1111-7111-8111-111111111111";
/// A completed goal of a pack not marked, `notes`.
const NOTES: &str = "b2222222-2222-7222-8222-222222222222";
/// A completed goal of `health` the chatbot submitted.
const HEALTH_CHAT: &str = "c3333333-3333-7333-8333-333333333333";

const HEALTH_DESCRIPTION: &str = "Sum up the HEALTH-GOAL-TREE check-up";
const NOTES_DESCRIPTION: &str = "Write the NOTES-GOAL-TREE note";

/// The sensitive goal's result: long, so a page cutting it would lose its
/// end.
fn health_result() -> String {
    format!(
        "Blood pressure normal. {} THE-END-OF-THE-HEALTH-RESULT",
        "word ".repeat(3000)
    )
}

const CHAT_RESULT: &str = "Cholesterol slightly high. THE-END-OF-THE-CHAT-RESULT";

// The lines the brief gives, word for word.
const SENSITIVE_LINE: &str = "Sensitive pack: its content reaches no hosted model.";
const HOSTED_CHATBOT: &str = "The chatbot's model is hosted: sensitive results reach it only as the fact that the goal ended.";
const LOCAL_CHATBOT: &str = "The chatbot's model is local: it is told sensitive results.";

/// What the stand-in kernel's status read says.
#[derive(Clone, Copy)]
enum Kind {
    /// A kernel with the marks (#73): `health` is in `sensitive_packs`, and
    /// the chatbot's adapter is judged hosted.
    HostedChatbot,
    /// The same, with the chatbot's adapter judged local.
    LocalChatbot,
    /// A kernel older than the marks: no `sensitive_packs`, and no `local`
    /// on its adapters.
    Older,
}

fn goal_view(id: &str, pack: &str, description: &str) -> Value {
    json!({ "id": id, "pack": pack, "description": description, "status": "completed", "detail": null })
}

fn goals() -> Vec<Value> {
    vec![
        goal_view(HEALTH, "health", HEALTH_DESCRIPTION),
        goal_view(NOTES, "notes", NOTES_DESCRIPTION),
        goal_view(HEALTH_CHAT, "health", "The chatbot's check-up summary"),
    ]
}

fn policy(pack: &str) -> Value {
    json!({ "pack": pack, "threshold": 2, "budget_spend_micros": 1_000_000,
            "budget_model_calls": 10, "budget_actions": 10, "class3_delay_seconds": 0 })
}

fn adapter(name: &str, network: &[&str], local: bool, older: bool) -> Value {
    let mut a = json!({ "name": name, "kind": "model", "sandbox": false, "network": network });
    if !older {
        a["local"] = json!(local);
    }
    a
}

fn status(kind: Kind) -> Value {
    let older = matches!(kind, Kind::Older);
    let local = matches!(kind, Kind::LocalChatbot);
    let chatbot = if local {
        json!({ "model": "qwen-local", "adapter": "on-this-machine",
                "network": ["127.0.0.1:8080"], "leaves_machine": false,
                "reader": "The model runs on this machine: no provider can read the conversation." })
    } else {
        json!({ "model": "claude-hosted", "adapter": "provider",
                "network": ["api.example.com:443"], "leaves_machine": true,
                "reader": "The model's provider can read the conversation." })
    };
    let mut s = json!({
        "goals": goals(),
        "escalations": [],
        "policy": policy("health"),
        "packs": [policy("health"), policy("notes")],
        "days": [],
        "kill_switch": null,
        "adapters": [
            adapter("on-this-machine", &["127.0.0.1:8080"], true, older),
            adapter("provider", &["api.example.com:443"], false, older),
        ],
        "open_roots": [],
        "last_seq": 20,
        "chatbot": chatbot,
    });
    if !older {
        s["sensitive_packs"] = json!(["health"]);
    }
    s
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

/// A stand-in kernel that answers the reads the pages make, as the real
/// kernel shapes them, and streams nothing. The owner's reads are in full:
/// the result of a sensitive goal included.
struct Fixed {
    kind: Kind,
    stream: Mutex<Vec<Sender<Value>>>,
}

impl Fixed {
    fn new(kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            kind,
            stream: Mutex::new(Vec::new()),
        })
    }

    fn result(&self, goal: &str) -> Option<Value> {
        let g = goals().into_iter().find(|g| g["id"] == goal)?;
        let output = match goal {
            HEALTH => json!(health_result()),
            HEALTH_CHAT => json!(CHAT_RESULT),
            _ => json!("The note is written."),
        };
        Some(json!({ "goal": g, "finished": true, "output": output }))
    }

    fn tree(&self, goal: &str) -> Option<Value> {
        let g = goals().into_iter().find(|g| g["id"] == goal)?;
        Some(json!({
            "goal": g,
            "tasks": [{ "item": "only", "role": "writer", "status": "completed",
                        "brief": "Do it", "events": 3 }],
            "goals": [],
        }))
    }

    fn search(&self, event_type: Option<&str>, goal: Option<&str>) -> Value {
        let events = if event_type == Some("chat.*") {
            vec![
                event(
                    10,
                    "chat.said",
                    None,
                    json!({ "text": "Sum up my check-up" }),
                ),
                // As the kernel logs it for a hosted chatbot: that the goal
                // ended, nothing more.
                event(
                    11,
                    "chat.goal_finished",
                    None,
                    json!({ "goal": HEALTH_CHAT, "outcome": "completed" }),
                ),
            ]
        } else if let Some(g) = goal {
            vec![event(
                2,
                "role.invoked",
                Some(g),
                json!({ "role": "writer" }),
            )]
        } else {
            vec![]
        };
        json!({ "events": events, "more": false })
    }
}

impl Kernel for Fixed {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        let ok = |result| Ok(HumanResponse::Ok { result });
        let no_goal = |goal: &str| {
            Ok(HumanResponse::Error {
                message: format!("there is no goal {goal}"),
            })
        };
        match request {
            HumanRequest::Status => ok(status(self.kind)),
            HumanRequest::GoalTree { goal } => match self.tree(&goal) {
                Some(t) => ok(t),
                None => no_goal(&goal),
            },
            HumanRequest::GoalResult { goal } => match self.result(&goal) {
                Some(r) => ok(r),
                None => no_goal(&goal),
            },
            HumanRequest::SearchLog {
                event_type, goal, ..
            } => ok(self.search(event_type.as_deref(), goal.as_deref())),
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

/// The browser, stopped with every process beneath it however the test
/// ends.
struct Stopped(Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            #[cfg(windows)]
            let _ = Command::new("taskkill")
                .args(["/PID", &self.0.id().to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn scratch(what: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!(
        "byleave-d108-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ))
}

/// A folder of pages: the built-in ones as they are, with one script added
/// after `app.js` that does what the owner does once the page is connected:
/// clicks the goal's link, or the chat's tab.
fn pages_driven(to: &str) -> PathBuf {
    let built_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("pages");
    let dir = scratch("pages");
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

/// The page as headless Edge draws it, from a kernel of `kind`, after the
/// owner's click and the page's scripts have run.
fn drawn(kind: Kind, to: &str) -> String {
    let pages = pages_driven(to);
    let d: Dashboard = Dashboard::start(
        Fixed::new(kind),
        Options {
            pages: Some(pages.clone()),
            ..Options::default()
        },
    )
    .unwrap();
    let profile = scratch("profile");
    let dump = scratch("dom.html");
    let out = std::fs::File::create(&dump).unwrap();
    let mut edge = Stopped(
        Command::new(browser())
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
            .stdout(out)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(90);
    while edge.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the browser did not finish");
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(edge);
    std::thread::sleep(Duration::from_millis(200));
    let page = std::fs::read_to_string(&dump).unwrap_or_default();
    std::fs::remove_dir_all(&pages).ok();
    std::fs::remove_dir_all(&profile).ok();
    std::fs::remove_file(&dump).ok();
    drop(d);
    assert!(page.contains("Connected to the kernel"), "{page}");
    page
}

/// The text a reader sees in `html`: no tags, entities decoded, runs of
/// white space as one space. Nothing is added where a tag was, so
/// `<span>health</span> (sensitive)` reads `health (sensitive)`, and a
/// sentence reads whole whatever elements it is drawn in.
fn visible(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The overview's goals table: the table after the heading "Goals".
fn goals_table(page: &str) -> &str {
    let at = page
        .find("<h2>Goals</h2>")
        .unwrap_or_else(|| panic!("no goals table: {page}"));
    let end = page[at..].find("</table>").expect("a closed table") + at;
    &page[at..end]
}

/// The text of each cell of the goals table's row for `goal`.
fn goal_row(page: &str, goal: &str) -> Vec<String> {
    let table = goals_table(page);
    let row = table
        .split("<tr")
        .find(|r| r.contains(&format!(">{}</button>", &goal[..8])))
        .unwrap_or_else(|| panic!("no row for {goal}: {table}"));
    row.split("<td")
        .skip(1)
        .map(|c| {
            let c = &c[c.find('>').map_or(0, |i| i + 1)..];
            visible(&c[..c.find("</td>").unwrap_or(c.len())])
        })
        .collect()
}

/// The goals table's heading, cell by cell.
fn goal_headings(page: &str) -> Vec<String> {
    goals_table(page)
        .split("<th")
        .skip(1)
        // `<thead>` is not a heading cell.
        .filter(|c| c.starts_with('>') || c.starts_with(' '))
        .map(|c| {
            let c = &c[c.find('>').map_or(0, |i| i + 1)..];
            visible(&c[..c.find("</th>").unwrap_or(c.len())])
        })
        .collect()
}

fn pack_cell(page: &str, goal: &str) -> String {
    let column = goal_headings(page)
        .iter()
        .position(|h| h == "Pack")
        .unwrap_or_else(|| panic!("no Pack column: {}", goals_table(page)));
    goal_row(page, goal)[column].clone()
}

/// The page drawn on a goal's view, checked to be that view.
fn goal_page(kind: Kind, goal: &str) -> String {
    let page = drawn(kind, goal);
    assert!(
        page.contains(goal) && page.contains("Its events, and those of the goals beneath it"),
        "the goal's view was not reached: {page}"
    );
    page
}

fn chat_page(kind: Kind) -> String {
    let page = drawn(kind, "chat");
    assert!(
        page.contains("<h2>Chat</h2>"),
        "the chat was not reached: {page}"
    );
    page
}

fn assert_no_error(page: &str) {
    assert!(
        !page.contains("class=\"notice\""),
        "the page shows an error: {page}"
    );
}

/// Where `needle` is in the visible text, or a failure that shows the text.
fn at(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("no {needle:?} in: {text:.3000}"))
}

// -- the overview -------------------------------------------------------------

/// Done when: "In the overview's goals table, a goal of a sensitive pack
/// shows its pack with a "sensitive" mark next to it." What the user sees:
/// "health (sensitive)" in the Pack column [default wording].
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_overview_shows_a_sensitive_pack_s_goal_with_a_sensitive_mark() {
    let page = drawn(Kind::HostedChatbot, "overview");
    assert_eq!(pack_cell(&page, HEALTH), "health (sensitive)");
    assert_eq!(pack_cell(&page, HEALTH_CHAT), "health (sensitive)");
}

/// Done when: "A goal of any other pack shows its pack as today."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_overview_shows_another_pack_s_goal_with_its_pack_as_today() {
    let page = drawn(Kind::HostedChatbot, "overview");
    // The page drew its marks: the sensitive goal's is there.
    assert!(
        pack_cell(&page, HEALTH).contains("sensitive"),
        "{}",
        goals_table(&page)
    );
    assert_eq!(pack_cell(&page, NOTES), "notes");
}

/// Behavior: "A status read from a kernel older than part 1 (no `sensitive`
/// field) → no mark, and no error." The overview.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_overview_from_an_older_kernel_shows_no_mark_and_no_error() {
    let page = drawn(Kind::Older, "overview");
    assert_no_error(&page);
    assert_eq!(pack_cell(&page, HEALTH), "health");
    assert_eq!(pack_cell(&page, NOTES), "notes");
}

// -- a goal's view -----------------------------------------------------------

/// Done when: "A sensitive goal's view says, under its tree: "Sensitive
/// pack: its content reaches no hosted model."" What the user sees: "one
/// line of text above the result card".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_sensitive_goal_s_view_says_under_its_tree_that_its_content_reaches_no_hosted_model() {
    let page = goal_page(Kind::HostedChatbot, HEALTH);
    let text = visible(&page);
    let line = at(&text, SENSITIVE_LINE);
    assert!(
        at(&text, "HEALTH-GOAL-TREE") < line,
        "the line is not under the goal's tree: {text:.3000}"
    );
    assert!(
        line < at(&text, "From the kernel: Result"),
        "the line is not above the result card: {text:.3000}"
    );
    assert_eq!(text.matches(SENSITIVE_LINE).count(), 1, "{text:.3000}");
}

/// Done when: "Its result card (step 1) shows the result in full, as for any
/// goal."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_sensitive_goal_s_result_card_shows_the_result_in_full() {
    let page = goal_page(Kind::HostedChatbot, HEALTH);
    let text = visible(&page);
    // The view is the sensitive goal's, with its line.
    at(&text, SENSITIVE_LINE);
    let card = &text[at(&text, "From the kernel: Result")..];
    assert!(
        card.contains(&visible(&health_result())),
        "the result is not shown in full: {card:.600}"
    );
}

/// Done when: the line is a sensitive goal's; a goal of any other pack shows
/// as today, with no such line.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_goal_of_another_pack_s_view_has_no_sensitive_line() {
    let page = goal_page(Kind::HostedChatbot, NOTES);
    let text = visible(&page);
    at(&text, "NOTES-GOAL-TREE");
    at(&text, "From the kernel: Result");
    assert!(!text.contains("Sensitive pack"), "{text:.3000}");
}

/// Behavior: "A status read from a kernel older than part 1 ... → no mark,
/// and no error." A goal's view.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_goal_s_view_from_an_older_kernel_has_no_line_and_no_error() {
    let page = goal_page(Kind::Older, HEALTH);
    assert_no_error(&page);
    let text = visible(&page);
    at(&text, "HEALTH-GOAL-TREE");
    assert!(
        text.contains("THE-END-OF-THE-HEALTH-RESULT"),
        "{text:.3000}"
    );
    assert!(!text.contains("Sensitive pack"), "{text:.3000}");
}

// -- the chat view -----------------------------------------------------------

/// Done when: "The chat view says which kind the chatbot is: "The chatbot's
/// model is hosted: sensitive results reach it only as the fact that the
/// goal ended."" The kind comes from the status read's chatbot view and its
/// adapter's `local` mark [default]. What the user sees: "one line under the
/// existing line about the chatbot's model".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_view_says_a_hosted_chatbot_is_told_only_that_a_sensitive_goal_ended() {
    let page = chat_page(Kind::HostedChatbot);
    let text = visible(&page);
    let line = at(&text, HOSTED_CHATBOT);
    assert!(
        at(&text, "The chatbot runs on") < line,
        "the line is not under the chatbot's: {text:.3000}"
    );
    assert!(!text.contains(LOCAL_CHATBOT), "{text:.3000}");
}

/// Done when: "... or "The chatbot's model is local: it is told sensitive
/// results.""
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_view_says_a_local_chatbot_is_told_sensitive_results() {
    let page = chat_page(Kind::LocalChatbot);
    let text = visible(&page);
    let line = at(&text, LOCAL_CHATBOT);
    assert!(
        at(&text, "The chatbot runs on") < line,
        "the line is not under the chatbot's: {text:.3000}"
    );
    assert!(!text.contains(HOSTED_CHATBOT), "{text:.3000}");
}

/// Parent #72, what the user sees: "A hosted chatbot that submitted a
/// sensitive goal is told it ended ... and the kernel's card beside it shows
/// the result." The owner sees all of it (non-goal: "Do not hide anything on
/// the dashboard").
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_card_of_a_sensitive_goal_shows_its_result_to_the_owner() {
    let page = chat_page(Kind::HostedChatbot);
    let text = visible(&page);
    let card = &text[at(&text, "A goal the chatbot submitted has completed")..];
    assert!(card.contains(CHAT_RESULT), "{card:.600}");
}

/// Behavior: "A status read from a kernel older than part 1 ... → no mark,
/// and no error." The chat view: drawn, its chatbot line as today.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_chat_view_from_an_older_kernel_shows_no_error() {
    let page = chat_page(Kind::Older);
    assert_no_error(&page);
    let text = visible(&page);
    at(&text, "The chatbot runs on");
    at(&text, "A goal the chatbot submitted has completed");
}

// -- the read the pages use ---------------------------------------------------

/// Behavior: "A pack's mark comes from `StatusView.sensitive_packs` in the
/// status read." The server hands the page the kernel's status as it gave
/// it, the marks with it. No browser needed.
#[test]
fn the_status_read_carries_the_kernel_s_marks_to_the_page() {
    let d = Dashboard::start(Fixed::new(Kind::LocalChatbot), Options::default()).unwrap();
    let path = d.link.split_once(&d.addr.to_string()).unwrap().1.to_owned();
    let r = get(d.addr, &path, &[]);
    assert_eq!(r.status, 303, "{}", r.body);
    let token = r
        .header("Location")
        .unwrap()
        .strip_prefix("/#session=")
        .unwrap()
        .to_owned();
    let r = get(d.addr, "/api/status", &[common::bearer(&token)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(body["sensitive_packs"], json!(["health"]));
    assert_eq!(body["chatbot"]["adapter"], "on-this-machine");
    let local: Vec<(&str, bool)> = body["adapters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["name"].as_str().unwrap(), a["local"].as_bool().unwrap()))
        .collect();
    assert_eq!(local, [("on-this-machine", true), ("provider", false)]);
}
