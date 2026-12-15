//! Functional tests for issue #91 (K-11, D-110): the human channel's log
//! search pages backwards, `SearchLog` with `before_seq`, and the
//! dashboard's `GET /api/search?before=N` does the same. Written from the
//! brief alone, before the build. They run the real binaries, with scripted
//! models. Windows only until the Linux sandbox exists (D-26).
//!
//! The requests are built from the protocol's JSON, as a caller of the
//! human channel sends them, so a field the build has not added yet fails
//! each test that uses it rather than the whole file.
//!
//! What a search should return is worked out from the log itself
//! (`Kernel::log`), by the rules the brief states: the filters, then the
//! newest `limit` matches below `before_seq`, oldest first, and `more` when a
//! match was left out below them.
//!
//! Run alone: `cargo test -p by-your-leave --test k11_search_before`
#![cfg(windows)]

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{Kernel, KernelOptions};
use by_your_leave::log::{Event, GoalId};
use by_your_leave::protocol::human::{HumanRequest, HumanResponse};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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
        cmd.args(["build", "-q"]);
        for p in [
            "byleave",
            "by-your-leave-agent",
            "by-your-leave-model-scripted",
            "by-your-leave-dashboard",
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

const NOTES: &str = "NOTES-WRITER";
const ERRANDS: &str = "ERRANDS-LISTER";
const ORCH: &str = "ORCHESTRATOR-ROUTES";

/// A word that appears only in the descriptions of the goals that carry it.
const MARK: &str = "QZVMARK";

/// Two packs, `notes` and `errands`, each with one role woken by its goals,
/// and an orchestrator that routes a goal into one goal for each pack: goals
/// beneath the one submitted.
fn setup(root: &Path) -> PathBuf {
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
    let rules = json!([
        { "when_contains": NOTES, "text": work(json!({ "summary": "a note" })) },
        { "when_contains": ERRANDS, "text": work(json!({ "summary": "a list" })) },
        { "when_contains": ORCH, "text": work(json!({ "goals": [
            { "pack": "notes", "description": "Write the note" },
            { "pack": "errands", "description": "Plan the errand" }
        ] })) }
    ]);
    let cfg = json!({
        "packs": ["notes", "errands"],
        "pack_dirs": ["packs"],
        "adapters": { "scripted": { "command": bin("byleave-model-scripted") } },
        "models": { "m": {
            "adapter": "scripted",
            "settings": { "model": "scripted-m", "rules": rules },
            "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
        } },
        "orchestrator": { "model": "m", "instructions": ORCH }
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

fn goal_id(v: &Value) -> GoalId {
    v["goal"].as_str().unwrap().parse().unwrap()
}

/// The owner submits a goal to the orchestrator, which routes it into two
/// goals beneath it, and the kernel runs until idle.
fn submit_routed(k: &mut Kernel, description: &str) -> GoalId {
    let g = goal_id(&ok(k.handle_human(HumanRequest::SubmitGoal {
        description: description.into(),
        project: None,
        simulate: false,
        pack: None,
    })));
    k.run_until_idle().unwrap();
    g
}

/// The owner opens a root goal that stays open: one `goal.submitted`, and no
/// role woken.
fn open_root(k: &mut Kernel, description: &str) -> GoalId {
    goal_id(&ok(k.handle_human(HumanRequest::OpenRoot {
        description: description.into(),
        budgets: None,
    })))
}

/// A log with two routed goal trees, open roots between and after them,
/// some of them carrying `MARK`, and some closed. Returns the kernel and the
/// first routed goal.
fn busy(root: &Path) -> (Kernel, GoalId) {
    let cfg = setup(root);
    let mut k = open(root, &cfg);
    let tree = submit_routed(&mut k, "Tree A: sort out the week");
    for i in 0..4 {
        let r = open_root(&mut k, &format!("Root {i} {MARK}"));
        if i % 2 == 0 {
            ok(k.handle_human(HumanRequest::CloseRoot {
                goal: r.to_string(),
                reason: Some("done".into()),
            }));
        }
    }
    submit_routed(&mut k, "Tree B: plan the weekend");
    for i in 4..8 {
        open_root(&mut k, &format!("Root {i} {MARK}"));
        open_root(&mut k, &format!("Plain root {i}"));
    }
    (k, tree)
}

fn events(k: &Kernel) -> Vec<Event> {
    k.log().read_all().unwrap()
}

/// The seqs of the log's events that `keep` matches, oldest first.
fn matching(k: &Kernel, keep: impl Fn(&Event) -> bool) -> Vec<u64> {
    events(k)
        .iter()
        .filter(|e| keep(e))
        .map(|e| e.seq)
        .collect()
}

fn newest_seq(k: &Kernel) -> u64 {
    events(k).last().unwrap().seq
}

/// The brief's backward page over `matches` (oldest first): the newest
/// `limit` of those below `before`, oldest first, and whether older ones
/// were left out.
fn backward(matches: &[u64], before: u64, limit: usize) -> (Vec<u64>, bool) {
    let below: Vec<u64> = matches.iter().copied().filter(|s| *s < before).collect();
    let start = below.len().saturating_sub(limit);
    (below[start..].to_vec(), below.len() > limit)
}

/// A goal and the goals beneath it, from the `parent` of each goal's
/// `goal.submitted`.
fn tree_of(k: &Kernel, goal: GoalId) -> BTreeSet<GoalId> {
    let ev = events(k);
    let mut tree = BTreeSet::from([goal]);
    let mut grew = true;
    while grew {
        grew = false;
        for e in ev.iter().filter(|e| e.event_type == "goal.submitted") {
            let parent: Option<GoalId> = e.payload["parent"].as_str().and_then(|p| p.parse().ok());
            if let (Some(p), Some(g)) = (parent, e.goal)
                && tree.contains(&p)
                && tree.insert(g.goal_id)
            {
                grew = true;
            }
        }
    }
    tree
}

/// `SearchLog` as a caller of the human channel sends it, with `fields`.
fn search_request(fields: Value) -> HumanRequest {
    let mut request = json!({ "op": "search_log" });
    for (key, v) in fields.as_object().unwrap() {
        request[key] = v.clone();
    }
    serde_json::from_value(request).expect("a SearchLog request")
}

fn search(k: &mut Kernel, fields: Value) -> HumanResponse {
    k.handle_human(search_request(fields))
}

/// The seqs of a search result's events, in the order given, and its `more`.
fn page_of(result: &Value) -> (Vec<u64>, bool) {
    let seqs = result["events"]
        .as_array()
        .unwrap_or_else(|| panic!("no events: {result}"))
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    let more = result["more"]
        .as_bool()
        .unwrap_or_else(|| panic!("no more: {result}"));
    (seqs, more)
}

fn page(k: &mut Kernel, fields: Value) -> (Vec<u64>, bool) {
    page_of(&ok(search(k, fields)))
}

// ---------------------------------------------------------------------------
// Done when
// ---------------------------------------------------------------------------

/// Done when: "`SearchLog` with `before_seq: N` returns the newest matching
/// events whose `seq` is lower than N, at most `limit` of them, **oldest
/// first**."
#[test]
fn before_seq_returns_the_newest_matches_below_it_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let all = matching(&k, |_| true);
    let before = all[all.len() / 2];
    let (seqs, _) = page(&mut k, json!({ "before_seq": before, "limit": 4 }));
    let (want, _) = backward(&all, before, 4);
    assert_eq!(want.len(), 4, "the fixture has enough events below N");
    assert_eq!(seqs, want);
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "oldest first: {seqs:?}"
    );
    assert!(seqs.iter().all(|s| *s < before));
}

/// Done when: "`more` is `true` when older matching events exist below the
/// oldest one returned".
#[test]
fn more_is_true_when_older_matches_lie_below_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let submitted = matching(&k, |e| e.event_type == "goal.submitted");
    let before = *submitted.last().unwrap();
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "before_seq": before, "limit": 2 }),
    );
    assert!(submitted.len() > 3, "older matches exist below the page");
    assert_eq!(seqs, backward(&submitted, before, 2).0);
    assert!(more);
}

