//! Functional tests for issue #80, part 2 of #78 (FR-BOT-4): the dashboard's
//! read-only Replays view of chat replay runs, and the two reads it uses,
//! `GET /api/replay-runs` and `GET /api/replay-run?run=ID`. Written from the
//! brief alone, before the build.
//!
//! The server's reads are tested against a stand-in kernel that answers
//! `HumanRequest::ReplayRuns` as the real kernel shapes it (part 1, #79);
//! `chat_replay_dashboard.rs` in the kernel's tests runs them against the
//! real one. The pages are drawn by a real browser, headless Edge (or the one
//! `BYLEAVE_BROWSER` names), from the built-in `app.js`: those tests are
//! ignored by default, as CI installs no browser.
//!
//! Run alone: `cargo test -p by-your-leave-dashboard --test chat_replay_view -- --include-ignored --test-threads=2`

mod common;

use by_your_leave_dashboard::{Dashboard, Kernel, Options, may_send};
use by_your_leave_protocol::human::{HumanRequest, HumanResponse};
use common::{Reply, bearer, get, send};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// -- the runs, as the kernel's `ReplayRuns` read gives them --------------------

/// Three runs, newest first: one still running, one finished, one stopped.
const RUN_RUNNING: &str = "019b1c00-0000-7000-8000-000000000003";
const RUN_MAIN: &str = "019b1c00-0000-7000-8000-000000000002";
const RUN_STOPPED: &str = "019b1c00-0000-7000-8000-000000000001";
/// An id of a run's form that no run has.
const UNKNOWN_RUN: &str = "019b1c00-0000-7000-8000-0000000000ff";

// Days, in milliseconds since the epoch (UTC).
const DEC_01: i64 = 1_796_083_200_000;
const DEC_07: i64 = 1_796_601_600_000;
const DEC_09_END: i64 = 1_796_860_799_999;
const DEC_12_9AM: i64 = 1_797_066_000_000;
const DEC_13_END: i64 = 1_797_206_399_999;
const DEC_14: i64 = 1_797_206_400_000;
const DEC_14_END: i64 = 1_797_292_799_999;
const MINUTE: i64 = 60_000;

/// The goal whose end woke the main run's second turn: a sensitive one.
const SENSITIVE_GOAL: &str = "a1111111-1111-7111-8111-111111111111";

// Markup in what the kernel hands over: a turn's trigger, its recorded reply,
// a candidate's reply and a reason.
const TRIGGER_MARKUP: &str = "TRIGGER-FOUR <b>tb</b> <script>document.title='RAN-T'</script>";
const RECORDED_MARKUP: &str =
    "RECORDED-FOUR <i>ri</i> <img src=x onerror=\"document.title='RAN-R'\">";
const REPLY_MARKUP: &str = "QWEN-FOUR <b>bold</b> <script>document.title='RAN-Q'</script>";
const REASON_MARKUP: &str =
    "CLAUDE-THREE-REFUSED <b>budget</b> <img src=y onerror=\"document.title='RAN-C'\">";

const QWEN_THREE_FAILED: &str = "QWEN-THREE-FAILED the model timed out";

/// A sensitive turn's recorded reply and its local candidate's: long, so a
/// page cutting them would lose their ends.
fn recorded_two() -> String {
    format!(
        "RECORDED-TWO {} THE-END-OF-RECORDED-TWO",
        "word ".repeat(2000)
    )
}

fn qwen_two() -> String {
    format!("QWEN-TWO {} THE-END-OF-QWEN-TWO", "word ".repeat(2000))
}

fn totals(replies: u64, failed_or_refused: u64, left_out: u64, tokens: u64, time_ms: u64) -> Value {
    json!({ "replies": replies, "failed_or_refused": failed_or_refused, "left_out": left_out,
            "tokens": tokens, "time_ms": time_ms })
}

fn owner(text: &str) -> Value {
    json!({ "from": "owner", "text": text })
}

fn reply(replay: &str, text: &str, requests: Value) -> Value {
    json!({ "replay": replay, "reply": text, "requests": requests })
}

fn turn(
    invocation: &str,
    time_ms: i64,
    trigger: Value,
    recorded: Value,
    candidates: Value,
) -> Value {
    json!({ "invocation": invocation, "time_ms": time_ms, "trigger": trigger,
            "recorded": recorded, "candidates": candidates })
}

/// The finished run, against `qwen` (local) and `claude` (hosted), with its
/// four turns as the kernel reads them.
fn main_run() -> Value {
    let t = |k: i64| DEC_12_9AM + k * MINUTE;
    json!({
        "id": RUN_MAIN,
        "time_ms": DEC_13_END - 10 * 3_600_000,
        "since_ms": DEC_07,
        "until_ms": DEC_13_END,
        "models": ["qwen", "claude"],
        "limit": 50,
        "status": "finished",
        "left_by_limit": 0,
        "totals": {
            "qwen": totals(3, 1, 0, 812, 4_000),
            "claude": totals(2, 1, 1, 640, 3_000),
        },
        "turns": [
            turn("i-1", t(1), owner("TRIGGER-ONE: what is on today?"),
                 json!({ "reply": "RECORDED-ONE" }),
                 json!({
                     "qwen": reply("r-q1", "QWEN-ONE", json!([
                         { "op": "submit_goal", "description": "Write the weekly note" },
                         { "op": "search_log", "text": "note" }
                     ])),
                     "claude": reply("r-c1", "CLAUDE-ONE", json!([])),
                 })),
            turn("i-2", t(2),
                 json!({ "from": "kernel", "text": format!("goal {SENSITIVE_GOAL} completed") }),
                 json!({ "reply": recorded_two() }),
                 json!({
                     "qwen": reply("r-q2", &qwen_two(), json!([])),
                     "claude": { "left_out": "sensitive" },
                 })),
            turn("i-3", t(3), owner("TRIGGER-THREE: and tomorrow?"),
                 json!({ "reply": "RECORDED-THREE" }),
                 json!({
                     "qwen": { "replay": "r-q3", "failed": QWEN_THREE_FAILED },
                     "claude": { "refused": REASON_MARKUP },
                 })),
            turn("i-4", t(4), owner(TRIGGER_MARKUP),
                 json!({ "reply": RECORDED_MARKUP }),
                 json!({
                     "qwen": reply("r-q4", REPLY_MARKUP, json!([
                         { "op": "cancel_goal", "goal": SENSITIVE_GOAL, "reason": "done" }
                     ])),
                     "claude": reply("r-c4", "CLAUDE-FOUR", json!([])),
                 })),
        ],
    })
}

