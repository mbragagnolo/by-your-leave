//! Stage C part 2 exit criteria (`docs/ROADMAP.md`): actions from the
//! dashboard (D-94). These run the server against a stand-in kernel and a
//! stand-in for `byleave`, on every platform; `chat_c2_dashboard.rs` in the
//! kernel's tests runs the real ones, on Windows.

mod common;

use by_your_leave_dashboard::{
    ByleaveLauncher, Handover, Launcher, Options, RELEASE_REASON, may_send,
};
use by_your_leave_protocol::human::{HumanRequest, RootBudgets};
use common::*;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

/// Records each hand-over instead of starting `byleave`.
#[derive(Default)]
struct Recorder(Mutex<Vec<Handover>>);

impl Launcher for Recorder {
    fn launch(&self, handover: &Handover) -> Result<(), String> {
        self.0.lock().unwrap().push(handover.clone());
        Ok(())
    }
}

impl Recorder {
    fn started(&self) -> Vec<Handover> {
        self.0.lock().unwrap().clone()
    }
}

fn post(addr: SocketAddr, token: &str, path: &str, body: &str) -> Reply {
    send_body(
        addr,
        "POST",
        path,
        &[bearer(token), ("Content-Type", "application/json".into())],
        body,
    )
}

/// A server with a recorder for `byleave`, on a kernel with one action
/// waiting and the kill switch not engaged.
fn with_byleave() -> (
    Arc<Stand>,
    Arc<Recorder>,
    by_your_leave_dashboard::Dashboard,
    String,
) {
    let kernel = Stand::new();
    {
        let mut s = kernel.status.lock().unwrap();
        s["escalations"] = json!([{
            "id": "esc-1", "kind": "action", "goal": "g1", "pack": "notes", "role": "writer",
            "question": "May the writer publish?", "options": ["approve", "reject"],
            "tool": "t.publish", "arguments": { "to": "the site" }, "class": 2, "events": []
        }, {
            "id": "esc-2", "kind": "question", "goal": "g1", "pack": "notes", "role": "writer",
            "question": "Which one?", "options": ["-x", "first"], "events": []
        }]);
    }
    let recorder = Arc::new(Recorder::default());
    let (d, token) = started(
        kernel.clone(),
        Options {
            launcher: Some(recorder.clone() as Arc<dyn Launcher>),
            ..Options::default()
        },
    );
    (kernel, recorder, d, token)
}

fn sent(kernel: &Stand) -> Vec<HumanRequest> {
    kernel.requests.lock().unwrap().clone()
}

/// A goal entered on a page is sent to the kernel as a goal over the human
/// channel, which records the human as its actor (FR-OWN-5); filed under an
/// open root, it is filed there. A body with anything else is refused and
/// sends nothing.
#[test]
fn a_goal_entered_on_a_page_reaches_the_kernel_as_the_human_s_goal() {
    let (kernel, _, d, token) = with_byleave();
    let r = post(
        d.addr,
        &token,
        "/api/goals",
        r#"{"description":"Write a note","pack":"notes","project":"garden"}"#,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = post(
        d.addr,
        &token,
        "/api/goals",
        r#"{"description":"The next chapter","under":"root-1"}"#,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let goals: Vec<HumanRequest> = sent(&kernel)
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                HumanRequest::SubmitGoal { .. } | HumanRequest::FileGoal { .. }
            )
        })
        .collect();
    assert_eq!(
        goals,
        vec![
            HumanRequest::SubmitGoal {
                description: "Write a note".into(),
                project: Some("garden".into()),
                simulate: false,
                pack: Some("notes".into()),
            },
            HumanRequest::FileGoal {
                under: "root-1".into(),
                description: "The next chapter".into(),
                project: None,
                simulate: false,
                pack: None,
            },
        ]
    );
    let before = sent(&kernel).len();
    for bad in [
        r#"{"description":""}"#,
        r#"{"pack":"notes"}"#,
        r#"{"description":"x","simulate":true}"#,
        r#"{"description":"x","actor":"client"}"#,
        r#"{"description":5}"#,
        r#"["description"]"#,
        "description=x",
    ] {
        let r = post(d.addr, &token, "/api/goals", bad);
        assert_eq!(r.status, 400, "{bad}: {}", r.body);
    }
    assert_eq!(sent(&kernel).len(), before, "a refused goal sent something");
}