/// Done when: "`more` is ... `false` otherwise": the page reaches the oldest
/// match, whether it holds exactly `limit` of them or fewer.
#[test]
fn more_is_false_when_the_page_holds_the_oldest_match() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let submitted = matching(&k, |e| e.event_type == "goal.submitted");
    assert!(submitted.len() > 4);
    // Exactly `limit` matches below N.
    let before = submitted[3];
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "before_seq": before, "limit": 3 }),
    );
    assert_eq!(seqs, submitted[..3].to_vec());
    assert!(!more, "nothing older than the page");
    // Fewer than `limit`.
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "before_seq": before, "limit": 10 }),
    );
    assert_eq!(seqs, submitted[..3].to_vec());
    assert!(!more);
}

/// Done when: "`SearchLog` with both `after_seq` and `before_seq` is refused
/// with an error".
#[test]
fn after_seq_and_before_seq_together_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let newest = newest_seq(&k);
    for (after, before) in [(2, newest), (2, 10), (10, 2)] {
        let r = search(&mut k, json!({ "after_seq": after, "before_seq": before }));
        assert!(
            matches!(r, HumanResponse::Error { .. }),
            "after {after} and before {before}: {r:?}"
        );
    }
}

/// Done when: "Without `before_seq`, the search behaves exactly as today,
/// `more` included." Today: the oldest matches after `after_seq`, up to
/// `limit`, and whether there are `more`. Met today; it guards the change.
#[test]
fn without_before_seq_the_search_pages_forward_as_today() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let all = matching(&k, |_| true);
    let (seqs, more) = page(&mut k, json!({ "after_seq": 2, "limit": 3 }));
    let want: Vec<u64> = all.iter().copied().filter(|s| *s > 2).take(3).collect();
    assert_eq!(seqs, want);
    assert!(more);
    // From the start, to the end: the oldest first, and no more.
    let (seqs, more) = page(&mut k, json!({ "limit": all.len() as u64 }));
    assert_eq!(seqs, all);
    assert!(!more);
    let submitted = matching(&k, |e| e.event_type == "goal.submitted");
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "after_seq": submitted[1] }),
    );
    assert_eq!(seqs, submitted[2..].to_vec());
    assert!(!more);
}