/// A run still going, against `gemma`: two turns replayed, the third not yet.
fn running_run() -> Value {
    let t = |k: i64| DEC_14 + 9 * 3_600_000 + k * MINUTE;
    json!({
        "id": RUN_RUNNING,
        "time_ms": DEC_14 + 10 * 3_600_000,
        "since_ms": DEC_14,
        "until_ms": DEC_14_END,
        "models": ["gemma"],
        "limit": 50,
        "status": "running",
        "left_by_limit": 0,
        "totals": { "gemma": totals(2, 0, 0, 300, 2_000) },
        "turns": [
            turn("j-1", t(1), owner("RUNNING-TRIGGER-ONE"),
                 json!({ "reply": "RUNNING-RECORDED-ONE" }),
                 json!({ "gemma": reply("r-g1", "GEMMA-ONE", json!([])) })),
            turn("j-2", t(2), owner("RUNNING-TRIGGER-TWO"),
                 json!({ "reply": "RUNNING-RECORDED-TWO" }),
                 json!({ "gemma": reply("r-g2", "GEMMA-TWO", json!([])) })),
            turn("j-3", t(3), owner("RUNNING-TRIGGER-THREE"),
                 json!({ "reply": "RUNNING-RECORDED-THREE" }),
                 json!({ "gemma": { "not_replayed": true } })),
        ],
    })
}

/// A run stopped with the kernel, against `mistral`.
fn stopped_run() -> Value {
    json!({
        "id": RUN_STOPPED,
        "time_ms": DEC_09_END - 16 * 3_600_000,
        "since_ms": DEC_01,
        "until_ms": DEC_09_END,
        "models": ["mistral"],
        "limit": 50,
        "status": "stopped",
        "left_by_limit": 0,
        "totals": { "mistral": totals(0, 0, 0, 0, 0) },
        "turns": [
            turn("k-1", DEC_01 + 3_600_000, owner("STOPPED-TRIGGER-ONE"),
                 json!({ "reply": "STOPPED-RECORDED-ONE" }),
                 json!({ "mistral": { "not_replayed": true } })),
        ],
    })
}

fn without_turns(mut run: Value) -> Value {
    run.as_object_mut().unwrap().remove("turns");
    run
}

/// What the kernel's `ReplayRuns` read gives with no `run`: the runs, newest
/// first, with their totals and without their turns.
fn listed() -> Value {
    json!([
        without_turns(running_run()),
        without_turns(main_run()),
        without_turns(stopped_run())
    ])
}

/// What the stand-in kernel holds.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// The three runs above.
    Runs,
    /// No run made yet.
    Empty,
}

/// A stand-in kernel that answers the reads the pages make, as the real
/// kernel shapes them, and streams nothing.
struct Fixed {
    kind: Kind,
    requests: Mutex<Vec<HumanRequest>>,
    stream: Mutex<Vec<Sender<Value>>>,
}