/// A goal is cancelled and the kill switch engaged from a page: neither
/// decides anything (D-65). Each needs its reason.
#[test]
fn a_goal_is_cancelled_and_the_kill_switch_engaged_from_a_page() {
    let (kernel, recorder, d, token) = with_byleave();
    let r = post(
        d.addr,
        &token,
        "/api/cancel",
        r#"{"goal":"g1","reason":"not needed"}"#,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let r = post(
        d.addr,
        &token,
        "/api/kill",
        r#"{"reason":"stop everything"}"#,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    let requests = sent(&kernel);
    assert!(requests.contains(&HumanRequest::CancelGoal {
        goal: "g1".into(),
        reason: "not needed".into()
    }));
    assert!(requests.contains(&HumanRequest::EngageKillSwitch {
        reason: "stop everything".into()
    }));
    for (path, bad) in [
        ("/api/cancel", r#"{"goal":"g1"}"#),
        ("/api/kill", r#"{}"#),
        ("/api/kill", r#"{"reason":"x","release":true}"#),
    ] {
        assert_eq!(post(d.addr, &token, path, bad).status, 400, "{path} {bad}");
    }
    assert!(recorder.started().is_empty());
}

/// The owner chooses an option on a card: the server checks it is an option
/// of a pending escalation and starts `byleave` with it. It sends the kernel
/// nothing that decides: the request the kernel acts on comes from
/// `byleave`. Until then the card stays pending.
#[test]
fn a_card_s_option_is_handed_to_byleave_and_the_server_decides_nothing() {
    let (kernel, recorder, d, token) = with_byleave();
    let r = post(
        d.addr,
        &token,
        "/api/handover",
        r#"{"escalation":"esc-1","answer":"approve"}"#,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(
        recorder.started(),
        vec![Handover::Answer {
            escalation: "esc-1".into(),
            answer: "approve".into()
        }]
    );
    for r in sent(&kernel) {
        assert!(may_send(&r), "the server sent the kernel {r:?}");
    }
    // The kernel decided nothing, so the card is still there to draw.
    let status: Value =
        serde_json::from_str(&get(d.addr, "/api/status", &[bearer(&token)]).body).unwrap();
    assert_eq!(status["escalations"][0]["id"], "esc-1");
}

/// The route that starts `byleave` takes the identifier of a pending
/// escalation with one of its options, or the release of an engaged kill
/// switch, and nothing else: no note, no command, no path, no view.
/// Anything else is refused and starts nothing.
#[test]
fn the_hand_over_takes_what_is_decided_and_nothing_else() {
    let (_, recorder, d, token) = with_byleave();
    let huge = format!(
        r#"{{"escalation":"esc-1","answer":"approve","x":"{}"}}"#,
        "a".repeat(20_000)
    );
    for (bad, status) in [
        (r#"{"escalation":"esc-9","answer":"approve"}"#, 409),
        (r#"{"escalation":"esc-1","answer":"maybe"}"#, 400),
        (r#"{"escalation":"esc-1","answer":"APPROVE"}"#, 400),
        (
            r#"{"escalation":"esc-1","answer":"approve","note":"and more"}"#,
            400,
        ),
        (
            r#"{"escalation":"esc-1","answer":"approve","command":"calc.exe"}"#,
            400,
        ),
        (
            r#"{"escalation":"esc-1","answer":"approve","data":"C:\\other"}"#,
            400,
        ),
        (
            r#"{"escalation":"esc-1","answer":"approve","view":{"tool":"x"}}"#,
            400,
        ),
        (r#"{"escalation":"esc-1","answer":["approve"]}"#, 400),
        (r#"{"escalation":"esc-1"}"#, 400),
        (r#"{"answer":"approve"}"#, 400),
        (r#"{"release":true,"escalation":"esc-1"}"#, 400),
        (r#"{"release":"yes"}"#, 400),
        (r#"{"release":false}"#, 400),
        // An option that would read as a flag on `byleave`'s command line.
        (r#"{"escalation":"esc-2","answer":"-x"}"#, 400),
        // The kill switch is not engaged.
        (r#"{"release":true}"#, 409),
        ("approve", 400),
        ("", 400),
        (huge.as_str(), 413),
    ] {
        let r = post(d.addr, &token, "/api/handover", bad);
        assert_eq!(r.status, status, "{bad:.80}: {}", r.body);
    }
    assert!(recorder.started().is_empty(), "{:?}", recorder.started());
    // A question's option that reads plainly is handed over like any other.
    let r = post(
        d.addr,
        &token,
        "/api/handover",
        r#"{"escalation":"esc-2","answer":"first"}"#,
    );
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(recorder.started().len(), 1);
}

/// The kill switch is engaged from a page; releasing it is a decision, so
/// it is handed over to `byleave`, and the server does not send it.
#[test]
fn the_release_of_the_kill_switch_is_handed_over_to_byleave() {
    let (kernel, recorder, d, token) = with_byleave();
    kernel.status.lock().unwrap()["kill_switch"] = json!("stop everything");
    let r = post(d.addr, &token, "/api/handover", r#"{"release":true}"#);
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(recorder.started(), vec![Handover::Release]);
    assert!(
        !sent(&kernel)
            .iter()
            .any(|r| matches!(r, HumanRequest::ReleaseKillSwitch { .. }))
    );
}

/// A server given no `byleave` refuses every decision and starts nothing.
#[test]
fn without_byleave_a_decision_is_refused() {
    let kernel = Stand::new();
    let (d, token) = started(kernel, Options::default());
    let r = post(
        d.addr,
        &token,
        "/api/handover",
        r#"{"escalation":"esc-1","answer":"approve"}"#,
    );
    assert_eq!(r.status, 501, "{}", r.body);
}

/// `byleave` is started with the server's own data folder, from its
/// configuration, and with what the page chose as arguments of their own:
/// no command interpreter reads them.
#[test]
fn byleave_gets_the_server_s_data_folder_and_the_choice_as_arguments_of_their_own() {
    let data = std::path::PathBuf::from(r"C:\the server's data\kernel");
    let launcher = ByleaveLauncher {
        exe: "byleave.exe".into(),
        data: data.clone(),
    };
    let os = |v: &[&str]| -> Vec<OsString> { v.iter().map(OsString::from).collect() };
    let mut want = os(&["answer", "--data"]);
    want.push(data.clone().into());
    want.extend(os(&["a b & c\"", "approve", "--window"]));
    assert_eq!(
        launcher.args(&Handover::Answer {
            escalation: "a b & c\"".into(),
            answer: "approve".into(),
        }),
        want
    );
    let mut want = os(&["release", "--data"]);
    want.push(data.into());
    want.extend(os(&["--reason", RELEASE_REASON, "--window"]));
    assert_eq!(launcher.args(&Handover::Release), want);
    // A `byleave` that is not there is an error, not a fallback.
    let missing = ByleaveLauncher {
        exe: std::env::temp_dir().join("no-such-byleave-here.exe"),
        data: ".".into(),
    };
    assert!(missing.launch(&Handover::Release).is_err());
}

/// The server has no route that sends an operation D-65 lists: none of them
/// is among the requests it may send.
#[test]
fn the_server_sends_no_operation_that_decides() {
    let budgets = RootBudgets {
        spend_micros: Some(1),
        ..RootBudgets::default()
    };
    let deciding = [
        HumanRequest::Answer {
            escalation: "e".into(),
            answer: "approve".into(),
            note: None,
        },
        HumanRequest::SetPolicy {
            key: "threshold".into(),
            value: json!(3),
            pack: None,
            global: false,
        },
        HumanRequest::OpenRoot {
            description: "r".into(),
            budgets: Some(budgets.clone()),
        },
        HumanRequest::ReopenRoot {
            goal: "r".into(),
            budgets: budgets.clone(),
        },
        HumanRequest::SetRootBudget {
            goal: "r".into(),
            key: "budget.actions".into(),
            value: json!(1),
        },
        HumanRequest::Undo { action: "a".into() },
        HumanRequest::LoadPack { name: "p".into() },
        HumanRequest::RemovePack { name: "p".into() },
        HumanRequest::ReleaseKillSwitch { reason: "r".into() },
        HumanRequest::AcceptKnowledge {
            proposal: "k".into(),
            note: None,
        },
        HumanRequest::RejectKnowledge {
            proposal: "k".into(),
            reason: "r".into(),
        },
        HumanRequest::RevertKnowledge {
            skill: "s".into(),
            reason: "r".into(),
        },
        HumanRequest::EnrolDevice {
            name: "d".into(),
            public_key: "00".into(),
            recover: false,
        },
        HumanRequest::RevokeDevice {
            name: "d".into(),
            reason: "r".into(),
        },
        HumanRequest::Prepare {
            request: Box::new(HumanRequest::ReleaseKillSwitch { reason: "r".into() }),
            device: "d".into(),
        },
        HumanRequest::Signed {
            challenge: "c".into(),
            signature: "00".into(),
        },
    ];
    for r in &deciding {
        assert!(!may_send(r), "the server may send {r:?}");
    }
    for r in [
        HumanRequest::SubmitGoal {
            description: "x".into(),
            project: None,
            simulate: false,
            pack: None,
        },
        HumanRequest::CancelGoal {
            goal: "g".into(),
            reason: "r".into(),
        },
        HumanRequest::EngageKillSwitch { reason: "r".into() },
    ] {
        assert!(may_send(&r), "{r:?}");
    }
}

/// The built-in pages ask only for the server's routes. A decision goes
/// through the hand-over, never through a route of its own.
#[test]
fn the_pages_ask_only_for_the_server_s_routes() {
    let js = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("pages/app.js"),
    )
    .unwrap();
    let routes = [
        "/api/status",
        "/api/tree",
        "/api/result",
        "/api/trace",
        "/api/search",
        "/api/events",
        "/api/me",
        "/api/reconnect",
        "/api/goals",
        "/api/cancel",
        "/api/kill",
        "/api/handover",
        "/api/say",
        "/api/phones",
        "/api/phones/add",
        "/api/phones/qr",
        "/api/phones/remove",
        // #142: "Enrol…", and whether this computer is enrolled.
        "/api/phones/enrol",
        "/api/devices",
        "/api/replay-runs",
        "/api/replay-run",
    ];
    let mut asked = Vec::new();
    for (i, _) in js.match_indices("'/api/") {
        let rest = &js[i + 1..];
        let end = rest.find(['\'', '?']).unwrap();
        asked.push(&rest[..end]);
    }
    assert!(asked.contains(&"/api/handover"), "{asked:?}");
    for a in &asked {
        assert!(routes.contains(a), "the pages ask for {a}");
    }
}