/// What the user sees and does: "asks for `before=<the seq of the oldest
/// event it holds>`. It gets the page just before it, oldest first, ready to
/// prepend. It calls again with the new oldest `seq` until `more` is false."
#[test]
fn paging_back_from_the_newest_until_no_more_gathers_every_match_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let goal_events = matching(&k, |e| e.event_type.starts_with("goal."));
    let mut held: Vec<u64> = Vec::new();
    let mut before = newest_seq(&k) + 1;
    for _ in 0..=goal_events.len() {
        let (seqs, more) = page(
            &mut k,
            json!({ "event_type": "goal.*", "before_seq": before, "limit": 3 }),
        );
        assert!(!seqs.is_empty(), "a page before {before}");
        held.splice(0..0, seqs);
        before = held[0];
        if !more {
            break;
        }
    }
    assert_eq!(held, goal_events, "every match, once, in order");
}

// ---------------------------------------------------------------------------
// Behavior: the filters
// ---------------------------------------------------------------------------

/// Behavior: "The filters (`event_type` ...) apply to backward paging exactly
/// as to forward paging."
#[test]
fn the_type_filter_applies_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let submitted = matching(&k, |e| e.event_type == "goal.submitted");
    let before = submitted[submitted.len() - 2];
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "before_seq": before, "limit": 3 }),
    );
    assert_eq!((seqs, more), backward(&submitted, before, 3));
}

/// Behavior: "The filters (`event_type`, with its `prefix*` form ...) apply
/// to backward paging exactly as to forward paging."
#[test]
fn the_type_prefix_filter_applies_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let ev = events(&k);
    let types: BTreeSet<&str> = ev
        .iter()
        .filter(|e| e.event_type.starts_with("goal."))
        .map(|e| e.event_type.as_str())
        .collect();
    assert!(
        types.len() > 1,
        "the prefix covers several types: {types:?}"
    );
    let goal_events = matching(&k, |e| e.event_type.starts_with("goal."));
    let before = goal_events[goal_events.len() - 3];
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "goal.*", "before_seq": before, "limit": 5 }),
    );
    assert_eq!((seqs, more), backward(&goal_events, before, 5));
}