impl Fixed {
    fn new(kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            kind,
            requests: Mutex::new(Vec::new()),
            stream: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<HumanRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn status(&self) -> Value {
        json!({
            "goals": [], "escalations": [],
            "policy": { "pack": "notes", "threshold": 2, "budget_spend_micros": 1,
                        "budget_model_calls": 1, "budget_actions": 1 },
            "packs": [], "days": [], "open_roots": [],
            "kill_switch": null,
            "chatbot": null,
            "last_seq": 20,
        })
    }

    fn run(&self, id: &str) -> Option<Value> {
        if self.kind == Kind::Empty {
            return None;
        }
        [running_run(), main_run(), stopped_run()]
            .into_iter()
            .find(|r| r["id"] == id)
    }
}

impl Kernel for Fixed {
    fn request(&self, request: HumanRequest) -> Result<HumanResponse, String> {
        self.requests.lock().unwrap().push(request.clone());
        let ok = |result| Ok(HumanResponse::Ok { result });
        match request {
            HumanRequest::Status => ok(self.status()),
            HumanRequest::ReplayRuns { run: None } => match self.kind {
                Kind::Runs => ok(listed()),
                Kind::Empty => ok(json!([])),
            },
            // As the kernel answers an unknown run.
            HumanRequest::ReplayRuns { run: Some(id) } => match self.run(&id) {
                Some(r) => ok(r),
                None => Ok(HumanResponse::Error {
                    message: format!("there is no replay run `{id}`"),
                }),
            },
            HumanRequest::SearchLog { .. } => ok(json!({ "events": [], "more": false })),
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
fn started(kernel: Arc<Fixed>) -> (Dashboard, String) {
    let d = Dashboard::start(kernel, Options::default()).unwrap();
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

fn json_of(r: &Reply) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

fn run_reads(kernel: &Fixed) -> Vec<Option<String>> {
    kernel
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            HumanRequest::ReplayRuns { run } => Some(run),
            _ => None,
        })
        .collect()
}

// -- the reads ----------------------------------------------------------------

/// Done when: "`GET /api/replay-runs` returns the runs, newest first".
/// Behavior: "Both routes read through the kernel
/// (`HumanRequest::ReplayRuns`), as the other reads do".
#[test]
fn the_runs_read_returns_the_kernel_s_runs_newest_first() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    let r = get(d.addr, "/api/replay-runs", &[bearer(&token)]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    let body = json_of(&r);
    let ids: Vec<&str> = body
        .as_array()
        .unwrap_or_else(|| panic!("not a list of runs: {body}"))
        .iter()
        .map(|run| run["id"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(ids, [RUN_RUNNING, RUN_MAIN, RUN_STOPPED], "{body}");
    assert_eq!(run_reads(&kernel), [None], "{:?}", kernel.asked());
    // A read: the server may send it, as it may its other reads.
    assert!(may_send(&HumanRequest::ReplayRuns { run: None }));
}

/// Done when: "`GET /api/replay-runs` returns the runs ..., each with: its
/// id, start time, window, candidates, status; its totals per candidate:
/// replies, failed or refused, left out, tokens, time."
#[test]
fn each_run_read_has_its_id_start_window_candidates_status_and_totals() {
    let (d, token) = started(Fixed::new(Kind::Runs));
    let r = get(d.addr, "/api/replay-runs", &[bearer(&token)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let body = json_of(&r);
    let main = body
        .as_array()
        .and_then(|runs| runs.iter().find(|run| run["id"] == RUN_MAIN))
        .unwrap_or_else(|| panic!("no run {RUN_MAIN}: {body}"));
    assert_eq!(main["time_ms"], main_run()["time_ms"], "{main}");
    assert_eq!(main["since_ms"], DEC_07, "{main}");
    assert_eq!(main["until_ms"], DEC_13_END, "{main}");
    assert_eq!(main["models"], json!(["qwen", "claude"]), "{main}");
    assert_eq!(main["status"], "finished", "{main}");
    assert_eq!(
        main["totals"]["qwen"],
        totals(3, 1, 0, 812, 4_000),
        "{main}"
    );
    assert_eq!(
        main["totals"]["claude"],
        totals(2, 1, 1, 640, 3_000),
        "{main}"
    );
}

/// Done when: "`GET /api/replay-run?run=ID` returns one run with its turns."
#[test]
fn the_run_read_returns_one_run_with_its_turns() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    let r = get(
        d.addr,
        &format!("/api/replay-run?run={RUN_MAIN}"),
        &[bearer(&token)],
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.header("Content-Type").as_deref(),
        Some("application/json; charset=utf-8")
    );
    let body = json_of(&r);
    assert_eq!(body, main_run());
    assert_eq!(body["turns"].as_array().map(Vec::len), Some(4), "{body}");
    assert_eq!(
        run_reads(&kernel),
        [Some(RUN_MAIN.to_owned())],
        "{:?}",
        kernel.asked()
    );
    assert!(may_send(&HumanRequest::ReplayRuns {
        run: Some(RUN_MAIN.into())
    }));
}

/// Done when: "`GET /api/replay-run?run=ID` ... an unknown id → 404."
#[test]
fn the_run_read_of_an_unknown_id_is_404() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    // The route is there: a known run is read.
    let known = get(
        d.addr,
        &format!("/api/replay-run?run={RUN_MAIN}"),
        &[bearer(&token)],
    );
    assert_eq!(known.status, 200, "{}", known.body);
    let r = get(
        d.addr,
        &format!("/api/replay-run?run={UNKNOWN_RUN}"),
        &[bearer(&token)],
    );
    assert_eq!(r.status, 404, "{}", r.body);
    // It is the kernel that knows no such run.
    assert!(
        run_reads(&kernel).contains(&Some(UNKNOWN_RUN.to_owned())),
        "{:?}",
        kernel.asked()
    );
}

/// Done when: "`GET /api/replay-run?run=ID` ... no `run=` → 400."
#[test]
fn the_run_read_with_no_run_is_400() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    let r = get(d.addr, "/api/replay-run", &[bearer(&token)]);
    assert_eq!(r.status, 400, "{}", r.body);
    let r = get(d.addr, "/api/replay-run?other=1", &[bearer(&token)]);
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        !kernel
            .asked()
            .iter()
            .any(|r| matches!(r, HumanRequest::ReplayRuns { run: Some(_) })),
        "a read with no run reached the kernel as one run's: {:?}",
        kernel.asked()
    );
}

/// Done when: "No route starts, stops or changes a run. A `POST` to either
/// path → 405." Non-goal: "No button, form or POST route that starts, stops
/// or reruns a run."
#[test]
fn a_post_to_either_replay_route_is_405_and_starts_nothing() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    let start =
        json!({ "since_ms": DEC_07, "until_ms": DEC_13_END, "models": ["qwen"] }).to_string();
    for path in [
        "/api/replay-runs".to_owned(),
        format!("/api/replay-run?run={RUN_MAIN}"),
    ] {
        for method in ["POST", "PUT", "DELETE"] {
            let r = common::send_body(d.addr, method, &path, &[bearer(&token)], &start);
            assert_eq!(r.status, 405, "{method} {path}: {}", r.body);
        }
    }
    assert!(
        !kernel.asked().iter().any(|r| matches!(
            r,
            HumanRequest::ChatReplay { .. } | HumanRequest::ReplayRuns { .. }
        )),
        "a write reached the kernel: {:?}",
        kernel.asked()
    );
    // Nor may the server send the kernel a run to start.
    assert!(!may_send(&HumanRequest::ChatReplay {
        since_ms: DEC_07,
        until_ms: DEC_13_END,
        models: vec!["qwen".into()],
        limit: None,
        plan: false,
    }));
}

/// Behavior: "Both routes read through the kernel ..., as the other reads
/// do": refused as the other reads are, with no session, a wrong one,
/// another site or another host, and none of it reaches the kernel.
#[test]
fn the_replay_reads_are_refused_as_the_other_reads_are() {
    let kernel = Fixed::new(Kind::Runs);
    let (d, token) = started(kernel.clone());
    let port = d.addr.port();
    for path in [
        "/api/replay-runs".to_owned(),
        format!("/api/replay-run?run={RUN_MAIN}"),
    ] {
        // The route is there for the owner's page.
        assert_eq!(get(d.addr, &path, &[bearer(&token)]).status, 200, "{path}");
        let before = run_reads(&kernel).len();
        for auth in [vec![], vec![bearer("wrong")]] {
            let r = send(d.addr, "GET", &path, &auth);
            assert_eq!(r.status, 401, "{path} {auth:?}: {}", r.body);
        }
        for foreign in [
            ("Host", format!("localhost:{port}")),
            ("Origin", "http://evil.example".to_owned()),
            ("Sec-Fetch-Site", "cross-site".to_owned()),
        ] {
            let r = send(d.addr, "GET", &path, &[bearer(&token), foreign.clone()]);
            assert_eq!(r.status, 403, "{path} {foreign:?}: {}", r.body);
        }
        assert_eq!(
            run_reads(&kernel).len(),
            before,
            "a refused read reached the kernel: {:?}",
            kernel.asked()
        );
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

/// A scratch folder or file, removed however the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(what: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "byleave-replays-{what}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        )))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What the owner does once the page is connected.
#[derive(Default)]
struct Drive {
    /// Click the navigation's "Replays" link.
    replays: bool,
    /// Then click the link in the runs table's row that holds this text.
    row: Option<&'static str>,
    /// Then wait until the view holds this text.
    ready: Option<&'static str>,
    /// Then measure where these texts are drawn ...
    markers: Vec<String>,
    /// ... and every element whose whole text is one of these.
    names: Vec<&'static str>,
    /// Do it all on a phone: in a window of its own, 390 CSS pixels wide,
    /// opened from the page once it is signed in. Headless Edge will not
    /// make a browser window narrower than about 500 pixels; a popup it
    /// will. What is measured there is copied back to the page.
    phone: bool,
}

/// The script the owner's clicks are made by, added after `app.js`. It
/// measures last, into `<pre id="measured">`, as JSON.
fn drive_js(drive: &Drive) -> String {
    let plan = json!({
        "replays": drive.replays,
        "row": drive.row,
        "ready": drive.ready,
        "markers": drive.markers,
        "names": drive.names,
        "measure": !drive.markers.is_empty() || !drive.names.is_empty(),
        "phone": drive.phone,
    });
    format!(
        r#"'use strict';
(function () {{
  const plan = {plan};
  const main = () => document.getElementById('main');
  // On a phone: the owner's steps run in a window of its own, opened from
  // the signed-in page (the session is kept for the address), whose page is
  // 390 CSS pixels wide: 16 more for the window's frame. Headless Edge sets
  // a window's page width only as it opens, and will not make a browser
  // window narrower than about 500 pixels; a popup it will.
  if (plan.phone && !window.opener) {{
    let phone = null;
    const size = document.createElement('p');
    size.id = 'phone-size';
    document.body.append(size);
    const t = setInterval(() => {{
      const c = document.getElementById('connection');
      if (!c || c.textContent !== 'Connected to the kernel') return;
      if (!phone) {{
        phone = window.open('/', 'phone', 'popup,width=406,height=844');
        if (!phone) {{ size.textContent = 'no phone window opened'; clearInterval(t); return; }}
        phone.resizeTo(406, 844);
        return;
      }}
      const m = phone.document && phone.document.getElementById('measured');
      if (!m) return;
      const pre = document.createElement('pre');
      pre.id = 'measured';
      pre.textContent = m.textContent;
      document.body.append(pre);
      clearInterval(t);
    }}, 100);
    return;
  }}
  function connected() {{
    const c = document.getElementById('connection');
    return !!c && c.textContent === 'Connected to the kernel';
  }}
  function replays() {{
    const b = Array.from(document.querySelectorAll('nav a, nav button'))
      .find((x) => x.textContent.trim() === 'Replays');
    if (!b) return false;
    b.click();
    return true;
  }}
  function openRow() {{
    const row = Array.from(main().querySelectorAll('tr, li'))
      .find((r) => r.textContent.includes(plan.row) && r.querySelector('a, button'));
    if (!row) return false;
    row.querySelector('a, button').click();
    return true;
  }}
  function ready() {{
    return main().textContent.includes(plan.ready);
  }}
  function box(r) {{
    return {{ left: r.left, right: r.right, top: r.top, bottom: r.bottom }};
  }}
  function at(marker) {{
    const walk = document.createTreeWalker(main(), NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {{
      const i = n.data.indexOf(marker);
      if (i >= 0) {{
        const range = document.createRange();
        range.setStart(n, i);
        range.setEnd(n, i + marker.length);
        return box(range.getBoundingClientRect());
      }}
    }}
    return null;
  }}
  function named(name) {{
    return Array.from(main().querySelectorAll('*'))
      .filter((e) => e.textContent.trim() === name
        && !Array.from(e.children).some((c) => c.textContent.trim() === name))
      .map((e) => box(e.getBoundingClientRect()));
  }}
  function measure() {{
    const out = {{
      width: window.innerWidth,
      ready: plan.ready ? main().textContent.includes(plan.ready) : null,
      main_width: main().clientWidth,
      main_scroll_width: main().scrollWidth,
      markers: {{}},
      names: {{}},
    }};
    for (const m of plan.markers) out.markers[m] = at(m);
    for (const n of plan.names) out.names[n] = named(n);
    const pre = document.createElement('pre');
    pre.id = 'measured';
    pre.textContent = JSON.stringify(out);
    document.body.append(pre);
    return true;
  }}
  const steps = [connected];
  if (plan.replays) steps.push(replays);
  if (plan.row) steps.push(openRow);
  if (plan.ready) steps.push(ready);
  if (plan.measure) steps.push(measure);
  let step = 0;
  const t = setInterval(() => {{
    while (step < steps.length && steps[step]()) step++;
    if (step >= steps.length) clearInterval(t);
  }}, 100);
}})();
"#
    )
}

/// A folder of pages: the built-in ones as they are, with the owner's
/// script added after `app.js`.
fn pages_driven(drive: &Drive) -> Scratch {
    let built_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("pages");
    let dir = Scratch::new("pages");
    std::fs::create_dir_all(&dir.0).unwrap();
    for f in ["app.js", "app.css"] {
        std::fs::copy(built_in.join(f), dir.0.join(f)).unwrap();
    }
    let index = std::fs::read_to_string(built_in.join("index.html")).unwrap();
    let app = "<script src=\"/app.js\" defer></script>";
    assert!(
        index.contains(app),
        "the built-in page loads app.js: {index}"
    );
    std::fs::write(
        dir.0.join("index.html"),
        index.replace(
            app,
            &format!("{app}\n<script src=\"/drive.js\" defer></script>"),
        ),
    )
    .unwrap();
    std::fs::write(dir.0.join("drive.js"), drive_js(drive)).unwrap();
    dir
}

/// How the browser is opened.
struct Window {
    width: u32,
    height: u32,
    /// Virtual time the page runs for, in milliseconds.
    budget_ms: u32,
}

const DESKTOP: Window = Window {
    width: 1280,
    height: 1000,
    budget_ms: 8000,
};

/// The page as headless Edge draws it from `kernel`, after the owner's
/// clicks and the page's scripts have run.
fn drawn_on(kernel: Arc<Fixed>, drive: &Drive, window: &Window) -> String {
    let pages = pages_driven(drive);
    let d = Dashboard::start(
        kernel,
        Options {
            pages: Some(pages.0.clone()),
            ..Options::default()
        },
    )
    .unwrap();
    let profile = Scratch::new("profile");
    let dump = Scratch::new("dom.html");
    let out = std::fs::File::create(&dump.0).unwrap();
    let mut edge = Stopped(
        Command::new(browser())
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check",
                "--hide-scrollbars",
                "--disable-popup-blocking",
                "--dump-dom",
            ])
            .arg(format!("--window-size={},{}", window.width, window.height))
            .arg(format!("--virtual-time-budget={}", window.budget_ms))
            .arg(format!("--user-data-dir={}", profile.0.display()))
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
    let page = std::fs::read_to_string(&dump.0).unwrap_or_default();
    drop(d);
    assert!(page.contains("Connected to the kernel"), "{page}");
    page
}

/// The text a reader sees in `html`: no tags, entities decoded, runs of
/// white space as one space.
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

/// The markup of the page's `<main>`: the view, without the navigation.
fn main_of(page: &str) -> &str {
    let at = page
        .find("<main")
        .unwrap_or_else(|| panic!("no <main>: {page}"));
    let end = page[at..].find("</main>").map_or(page.len(), |e| e + at);
    &page[at..end]
}

/// Where `needle` is in `text`, or a failure that shows the text.
fn at(text: &str, needle: &str) -> usize {
    text.find(needle)
        .unwrap_or_else(|| panic!("no {needle:?} in: {text:.4000}"))
}

/// The Replays view, reached by the navigation's link, as its `<main>`
/// markup.
fn replays_view(kind: Kind) -> String {
    let page = drawn_on(
        Fixed::new(kind),
        &Drive {
            replays: true,
            ..Drive::default()
        },
        &DESKTOP,
    );
    main_of(&page).to_owned()
}

/// A run's view, reached from its row in the Replays view: the whole page,
/// checked to be that view.
fn run_page(
    kernel: Arc<Fixed>,
    row: &'static str,
    ready: &'static str,
    drive: Drive,
    window: &Window,
) -> String {
    let phone = drive.phone;
    let page = drawn_on(
        kernel,
        &Drive {
            replays: true,
            row: Some(row),
            ready: Some(ready),
            ..drive
        },
        window,
    );
    let reached = if phone {
        // The phone's window measures only once it has reached the view.
        page.contains("<pre id=\"measured\">") && measured(&page)["ready"] == true
    } else {
        visible(main_of(&page)).contains(ready)
    };
    assert!(
        reached,
        "the run's view was not reached from its row: {}",
        visible(&page)
    );
    page
}

fn main_run_text() -> String {
    let page = run_page(
        Fixed::new(Kind::Runs),
        "claude",
        "TRIGGER-ONE",
        Drive::default(),
        &DESKTOP,
    );
    visible(main_of(&page))
}

/// Each row of the first table in `main`, as the text a reader sees.
fn rows(main: &str) -> Vec<String> {
    let at = main
        .find("<table")
        .unwrap_or_else(|| panic!("no table of runs: {}", visible(main)));
    let end = main[at..].find("</table>").map_or(main.len(), |e| e + at);
    main[at..end]
        .split("<tr")
        .skip(1)
        .map(|r| visible(&format!("<tr{r}")))
        .collect()
}

fn row_with(main: &str, needle: &str) -> String {
    rows(main)
        .into_iter()
        .find(|r| r.contains(needle))
        .unwrap_or_else(|| panic!("no row holds {needle:?}: {:?}", rows(main)))
}

/// A candidate's totals as the page writes them: "N replies · F failed or
/// refused · L left out · T tokens · S s", after the candidate's name. The
/// seconds are a number, whole or not.
#[derive(Debug, PartialEq)]
struct Shown {
    replies: u64,
    failed_or_refused: u64,
    left_out: u64,
    tokens: u64,
    seconds: f64,
}

fn number(s: &str) -> Option<(f64, &str)> {
    let n = s
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || *c == '.')
        .last()
        .map(|(i, _)| i + 1)?;
    Some((s[..n].parse().ok()?, &s[n..]))
}

fn parse_totals(s: &str) -> Option<Shown> {
    let (replies, s) = number(s)?;
    let s = s.strip_prefix(" replies · ")?;
    let (failed_or_refused, s) = number(s)?;
    let s = s.strip_prefix(" failed or refused · ")?;
    let (left_out, s) = number(s)?;
    let s = s.strip_prefix(" left out · ")?;
    let (tokens, s) = number(s)?;
    let s = s.strip_prefix(" tokens · ")?;
    let (seconds, s) = number(s)?;
    s.starts_with(" s").then_some(Shown {
        replies: replies as u64,
        failed_or_refused: failed_or_refused as u64,
        left_out: left_out as u64,
        tokens: tokens as u64,
        seconds,
    })
}

/// The totals written after `candidate`'s name in `text`, with where they
/// are: the name, then a few characters (": ", " "), then the totals.
fn totals_of(text: &str, candidate: &str) -> Option<(usize, Shown)> {
    text.match_indices(candidate).find_map(|(i, _)| {
        let rest = &text[i + candidate.len()..];
        let digit = rest.find(|c: char| c.is_ascii_digit())?;
        (digit <= 4)
            .then(|| parse_totals(&rest[digit..]))
            .flatten()
            .map(|t| (i, t))
    })
}

fn shown(replies: u64, failed_or_refused: u64, left_out: u64, tokens: u64, seconds: f64) -> Shown {
    Shown {
        replies,
        failed_or_refused,
        left_out,
        tokens,
        seconds,
    }
}

/// The texts of the buttons and links in `main`.
fn controls(main: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tag in ["button", "a"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut rest = main;
        while let Some(at) = rest.find(&open) {
            let after = &rest[at + open.len()..];
            if !after.starts_with([' ', '>']) {
                rest = after;
                continue;
            }
            let end = after.find(&close).unwrap_or(after.len());
            out.push(visible(&format!("{open}{}", &after[..end])));
            rest = &after[end..];
        }
    }
    out
}

/// No form, no field, and no button or link that starts, stops or reruns a
/// run.
fn assert_starts_nothing(main: &str) {
    for tag in ["<form", "<input", "<textarea", "<select"] {
        assert!(!main.contains(tag), "the view has a {tag}>: {main}");
    }
    for c in controls(main) {
        let l = c.to_lowercase();
        let words: Vec<&str> = l.split(|ch: char| !ch.is_alphabetic()).collect();
        assert!(
            !words
                .iter()
                .any(|w| ["start", "stop", "rerun", "restart", "cancel"].contains(w))
                && !l.contains("run again"),
            "the view has a control {c:?} that reads as starting or stopping a run"
        );
    }
}

// -- the navigation and the list of runs ---------------------------------------

/// Done when: "The dashboard's navigation has a **Replays** link. Its view
/// lists the runs". What the user sees: "a new **Replays** link beside the
/// dashboard's other views."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_navigation_has_a_replays_link_beside_the_other_views() {
    let page = drawn_on(Fixed::new(Kind::Runs), &Drive::default(), &DESKTOP);
    let at = page
        .find("<nav")
        .unwrap_or_else(|| panic!("no <nav>: {page}"));
    let nav = &page[at..page[at..].find("</nav>").unwrap() + at];
    let links = controls(nav);
    for view in ["Overview", "Chat", "Log", "Replays"] {
        assert!(
            links.iter().any(|l| l == view),
            "the navigation has no {view:?}: {links:?}"
        );
    }
}

/// Done when: "Its view lists the runs". What the user sees: "a table of
/// runs ... Each row links to its run." Newest first, as the read gives them.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_replays_view_lists_the_runs_newest_first_in_a_table() {
    let kernel = Fixed::new(Kind::Runs);
    let page = drawn_on(
        kernel.clone(),
        &Drive {
            replays: true,
            ..Drive::default()
        },
        &DESKTOP,
    );
    let main = main_of(&page);
    let rows = rows(main);
    let place = |needle: &str| {
        rows.iter()
            .position(|r| r.contains(needle))
            .unwrap_or_else(|| panic!("no row holds {needle:?}: {rows:?}"))
    };
    assert!(
        place("gemma") < place("claude") && place("claude") < place("mistral"),
        "the runs are not newest first: {rows:?}"
    );
    // The view reads them through the server.
    assert!(run_reads(&kernel).contains(&None), "{:?}", kernel.asked());
    // Each run's row has a link.
    for needle in ["gemma", "claude", "mistral"] {
        let at = main
            .split("<tr")
            .find(|r| visible(&format!("<tr{r}")).contains(needle))
            .unwrap();
        assert!(
            at.contains("<a") || at.contains("<button"),
            "the row of the run with {needle:?} links nowhere: {at}"
        );
    }
}

/// What the user sees: each row has "started, window, candidates, status
/// (`running`, `finished`, `stopped`)". The window as its first and last day,
/// `YYYY-MM-DD` [default].
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn each_run_s_row_shows_its_window_candidates_and_status() {
    let main = replays_view(Kind::Runs);
    let finished = row_with(&main, "claude");
    for words in ["2026-12-07", "2026-12-13", "qwen", "claude", "finished"] {
        assert!(finished.contains(words), "no {words:?} in {finished:?}");
    }
    let running = row_with(&main, "gemma");
    for words in ["2026-12-14", "running"] {
        assert!(running.contains(words), "no {words:?} in {running:?}");
    }
    let stopped = row_with(&main, "mistral");
    for words in ["2026-12-01", "2026-12-09", "stopped"] {
        assert!(stopped.contains(words), "no {words:?} in {stopped:?}");
    }
    assert!(!finished.contains("running") && !finished.contains("stopped"));
}

/// What the user sees: each row has, per candidate, "N replies · F failed or
/// refused · L left out · T tokens · S s".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn each_run_s_row_shows_its_totals_per_candidate() {
    let main = replays_view(Kind::Runs);
    let finished = row_with(&main, "claude");
    let of = |text: &str, candidate: &str| {
        totals_of(text, candidate)
            .unwrap_or_else(|| panic!("no totals for {candidate:?} in {text:?}"))
            .1
    };
    assert_eq!(of(&finished, "qwen"), shown(3, 1, 0, 812, 4.0));
    assert_eq!(of(&finished, "claude"), shown(2, 1, 1, 640, 3.0));
    let running = row_with(&main, "gemma");
    assert_eq!(of(&running, "gemma"), shown(2, 0, 0, 300, 2.0));
}

/// Done when: "with none, it says so: "No replay runs. Start one with
/// `byleave replay --chat`." [default wording]."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_replays_view_with_no_runs_says_so() {
    let main = replays_view(Kind::Empty);
    let text = visible(&main).replace('`', "");
    assert!(
        text.contains("No replay runs. Start one with byleave replay --chat."),
        "{text}"
    );
}

/// What the user sees: "Starting a run stays on the command line. The view
/// says so in one line under its heading [default]." The line names the
/// command, `byleave replay --chat` [default]. Non-goal: "No button, form or
/// POST route that starts, stops or reruns a run."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn the_replays_view_says_runs_start_on_the_command_line_and_has_no_start_control() {
    let main = replays_view(Kind::Runs);
    let text = visible(&main).replace('`', "");
    let heading = at(&text, "Replays");
    let line = at(&text, "byleave replay --chat");
    assert!(heading < line, "the line is not under the heading: {text}");
    assert!(
        line < at(&text, "gemma"),
        "the line is not above the runs: {text}"
    );
    assert_starts_nothing(&main);
}

// -- a run's view ---------------------------------------------------------------

/// Done when: "A run's view shows: the totals per candidate at the top".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_run_s_view_shows_its_totals_per_candidate_at_the_top() {
    let text = main_run_text();
    let first_turn = at(&text, "TRIGGER-ONE");
    let (qwen_at, qwen) =
        totals_of(&text, "qwen").unwrap_or_else(|| panic!("no totals for qwen: {text:.3000}"));
    let (claude_at, claude) =
        totals_of(&text, "claude").unwrap_or_else(|| panic!("no totals for claude: {text:.3000}"));
    assert_eq!(qwen, shown(3, 1, 0, 812, 4.0));
    assert_eq!(claude, shown(2, 1, 1, 640, 3.0));
    assert!(
        qwen_at < first_turn && claude_at < first_turn,
        "the totals are not above the turns: {text:.3000}"
    );
}