/// Behavior: "The filters (... `goal`, meaning the goal and the goals beneath
/// it ...) apply to backward paging exactly as to forward paging."
#[test]
fn the_goal_filter_applies_backwards_to_the_goal_and_the_goals_beneath_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, tree_a) = busy(dir.path());
    let tree = tree_of(&k, tree_a);
    assert_eq!(tree.len(), 3, "the goal and the two routed beneath it");
    let in_tree = matching(&k, |e| e.goal.is_some_and(|g| tree.contains(&g.goal_id)));
    // N above the whole tree: the page must reach into the goals beneath.
    let before = newest_seq(&k) + 1;
    let limit = in_tree.len() - 1;
    let (seqs, more) = page(
        &mut k,
        json!({ "goal": tree_a.to_string(), "before_seq": before, "limit": limit }),
    );
    assert_eq!((seqs.clone(), more), backward(&in_tree, before, limit));
    let beneath = matching(&k, |e| {
        e.goal
            .is_some_and(|g| g.goal_id != tree_a && tree.contains(&g.goal_id))
    });
    assert!(
        seqs.iter().any(|s| beneath.contains(s)),
        "the goals beneath are searched too: {seqs:?}"
    );
}

/// Behavior: "The filters (... `text`) apply to backward paging exactly as
/// to forward paging."
#[test]
fn the_text_filter_applies_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let marked = matching(&k, |e| {
        e.payload.to_string().contains(MARK)
            || serde_json::to_string(&e.actor).unwrap().contains(MARK)
    });
    assert!(marked.len() >= 8, "{marked:?}");
    let before = marked[marked.len() - 2];
    let (seqs, more) = page(
        &mut k,
        json!({ "text": MARK, "before_seq": before, "limit": 3 }),
    );
    assert_eq!((seqs, more), backward(&marked, before, 3));
}

// ---------------------------------------------------------------------------
// Behavior: the limit
// ---------------------------------------------------------------------------

/// Behavior: "`limit` keeps its default (100) ... in both directions."
#[test]
fn the_limit_defaults_to_100_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    for i in 0..130 {
        open_root(&mut k, &format!("Root {i}"));
    }
    let all = matching(&k, |_| true);
    let before = newest_seq(&k);
    let (seqs, more) = page(&mut k, json!({ "before_seq": before }));
    assert_eq!(seqs.len(), 100);
    assert_eq!((seqs, more), backward(&all, before, 100));
}

/// Behavior: "`limit` keeps ... its clamp (1 to the existing maximum) in both
/// directions": a limit of 0 gives one event.
#[test]
fn a_limit_of_0_is_raised_to_1_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let all = matching(&k, |_| true);
    let before = all[all.len() / 2];
    let (seqs, more) = page(&mut k, json!({ "before_seq": before, "limit": 0 }));
    assert_eq!((seqs, more), backward(&all, before, 1));
}

/// Behavior: "`limit` keeps ... its clamp (1 to the existing maximum) in both
/// directions": a limit above the maximum gives as many events backwards as
/// forwards.
#[test]
fn a_limit_above_the_maximum_is_clamped_backwards_as_forwards() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let mut k = open(dir.path(), &cfg);
    let huge = u64::MAX;
    let mut forward = (Vec::new(), false);
    // Open roots until the forward search, asked for every event, stops at
    // its maximum.
    for i in 0.. {
        open_root(&mut k, &format!("Root {i}"));
        if i % 250 == 249 {
            forward = page(&mut k, json!({ "limit": huge }));
            if forward.1 {
                break;
            }
            assert!(i < 20_000, "the forward search never clamped");
        }
    }
    let max = forward.0.len();
    let all = matching(&k, |_| true);
    let before = newest_seq(&k) + 1;
    let (seqs, more) = page(&mut k, json!({ "before_seq": before, "limit": huge }));
    assert_eq!(seqs.len(), max, "clamped to the forward search's maximum");
    assert_eq!((seqs, more), backward(&all, before, max));
}