/// Done when: "then each turn in order, as a row: what woke the turn (the
/// owner's message, or the kernel's note), the recorded reply". What the user
/// sees: ""Owner: <message>" or "Kernel: <note>"; "Recorded: <reply>"".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_run_s_view_shows_each_turn_in_order_with_its_trigger_and_recorded_reply() {
    let text = main_run_text();
    let one = at(&text, "Owner: TRIGGER-ONE: what is on today?");
    let two = at(&text, &format!("Kernel: goal {SENSITIVE_GOAL} completed"));
    let three = at(&text, "Owner: TRIGGER-THREE: and tomorrow?");
    let four = at(&text, "Owner: TRIGGER-FOUR");
    assert!(
        one < two && two < three && three < four,
        "the turns are not in order: {text:.3000}"
    );
    let recorded_one = at(&text, "Recorded: RECORDED-ONE");
    let recorded_three = at(&text, "Recorded: RECORDED-THREE");
    assert!(one < recorded_one && recorded_one < two, "{text:.3000}");
    assert!(
        three < recorded_three && recorded_three < four,
        "{text:.3000}"
    );
    at(&text, "Recorded: RECORDED-TWO");
}

/// Done when: "... and one column per candidate. Each candidate column holds
/// its reply text". What the user sees: "a column per candidate, headed with
/// the binding's name." In the run's order, after the recorded reply.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_run_s_view_has_a_column_per_candidate_with_its_reply() {
    let text = main_run_text();
    let recorded = at(&text, "RECORDED-ONE");
    let qwen = at(&text, "QWEN-ONE");
    let claude = at(&text, "CLAUDE-ONE");
    assert!(recorded < qwen && qwen < claude, "{text:.3000}");
    assert!(claude < at(&text, "Kernel: goal"), "{text:.3000}");
    at(&text, "CLAUDE-FOUR");
}

/// The same, as drawn at desktop width (1280 px): "the recorded reply beside
/// each candidate's", each candidate's column headed with the binding's name
/// [default: side by side in that order, the name above the column].
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn at_desktop_width_the_candidates_replies_sit_beside_the_recorded_one_under_their_names() {
    let page = run_page(
        Fixed::new(Kind::Runs),
        "claude",
        "TRIGGER-ONE",
        Drive {
            markers: vec![
                "RECORDED-ONE".into(),
                "QWEN-ONE".into(),
                "CLAUDE-ONE".into(),
            ],
            names: vec!["qwen", "claude"],
            ..Drive::default()
        },
        &DESKTOP,
    );
    let m = measured(&page);
    let recorded = rect(&m, "RECORDED-ONE");
    let qwen = rect(&m, "QWEN-ONE");
    let claude = rect(&m, "CLAUDE-ONE");
    for (name, r) in [("qwen", &qwen), ("claude", &claude)] {
        assert!(
            overlaps_vertically(&recorded, r),
            "{name}'s reply is not beside the recorded one: {recorded:?} {r:?}"
        );
    }
    assert!(
        recorded.right <= qwen.left + 1.0 && qwen.right <= claude.left + 1.0,
        "the columns are not recorded, qwen, claude from left to right: {recorded:?} {qwen:?} {claude:?}"
    );
    for (name, reply) in [("qwen", &qwen), ("claude", &claude)] {
        let headed = m["names"][name]
            .as_array()
            .into_iter()
            .flatten()
            .map(to_rect)
            .any(|h| h.bottom <= reply.top + 1.0 && overlaps_horizontally(&h, reply));
        assert!(
            headed,
            "no heading {name:?} above its column: {} {reply:?}",
            m["names"][name]
        );
    }
}