// ---------------------------------------------------------------------------
// Behavior: the edges
// ---------------------------------------------------------------------------

/// Behavior: "`before_seq` 0 or 1: no event can qualify → an empty list, and
/// `more` false."
#[test]
fn before_seq_0_or_1_gives_nothing_and_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    for before in [0, 1] {
        let (seqs, more) = page(&mut k, json!({ "before_seq": before }));
        assert!(seqs.is_empty(), "before {before}: {seqs:?}");
        assert!(!more, "before {before}");
    }
}

/// Behavior: "`before_seq` above the newest event's `seq` → the newest
/// matches in the whole log."
#[test]
fn before_seq_above_the_newest_gives_the_newest_matches() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let all = matching(&k, |_| true);
    let newest = newest_seq(&k);
    let (seqs, more) = page(&mut k, json!({ "before_seq": newest + 1000, "limit": 5 }));
    assert_eq!(seqs, all[all.len() - 5..].to_vec());
    assert_eq!(seqs.last(), Some(&newest));
    assert!(more);
    let submitted = matching(&k, |e| e.event_type == "goal.submitted");
    let (seqs, _) = page(
        &mut k,
        json!({ "event_type": "goal.submitted", "before_seq": u64::MAX, "limit": 2 }),
    );
    assert_eq!(seqs, submitted[submitted.len() - 2..].to_vec());
}

/// Behavior: "No matches → `events` empty, `more` false." Matches exist, but
/// none below N.
#[test]
fn no_matches_below_before_seq_gives_nothing_and_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let (mut k, _) = busy(dir.path());
    let marked = matching(&k, |e| e.payload.to_string().contains(MARK));
    let before = marked[0];
    let (seqs, more) = page(&mut k, json!({ "text": MARK, "before_seq": before }));
    assert!(seqs.is_empty(), "{seqs:?}");
    assert!(!more);
    let above = newest_seq(&k) + 1;
    let (seqs, more) = page(
        &mut k,
        json!({ "event_type": "no.such.type", "before_seq": above }),
    );
    assert!(seqs.is_empty() && !more);
}

// ---------------------------------------------------------------------------
// The dashboard: `GET /api/search?before=N`, against the real kernel
// ---------------------------------------------------------------------------

/// Stops a program this test started when the test ends, however it ends.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_kernel(data: &Path, cfg: &Path) -> Killed {
    let kernel = Command::new(bin("byleave"))
        .args(["run", "--data"])
        .arg(data)
        .arg("--config")
        .arg(cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let kernel = Killed(kernel);
    let deadline = Instant::now() + Duration::from_secs(60);
    while human::connect(data).is_err() {
        assert!(Instant::now() < deadline, "the kernel did not start");
        std::thread::sleep(Duration::from_millis(200));
    }
    kernel
}

fn ask(data: &Path, request: HumanRequest) -> Value {
    match human::request(data, request).unwrap() {
        HumanResponse::Ok { result } => result,
        other => panic!("{other:?}"),
    }
}

fn get(addr: SocketAddr, path: &str, token: &str) -> (u16, String) {
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        body.to_owned(),
    )
}