/// Done when: "Each candidate column holds its reply text, or "failed: …"".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_candidate_whose_replay_failed_shows_failed_and_the_reason() {
    let text = main_run_text();
    let three = at(&text, "TRIGGER-THREE");
    let failed = at(&text, &format!("failed: {QWEN_THREE_FAILED}"));
    assert!(
        three < failed && failed < at(&text, "TRIGGER-FOUR"),
        "{text:.3000}"
    );
}

/// Done when: "... or "refused: …"".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_candidate_refused_shows_refused_and_the_reason() {
    let text = main_run_text();
    let three = at(&text, "TRIGGER-THREE");
    let refused = at(&text, "refused: CLAUDE-THREE-REFUSED");
    assert!(
        three < refused && refused < at(&text, "TRIGGER-FOUR"),
        "{text:.3000}"
    );
}

/// Done when: "... or "left out: sensitive"".
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_candidate_left_out_shows_left_out_sensitive() {
    let text = main_run_text();
    let two = at(&text, "Kernel: goal");
    let left = at(&text, "left out: sensitive");
    assert!(
        two < left && left < at(&text, "TRIGGER-THREE"),
        "{text:.3000}"
    );
    assert_eq!(
        text.matches("left out: sensitive").count(),
        1,
        "{text:.3000}"
    );
}

/// Done when: "A reply's proposed requests are listed under it as "Not
/// carried out:" with each request's `op` [default wording]." A reply that
/// proposed none has no such line.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_reply_s_proposed_requests_are_listed_under_it_as_not_carried_out() {
    let text = main_run_text();
    let qwen = at(&text, "QWEN-ONE");
    let claude = at(&text, "CLAUDE-ONE");
    let under = &text[qwen..claude];
    let line = at(under, "Not carried out:");
    for op in ["submit_goal", "search_log"] {
        assert!(
            under[line..].contains(op),
            "no {op:?} under qwen's reply: {under}"
        );
    }
    // claude's reply proposed nothing.
    let next = at(&text, "Kernel: goal");
    assert!(
        !text[claude..next].contains("Not carried out:"),
        "{text:.3000}"
    );
    // The fourth turn's reply proposed one.
    let four = &text[at(&text, "QWEN-FOUR")..at(&text, "CLAUDE-FOUR")];
    assert!(
        four.contains("Not carried out:") && four.contains("cancel_goal"),
        "{four}"
    );
    assert_eq!(text.matches("Not carried out:").count(), 2, "{text:.3000}");
}

/// Done when: "A reply holding markup (`<b>x</b>`, `<script>…</script>`)
/// shows the characters as text. Nothing is run, and no element is made from
/// it."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn markup_in_a_reply_shows_as_text_and_makes_no_element() {
    let page = run_page(
        Fixed::new(Kind::Runs),
        "claude",
        "TRIGGER-ONE",
        Drive::default(),
        &DESKTOP,
    );
    let main = main_of(&page);
    assert!(visible(main).contains(REPLY_MARKUP), "{}", visible(main));
    assert!(
        !main.contains("<b>bold"),
        "an element was made from the reply"
    );
    assert!(
        !main.contains("<script>document.title='RAN-Q'"),
        "an element was made from the reply"
    );
    assert!(
        page.contains("<title>By Your Leave</title>"),
        "a script ran"
    );
}

/// Behavior: "Every reply, trigger and reason is rendered with
/// `textContent` ..., never `innerHTML` (invariant 10)." The trigger, the
/// recorded reply and a reason.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn markup_in_a_trigger_a_recorded_reply_or_a_reason_shows_as_text() {
    let page = run_page(
        Fixed::new(Kind::Runs),
        "claude",
        "TRIGGER-ONE",
        Drive::default(),
        &DESKTOP,
    );
    let main = main_of(&page);
    let text = visible(main);
    for markup in [TRIGGER_MARKUP, RECORDED_MARKUP, REASON_MARKUP] {
        assert!(text.contains(markup), "no {markup:?} as text: {text:.3000}");
    }
    for element in [
        "<b>tb",
        "<i>ri",
        "<b>budget",
        "<img",
        "<script>document.title",
    ] {
        assert!(!main.contains(element), "an element was made: {element}");
    }
    assert!(
        page.contains("<title>By Your Leave</title>"),
        "a script ran"
    );
}

/// Behavior: "A sensitive turn's recorded reply and its local candidates'
/// replies are shown in full."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_sensitive_turn_s_recorded_reply_and_local_candidate_s_reply_are_shown_in_full() {
    let text = main_run_text();
    // The turn is the one left out for the hosted candidate.
    let two = at(&text, "Kernel: goal");
    assert!(text[two..].contains("left out: sensitive"), "{text:.3000}");
    for whole in [recorded_two(), qwen_two()] {
        assert!(
            text.contains(&visible(&whole)),
            "not shown in full: {:.80}…",
            whole
        );
    }
}

/// Behavior: "A running run shows its turns so far, and its status
/// `running`."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_running_run_s_view_shows_its_turns_so_far_and_running() {
    let page = run_page(
        Fixed::new(Kind::Runs),
        "gemma",
        "RUNNING-TRIGGER-ONE",
        Drive::default(),
        &DESKTOP,
    );
    let text = visible(main_of(&page));
    assert!(text.contains("running"), "{text:.3000}");
    for reply in ["GEMMA-ONE", "GEMMA-TWO"] {
        assert!(text.contains(reply), "no {reply:?}: {text:.3000}");
    }
    assert!(
        at(&text, "RUNNING-TRIGGER-ONE") < at(&text, "RUNNING-TRIGGER-TWO"),
        "{text:.3000}"
    );
}

/// Behavior: "The view does not poll: the owner reloads [default]." Over
/// 30 s of the page's time, the run is read once.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_running_run_s_view_does_not_poll() {
    let kernel = Fixed::new(Kind::Runs);
    run_page(
        kernel.clone(),
        "gemma",
        "RUNNING-TRIGGER-ONE",
        Drive::default(),
        &Window {
            budget_ms: 30_000,
            ..DESKTOP
        },
    );
    let reads = run_reads(&kernel)
        .into_iter()
        .filter(|r| r.as_deref() == Some(RUN_RUNNING))
        .count();
    assert_eq!(
        reads,
        1,
        "the run was read {reads} times: {:?}",
        kernel.asked()
    );
}

/// Non-goal: "No button, form or POST route that starts, stops or reruns a
/// run." A run's view, a running one's included.
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn a_run_s_view_has_no_control_that_starts_stops_or_reruns_it() {
    for (row, ready) in [("claude", "TRIGGER-ONE"), ("gemma", "RUNNING-TRIGGER-ONE")] {
        let page = run_page(
            Fixed::new(Kind::Runs),
            row,
            ready,
            Drive::default(),
            &DESKTOP,
        );
        assert_starts_nothing(main_of(&page));
    }
}

// -- at phone width -------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Rect {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

fn to_rect(v: &Value) -> Rect {
    let n = |k: &str| v[k].as_f64().unwrap_or_else(|| panic!("no {k} in {v}"));
    Rect {
        left: n("left"),
        right: n("right"),
        top: n("top"),
        bottom: n("bottom"),
    }
}

fn overlaps_vertically(a: &Rect, b: &Rect) -> bool {
    a.top < b.bottom && b.top < a.bottom
}

fn overlaps_horizontally(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right
}

/// What the page's script measured once the view was drawn.
fn measured(page: &str) -> Value {
    let at = page
        .find("<pre id=\"measured\">")
        .unwrap_or_else(|| panic!("nothing was measured: {}", visible(page)));
    let body = &page[at + "<pre id=\"measured\">".len()..];
    let body = &body[..body.find("</pre>").unwrap()];
    serde_json::from_str(&visible(body)).unwrap_or_else(|e| panic!("{e}: {body}"))
}

fn rect(m: &Value, marker: &str) -> Rect {
    let v = &m["markers"][marker];
    assert!(!v.is_null(), "{marker:?} is not drawn: {m}");
    to_rect(v)
}

/// Done when: "At phone width (390 px), the run's view shows the candidates'
/// replies stacked under the recorded one, not cut off [default]."
#[test]
#[ignore = "needs a browser: run with --include-ignored"]
fn at_phone_width_the_candidates_replies_are_stacked_under_the_recorded_one_not_cut_off() {
    let markers = [
        "RECORDED-ONE",
        "QWEN-ONE",
        "CLAUDE-ONE",
        "THE-END-OF-RECORDED-TWO",
        "THE-END-OF-QWEN-TWO",
    ];
    let page = run_page(
        Fixed::new(Kind::Runs),
        "claude",
        "TRIGGER-ONE",
        Drive {
            markers: markers.iter().map(|m| m.to_string()).collect(),
            phone: true,
            ..Drive::default()
        },
        &DESKTOP,
    );
    let m = measured(&page);
    let width = m["width"].as_f64().unwrap();
    assert_eq!(width, 390.0, "the page was not drawn at phone width");
    let recorded = rect(&m, "RECORDED-ONE");
    let qwen = rect(&m, "QWEN-ONE");
    let claude = rect(&m, "CLAUDE-ONE");
    for (name, r) in [("qwen", &qwen), ("claude", &claude)] {
        assert!(
            r.top >= recorded.bottom - 1.0,
            "{name}'s reply is not under the recorded one: {recorded:?} {r:?}"
        );
    }
    assert!(
        claude.top >= qwen.bottom - 1.0,
        "the candidates are not stacked: {qwen:?} {claude:?}"
    );
    for marker in markers {
        let r = rect(&m, marker);
        assert!(
            r.left >= -1.0 && r.right <= width + 1.0,
            "{marker:?} is cut off at {width} px: {r:?}"
        );
    }
    // The view itself fits: nothing in it runs past its edge.
    let main_width = m["main_width"].as_f64().unwrap();
    let main_scroll = m["main_scroll_width"].as_f64().unwrap();
    assert!(
        main_width <= width && main_scroll <= main_width + 1.0,
        "the run's view is wider than the phone: {main_scroll} in {main_width} of {width}"
    );
}