/// `byleave-dashboard` on `data`, and a session on it.
fn dashboard(data: &Path) -> (Killed, SocketAddr, String) {
    let mut server = Command::new(bin("byleave-dashboard"))
        .arg("--data")
        .arg(data)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = server.stdout.take().unwrap();
    let server = Killed(server);
    let mut link = String::new();
    BufReader::new(stdout).read_line(&mut link).unwrap();
    let (host, path) = link
        .trim()
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let addr: SocketAddr = host.parse().unwrap();
    let mut c = TcpStream::connect(addr).unwrap();
    write!(
        c,
        "GET /{path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    c.read_to_string(&mut raw).unwrap();
    let token = raw
        .lines()
        .find_map(|l| l.strip_prefix("Location: /#session="))
        .unwrap_or_else(|| panic!("no session: {raw}"))
        .to_owned();
    (server, addr, token)
}

/// A running kernel whose log holds twelve open roots, every third one
/// carrying `MARK`, and a dashboard on it.
struct Served {
    data: PathBuf,
    addr: SocketAddr,
    token: String,
    // Dropped in this order: the dashboard, then the kernel.
    _server: Killed,
    _kernel: Killed,
    _dir: tempfile::TempDir,
}

fn served() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let cfg = setup(dir.path());
    let data = dir.path().join("data");
    bin("byleave-agent");
    let kernel = start_kernel(&data, &cfg);
    for i in 0..12 {
        let description = if i % 3 == 0 {
            format!("Root {i} {MARK}")
        } else {
            format!("Root {i}")
        };
        ask(
            &data,
            HumanRequest::OpenRoot {
                description,
                budgets: None,
            },
        );
    }
    let (server, addr, token) = dashboard(&data);
    Served {
        data,
        addr,
        token,
        _server: server,
        _kernel: kernel,
        _dir: dir,
    }
}

impl Served {
    fn get(&self, path: &str) -> (u16, String) {
        get(self.addr, path, &self.token)
    }

    /// A search through the dashboard that it answers 200.
    fn search(&self, query: &str) -> Value {
        let (status, body) = self.get(&format!("/api/search?{query}"));
        assert_eq!(status, 200, "{query}: {body}");
        serde_json::from_str(&body).unwrap()
    }

    /// Every event in the log, from the kernel.
    fn all(&self) -> Vec<Value> {
        ask(&self.data, search_request(json!({ "limit": 1000 })))["events"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// Done when: "`GET /api/search?before=N` (with the other parameters as
/// today) does the same through the dashboard."
#[test]
fn the_dashboard_pages_backwards_with_before() {
    let s = served();
    let all: Vec<u64> = s.all().iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    let before = all[all.len() - 3];

    let read = s.search(&format!("before={before}&limit=4"));
    assert_eq!(page_of(&read), backward(&all, before, 4));
    // The kernel's read, as the kernel gives it.
    assert_eq!(
        read,
        ask(
            &s.data,
            search_request(json!({ "before_seq": before, "limit": 4 }))
        )
    );

    // With the other parameters: the type and the text.
    let marked: Vec<u64> = s
        .all()
        .iter()
        .filter(|e| e["payload"].to_string().contains(MARK))
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(marked.len(), 4, "{marked:?}");
    let before = marked[3];
    let read = s.search(&format!(
        "type=goal.submitted&text={MARK}&before={before}&limit=2"
    ));
    assert_eq!(page_of(&read), (marked[1..3].to_vec(), true));
    let read = s.search(&format!("type=goal.*&text={MARK}&before={before}&limit=3"));
    assert_eq!(page_of(&read), (marked[..3].to_vec(), false));
}

/// Done when: "`GET /api/search?after=…&before=…` answers 400."
#[test]
fn the_dashboard_answers_400_to_after_and_before_together() {
    let s = served();
    for query in [
        "after=2&before=10",
        "before=10&after=2",
        "after=10&before=2",
    ] {
        let (status, body) = s.get(&format!("/api/search?{query}"));
        assert_eq!(status, 400, "{query}: {body}");
    }
}

/// Behavior: "A `before` that is not a number is ignored by `/api/search`, as
/// `after` is today." Met today, where `before` is no parameter at all; it
/// guards the change.
#[test]
fn the_dashboard_ignores_a_before_that_is_not_a_number() {
    let s = served();
    for bad in ["abc", "-3", "1.5", ""] {
        assert_eq!(
            s.search(&format!("before={bad}&limit=3")),
            s.search("limit=3"),
            "before={bad}"
        );
        // Not taken as a `before` beside an `after`: not refused.
        assert_eq!(
            s.search(&format!("after=2&before={bad}&limit=3")),
            s.search("after=2&limit=3"),
            "after=2&before={bad}"
        );
    }
}
