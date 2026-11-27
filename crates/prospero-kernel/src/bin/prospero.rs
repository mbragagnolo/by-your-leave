//! The `prospero` command line: the kernel, and the first client of its human
//! channel (D-32).
//!
//! ```text
//! prospero sandbox install | remove          Agent network block (admin, once)
//! prospero sandbox check --data DIR          Self-test, showing each route
//! prospero run --data DIR --config FILE [--goal TEXT] [--pack NAME]
//!              [--project NAME] [--simulate] [--until-idle]
//!     Start the kernel and serve its channel. With --goal, submit it and stop
//!     when it is produced or failed; --pack names the pack it is for (needed
//!     when the configuration runs several), --project the project (D-40),
//!     --simulate runs it against simulators (FR-ACT-9). With --until-idle,
//!     stop when there is nothing left to do (an escalation waiting counts
//!     as nothing to do).
//!
//! The following talk to a running kernel. --pack may be left out while
//! one pack is loaded.
//! prospero submit --data DIR [--pack NAME] [--project NAME] [--simulate] TEXT
//! prospero undo --data DIR ACTION
//!     Undo an executed action, within its tool's undo window (FR-ACT-8).
//! prospero status --data DIR
//! prospero escalations --data DIR [--raw]
//! prospero answer --data DIR ID ANSWER [--note TEXT]
//!     ANSWER is `approve` or `reject` for an action, any text for a question.
//! prospero policy --data DIR [set KEY VALUE] [--pack NAME]
//! prospero pack --data DIR [load NAME | remove NAME]
//!     List the loaded packs; load a pack from the pack folders, or replace
//!     the loaded one, while the others keep running; or remove one with no
//!     open goals (FR-PACK-2).
//! prospero cancel --data DIR GOAL --reason TEXT
//!     Withdraw a goal and the goals beneath it.
//! prospero kill --data DIR --reason TEXT
//! prospero release --data DIR --reason TEXT
//! prospero events --data DIR --goal ID
//! prospero watch --data DIR [--after SEQ]
//!
//! The console (M8):
//! prospero log --data DIR [--type TYPE] [--goal ID] [--text TEXT] [--after SEQ]
//!              [--limit N]
//!     Search the log (FR-HUM-2). `--type action.*` matches by prefix; a goal
//!     matches its own events and those of the goals beneath it.
//! prospero trace --data DIR EVENT
//!     An event, the causes that led to it and everything it caused.
//! prospero tree --data DIR GOAL
//!     A goal, its tasks and the goals beneath it.
//! prospero samples --data DIR [--all]
//! prospero review --data DIR SAMPLE ok|concern [--note TEXT]
//!     Actions a role proposed that the policy let through without asking,
//!     sampled for review (FR-POL-8); with --all, those reviewed too. The
//!     kernel's own runs of a pack's check criteria are not sampled: they
//!     are the pack's checks, not a role's actions.
//! prospero knowledge --data DIR [accept ID [--note TEXT] | reject ID --reason TEXT
//!                    | revert SKILL --reason TEXT]
//!     The learner's proposals (FR-HUM-4), and what to do with them.
//! prospero replay --data DIR INVOCATION [--model BINDING]
//! prospero replays --data DIR [--invocation ID]
//!     Replay a role invocation, on its recorded responses or another model;
//!     nothing it proposes is acted on (FR-AUD-1 to FR-AUD-3).
//! prospero verify --data DIR
//!     Check the log's hash chain (FR-LOG-6). With no kernel running it
//!     reads the log itself, so it works on a log the kernel refuses.
//! ```

use prospero_kernel::config::Config;
use prospero_kernel::human;
use prospero_kernel::kernel::{CrashPoint, Kernel, KernelOptions};
use prospero_kernel::protocol::human::{
    EscalationView, HumanRequest, HumanResponse, PackView, StatusView,
};
use prospero_kernel::sandbox::{self, Sandbox};
use prospero_kernel::state::GoalStatus;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let result = match args.first().map(String::as_str) {
        Some("sandbox") => sandbox_cmd(rest),
        Some("run") => run(rest),
        Some(
            cmd @ ("submit" | "undo" | "status" | "escalations" | "answer" | "policy" | "pack"
            | "kill" | "release" | "events" | "watch" | "result" | "cancel" | "log"
            | "trace" | "tree" | "samples" | "review" | "knowledge" | "replay" | "replays"),
        ) => client(cmd, rest),
        Some("verify") => verify(rest),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "usage:
  prospero sandbox install | remove
  prospero sandbox check --data DIR
  prospero run --data DIR --config FILE [--goal TEXT] [--pack NAME] [--project NAME]
               [--simulate] [--until-idle]
  prospero submit --data DIR [--pack NAME] [--project NAME] [--simulate] TEXT
  prospero undo --data DIR ACTION
  prospero status --data DIR
  prospero escalations --data DIR [--raw]
  prospero answer --data DIR ID ANSWER [--note TEXT]
  prospero policy --data DIR [set KEY VALUE] [--pack NAME | --global]
  prospero result --data DIR GOAL
  prospero pack --data DIR [load NAME | remove NAME]
  prospero cancel --data DIR GOAL --reason TEXT
  prospero kill --data DIR --reason TEXT
  prospero release --data DIR --reason TEXT
  prospero events --data DIR --goal ID
  prospero watch --data DIR [--after SEQ]
  prospero log --data DIR [--type TYPE] [--goal ID] [--text TEXT] [--after SEQ] [--limit N]
  prospero trace --data DIR EVENT
  prospero tree --data DIR GOAL
  prospero samples --data DIR [--all]
  prospero review --data DIR SAMPLE ok|concern [--note TEXT]
  prospero knowledge --data DIR [accept ID [--note TEXT] | reject ID --reason TEXT
                     | revert SKILL --reason TEXT]
  prospero replay --data DIR INVOCATION [--model BINDING]
  prospero replays --data DIR [--invocation ID]
  prospero verify --data DIR";

/// Flags that take a value.
const VALUED: [&str; 13] = [
    "--pack",
    "--data",
    "--config",
    "--goal",
    "--note",
    "--reason",
    "--after",
    "--project",
    "--type",
    "--text",
    "--limit",
    "--model",
    "--invocation",
];

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Arguments that are not flags or flag values.
fn positionals(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if VALUED.contains(&a.as_str()) {
            skip = true;
        } else if !a.starts_with("--") {
            out.push(a.clone());
        }
    }
    out
}

fn data_dir(args: &[String]) -> Result<PathBuf, String> {
    flag(args, "--data")
        .map(PathBuf::from)
        .ok_or_else(|| USAGE.into())
}

fn sandbox_cmd(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        #[cfg(windows)]
        Some("install") => {
            for line in sandbox::wfp::install()? {
                println!("{line}");
            }
            println!(
                "Agent network block installed for profile `{}`.",
                sandbox::PROFILE
            );
            Ok(())
        }
        #[cfg(windows)]
        Some("remove") => {
            for line in sandbox::wfp::remove()? {
                println!("{line}");
            }
            println!("Agent network block removed.");
            Ok(())
        }
        Some("check") => {
            let data = data_dir(args)?;
            std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
            // The log must exist, or "cannot read the log" would prove nothing.
            drop(
                prospero_kernel::log::EventLog::open(data.join("log.db"))
                    .map_err(|e| e.to_string())?,
            );
            let options = KernelOptions::beside_current_exe().map_err(|e| e.to_string())?;
            let sb = Sandbox::prepare(&options.agent_exe, &data.join("sandbox").join("bin"))?;
            let report = sandbox::self_test(&sb, &data.join("log.db"), &data)?;
            for c in &report.checks {
                let verdict = match (c.result.open, sandbox::KNOWN_LIMITS.contains(&c.route)) {
                    (false, _) => "closed",
                    (true, true) => "KNOWN ",
                    (true, false) => "OPEN  ",
                };
                println!("{verdict}  {:<36} {}", c.route, c.result.detail);
            }
            if !report.known_open().is_empty() {
                println!(
                    "\nKNOWN: open on every Windows machine, and not closed by Prospero (D-44)."
                );
            }
            let open = report.open_routes();
            if open.is_empty() {
                println!("\nEvery route is closed.");
                Ok(())
            } else {
                Err(format!(
                    "\n{} route(s) open. The kernel will refuse to start.",
                    open.len()
                ))
            }
        }
        _ => Err(USAGE.into()),
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let data = data_dir(args)?;
    let config = Config::load(&PathBuf::from(flag(args, "--config").ok_or(USAGE)?))?;
    #[allow(unused_mut)]
    let mut options = KernelOptions::beside_current_exe().map_err(|e| e.to_string())?;
    // Fault injection for the crash-recovery tests. Debug builds only.
    #[cfg(debug_assertions)]
    if let Ok(spec) = std::env::var("PROSPERO_TEST_CRASH") {
        options.crash = CrashPoint::parse(&spec);
    }
    let _ = CrashPoint::parse; // used in debug builds

    let mut kernel = Kernel::open(&data, config, options).map_err(|e| e.to_string())?;
    let goal = match flag(args, "--goal") {
        Some(text) => Some(
            kernel
                .submit_to(
                    flag(args, "--pack").as_deref(),
                    &text,
                    flag(args, "--project").as_deref(),
                    has(args, "--simulate"),
                )
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };

    if has(args, "--until-idle") {
        kernel.run_until_idle().map_err(|e| e.to_string())?;
    } else {
        if goal.is_none() {
            println!("Kernel running on {}. Stop it with Ctrl+C.", data.display());
            if !kernel.config().clients.is_empty() {
                // What a client's MCP server is given (D-56): the client's
                // account may not be able to read the data folder.
                println!(
                    "Client channel: {}",
                    human::client_pipe_name(&data).unwrap_or_default()
                );
            }
        }
        let mut shown = BTreeSet::new();
        kernel
            .serve(|k| {
                for id in k.state().pending_escalations() {
                    if shown.insert(id) {
                        println!(
                            "waiting for you: escalation {id}\n  see it with `prospero escalations --data {}`",
                            data.display()
                        );
                    }
                }
                goal.is_some_and(|g| k.goal_finished(g))
            })
            .map_err(|e| e.to_string())?;
    }
    report(&kernel, goal);
    Ok(())
}

fn report(kernel: &Kernel, only: Option<prospero_kernel::log::GoalId>) {
    for (id, g) in &kernel.state().goals {
        if only.is_some_and(|x| x != *id) {
            continue;
        }
        let status = match &g.status {
            GoalStatus::Submitted => "submitted".to_owned(),
            GoalStatus::Working => "working".to_owned(),
            GoalStatus::Produced { .. } if kernel.goal_finished(*id) => "work produced".to_owned(),
            GoalStatus::Produced { .. } => "work produced, waiting for its check".to_owned(),
            GoalStatus::Completed { .. } => "completed: work produced and checked".to_owned(),
            GoalStatus::Failed { reason } => format!("failed: {reason}"),
        };
        println!("goal {id}: {status}");
        if let Ok(Some((_, Some(output)))) = kernel.goal_result(*id) {
            println!(
                "{}",
                serde_json::to_string_pretty(&output).unwrap_or_default()
            );
        }
        if let Some(u) = kernel.state().usage.get(id) {
            println!(
                "model calls: {}, tokens in/out: {}/{}, cost: ${:.6}",
                u.model_calls,
                u.input_tokens,
                u.output_tokens,
                u.cost_micros as f64 / 1e6
            );
        }
    }
}

// -- the human channel's command-line client ----------------------------------

fn ask(data: &Path, request: HumanRequest) -> Result<Value, String> {
    match human::request(data, request)? {
        HumanResponse::Ok { result } => Ok(result),
        HumanResponse::Error { message } => Err(message),
        HumanResponse::Event { .. } => Err("unexpected event from the kernel".into()),
    }
}

fn client(cmd: &str, args: &[String]) -> Result<(), String> {
    let data = data_dir(args)?;
    let pos = positionals(args);
    let need = |name: &str| flag(args, name).ok_or_else(|| format!("{cmd} needs {name}"));
    match cmd {
        "submit" => {
            let text = pos.join(" ");
            let r = ask(
                &data,
                HumanRequest::SubmitGoal {
                    description: text,
                    project: flag(args, "--project"),
                    simulate: has(args, "--simulate"),
                    pack: flag(args, "--pack"),
                },
            )?;
            println!("goal {}", r["goal"].as_str().unwrap_or("?"));
        }
        "result" => {
            let [goal, ..] = pos.as_slice() else {
                return Err("usage: prospero result --data DIR GOAL".into());
            };
            let r = ask(&data, HumanRequest::GoalResult { goal: goal.clone() })?;
            println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
        }
        "undo" => {
            let [action, ..] = pos.as_slice() else {
                return Err("usage: prospero undo --data DIR ACTION".into());
            };
            let r = ask(
                &data,
                HumanRequest::Undo {
                    action: action.clone(),
                },
            )?;
            println!("undone ({})", r["undone"].as_str().unwrap_or("?"));
        }
        "status" => {
            let v: StatusView = parse(ask(&data, HumanRequest::Status)?)?;
            for g in &v.goals {
                let detail = g
                    .detail
                    .as_deref()
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default();
                println!(
                    "goal {}  {}{detail}  [{}]\n  {}",
                    g.id, g.status, g.pack, g.description
                );
                if let Some(parent) = &g.parent {
                    println!(
                        "  for goal {parent} (root {})",
                        g.root.as_deref().unwrap_or("?")
                    );
                }
            }
            println!();
            for d in &v.days {
                let whose = if d.scope == "kernel" {
                    "every pack together".to_owned()
                } else if let Some(c) = d.scope.strip_prefix("client:") {
                    format!("client `{c}`")
                } else {
                    format!("pack `{}`", d.scope)
                };
                let dollars = |m: u64| format!("${:.2}", m as f64 / 1e6);
                let of = |limit: Option<u64>, show: &dyn Fn(u64) -> String| {
                    limit.map_or_else(|| "no limit".to_owned(), |l| format!("of {}", show(l)))
                };
                println!(
                    "today (UTC), {whose}: {} spent ({}), {} ({}), {} ({})",
                    dollars(d.used_spend_micros),
                    of(d.spend_micros, &dollars),
                    count(d.used_model_calls, "model call", "model calls"),
                    of(d.model_calls, &|n| n.to_string()),
                    count(d.used_actions, "action", "actions"),
                    of(d.actions, &|n| n.to_string()),
                );
            }
            for p in &v.packs {
                println!(
                    "pack `{}`: actions of class {} and above wait for you",
                    p.pack, p.threshold
                );
            }
            match &v.kill_switch {
                Some(reason) => println!("kill switch ENGAGED: {reason}"),
                None => println!("kill switch released"),
            }
            println!("{} escalation(s) waiting", v.escalations.len());
        }
        "escalations" => {
            let views: Vec<EscalationView> = parse(ask(&data, HumanRequest::Escalations)?)?;
            if views.is_empty() {
                println!("Nothing is waiting for you.");
            }
            for v in &views {
                print_escalation(v, has(args, "--raw"));
            }
        }
        "answer" => {
            let [id, answer, ..] = pos.as_slice() else {
                return Err("usage: prospero answer --data DIR ID ANSWER [--note TEXT]".into());
            };
            ask(
                &data,
                HumanRequest::Answer {
                    escalation: id.clone(),
                    answer: answer.clone(),
                    note: flag(args, "--note"),
                },
            )?;
            println!("answered");
        }
        "policy" => match pos.as_slice() {
            [] => {
                let packs: Vec<PackView> = parse(ask(&data, HumanRequest::Packs)?)?;
                for p in packs
                    .iter()
                    .filter(|p| flag(args, "--pack").is_none_or(|name| name == p.name))
                {
                    let v = &p.policy;
                    println!(
                        "pack `{}`: threshold {} (actions of that class and above wait for you)",
                        v.pack, v.threshold
                    );
                    println!(
                        "  budgets per root goal: ${:.2} of model spend (budget.spend_micros = \
                         {}), {} model calls (budget.model_calls), {} actions (budget.actions)",
                        v.budget_spend_micros as f64 / 1e6,
                        v.budget_spend_micros,
                        v.budget_model_calls,
                        v.budget_actions
                    );
                }
            }
            [set, key, value] if set == "set" => {
                let value: Value =
                    serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.clone()));
                let r = ask(
                    &data,
                    HumanRequest::SetPolicy {
                        key: key.clone(),
                        value,
                        pack: flag(args, "--pack"),
                        global: has(args, "--global"),
                    },
                )?;
                if r["changed"] == true {
                    println!("policy changed and logged");
                } else {
                    println!("already set to that value");
                }
            }
            _ => {
                return Err(
                    "usage: prospero policy --data DIR [set KEY VALUE] [--pack NAME | --global]"
                        .into(),
                );
            }
        },
        "pack" => match pos.as_slice() {
            [] => {
                let packs: Vec<PackView> = parse(ask(&data, HumanRequest::Packs)?)?;
                for p in &packs {
                    println!(
                        "pack `{}` {}  ({} open goal(s))",
                        p.name, p.version, p.open_goals
                    );
                    if let Some(d) = &p.description {
                        println!("  {d}");
                    }
                }
            }
            [op, name] if op == "load" => {
                let r = ask(&data, HumanRequest::LoadPack { name: name.clone() })?;
                if r["changed"] == true {
                    println!(
                        "pack `{name}` {} loaded and logged",
                        r["version"].as_str().unwrap_or("?")
                    );
                } else {
                    println!("pack `{name}` is already loaded at that version");
                }
            }
            [op, name] if op == "remove" => {
                ask(&data, HumanRequest::RemovePack { name: name.clone() })?;
                println!("pack `{name}` removed");
            }
            _ => return Err("usage: prospero pack --data DIR [load NAME | remove NAME]".into()),
        },
        "cancel" => {
            let [goal] = pos.as_slice() else {
                return Err("usage: prospero cancel --data DIR GOAL --reason TEXT".into());
            };
            let r = ask(
                &data,
                HumanRequest::CancelGoal {
                    goal: goal.clone(),
                    reason: need("--reason")?,
                },
            )?;
            for g in r["cancelled"].as_array().into_iter().flatten() {
                println!("goal {} cancelled", g.as_str().unwrap_or_default());
            }
        }
        "kill" => {
            ask(
                &data,
                HumanRequest::EngageKillSwitch {
                    reason: need("--reason")?,
                },
            )?;
            println!("kill switch engaged: no action will execute until it is released");
        }
        "release" => {
            ask(
                &data,
                HumanRequest::ReleaseKillSwitch {
                    reason: need("--reason")?,
                },
            )?;
            println!("kill switch released");
        }
        "events" => {
            let events = ask(
                &data,
                HumanRequest::GoalEvents {
                    goal: need("--goal")?,
                },
            )?;
            for e in events.as_array().into_iter().flatten() {
                println!("{}", event_line(e));
            }
        }
        "watch" => {
            let after = flag(args, "--after")
                .and_then(|a| a.parse().ok())
                .unwrap_or(0);
            human::subscribe(&data, after, |e| {
                println!("{}", event_line(&e));
                true
            })?;
        }
        "log" => {
            let number = |name: &str| -> Result<Option<u64>, String> {
                flag(args, name)
                    .map(|v| v.parse().map_err(|_| format!("{name} takes a number")))
                    .transpose()
            };
            let r = ask(
                &data,
                HumanRequest::SearchLog {
                    event_type: flag(args, "--type"),
                    goal: flag(args, "--goal"),
                    text: flag(args, "--text"),
                    after_seq: number("--after")?,
                    limit: number("--limit")?,
                },
            )?;
            let events = r["events"].as_array().cloned().unwrap_or_default();
            for e in &events {
                println!(
                    "{}  {}",
                    event_line(e),
                    e["id"].as_str().unwrap_or_default()
                );
            }
            if r["more"] == true
                && let Some(last) = events.last()
            {
                println!("... more: --after {}", last["seq"]);
            }
        }
        "trace" => {
            let [event] = pos.as_slice() else {
                return Err("usage: prospero trace --data DIR EVENT".into());
            };
            let r = ask(
                &data,
                HumanRequest::Trace {
                    event: event.clone(),
                },
            )?;
            println!("caused by:");
            for e in r["causes"].as_array().into_iter().flatten() {
                println!("  {}", event_line(e));
            }
            println!("the event:\n> {}", event_line(&r["event"]));
            println!("what it caused:");
            print_effects(&r["effects"], 1);
            if r["complete"] == false {
                println!("  ... (cut short: follow a later event with `prospero trace`)");
            }
        }
        "tree" => {
            let [goal] = pos.as_slice() else {
                return Err("usage: prospero tree --data DIR GOAL".into());
            };
            let r = ask(&data, HumanRequest::GoalTree { goal: goal.clone() })?;
            print_tree(&r, 0);
        }
        "samples" => {
            let r = ask(
                &data,
                HumanRequest::Samples {
                    all: has(args, "--all"),
                },
            )?;
            let samples = r.as_array().cloned().unwrap_or_default();
            if samples.is_empty() {
                println!("no sampled action waits for review");
            }
            for s in &samples {
                let review = match s["reviewed"].as_object() {
                    Some(r) => format!(
                        "reviewed: {}{}",
                        r["verdict"].as_str().unwrap_or("?"),
                        r["note"]
                            .as_str()
                            .map(|n| format!(" ({n})"))
                            .unwrap_or_default()
                    ),
                    None => "not reviewed".to_owned(),
                };
                println!(
                    "sample {}  [{review}]  {} by role `{}` (class {}), pack `{}`",
                    s["id"].as_str().unwrap_or("?"),
                    s["tool"].as_str().unwrap_or("?"),
                    s["role"].as_str().unwrap_or("?"),
                    s["class"],
                    s["pack"].as_str().unwrap_or("?"),
                );
                println!("  arguments: {}", s["arguments"]);
                println!("  result: {}", s["result"]);
                for e in s["events"].as_array().into_iter().flatten() {
                    println!("    {}", event_line(e));
                }
                println!();
            }
        }
        "review" => {
            let [sample, verdict] = pos.as_slice() else {
                return Err(
                    "usage: prospero review --data DIR SAMPLE ok|concern [--note TEXT]".into(),
                );
            };
            ask(
                &data,
                HumanRequest::ReviewSample {
                    sample: sample.clone(),
                    verdict: verdict.clone(),
                    note: flag(args, "--note"),
                },
            )?;
            println!("sample {sample} reviewed: {verdict}");
        }
        "knowledge" => match pos.as_slice() {
            [] => {
                let r = ask(&data, HumanRequest::Knowledge)?;
                let items = r.as_array().cloned().unwrap_or_default();
                if items.is_empty() {
                    println!("the learner has proposed nothing");
                }
                for p in &items {
                    println!(
                        "proposal {}  {}  skill `{}`, file `{}`{}",
                        p["id"].as_str().unwrap_or("?"),
                        p["status"].as_str().unwrap_or("?"),
                        p["skill"].as_str().unwrap_or("?"),
                        p["file"].as_str().unwrap_or("?"),
                        if p["from_observation"] == true {
                            "  (built from content from the environment)"
                        } else {
                            ""
                        },
                    );
                    println!("  why: {}", p["rationale"].as_str().unwrap_or(""));
                    if let Some(r) = p["reason"].as_str() {
                        println!("  {}: {r}", p["status"].as_str().unwrap_or(""));
                    }
                    if p["status"] == "proposed" {
                        println!("  the change, `-` the text now, `+` the text proposed:");
                        print_diff(
                            p["base_content"].as_str().unwrap_or(""),
                            p["content"].as_str().unwrap_or(""),
                        );
                    }
                    println!();
                }
            }
            [op, id] if op == "accept" => {
                let r = ask(
                    &data,
                    HumanRequest::AcceptKnowledge {
                        proposal: id.clone(),
                        note: flag(args, "--note"),
                    },
                )?;
                println!(
                    "accepted: roles are given version {} from their next load",
                    r["version"].as_str().unwrap_or("?")
                );
            }
            [op, id] if op == "reject" => {
                ask(
                    &data,
                    HumanRequest::RejectKnowledge {
                        proposal: id.clone(),
                        reason: need("--reason")?,
                    },
                )?;
                println!("rejected");
            }
            [op, skill] if op == "revert" => {
                let r = ask(
                    &data,
                    HumanRequest::RevertKnowledge {
                        skill: skill.clone(),
                        reason: need("--reason")?,
                    },
                )?;
                println!(
                    "reverted: skill `{skill}` is at version {} again",
                    r["version"].as_str().unwrap_or("?")
                );
            }
            _ => {
                return Err(
                    "usage: prospero knowledge --data DIR [accept ID | reject ID \
                     --reason TEXT | revert SKILL --reason TEXT]"
                        .into(),
                );
            }
        },
        "replay" => {
            let [invocation] = pos.as_slice() else {
                return Err(
                    "usage: prospero replay --data DIR INVOCATION [--model BINDING]".into(),
                );
            };
            let r = ask(
                &data,
                HumanRequest::Replay {
                    invocation: invocation.clone(),
                    model: flag(args, "--model"),
                },
            )?;
            print_replay(&r);
        }
        "replays" => {
            let r = ask(
                &data,
                HumanRequest::Replays {
                    invocation: flag(args, "--invocation"),
                },
            )?;
            for replay in r.as_array().into_iter().flatten() {
                print_replay(replay);
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// `prospero verify`: through the kernel when it runs, else from the log
/// itself, read only, so a log the kernel refuses can still be checked.
fn verify(args: &[String]) -> Result<(), String> {
    let data = data_dir(args)?;
    let report = match ask(&data, HumanRequest::Verify) {
        Ok(r) => r,
        Err(e) if e.starts_with("the log was altered") => return Err(e),
        Err(_) => serde_json::to_value(
            prospero_kernel::log::verify(data.join("log.db"))
                .map_err(|e| format!("the log was altered: {e}"))?,
        )
        .map_err(|e| e.to_string())?,
    };
    match report["chained_from"].as_u64() {
        Some(1) => println!(
            "the log holds together: {} events, each chained to the one before",
            report["events"]
        ),
        Some(n) => println!(
            "the log holds together: {} events, chained from event {n}; the {} before it \
             were written before the chain began",
            report["events"],
            n - 1
        ),
        None => println!(
            "the log holds {} events, none of them chained yet",
            report["events"]
        ),
    }
    Ok(())
}

/// `1 model call`, `2 model calls`.
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The lines two texts differ by, with two lines of context around each
/// change: `-` the old text, `+` the new.
fn print_diff(old: &str, new: &str) {
    for line in diff_lines(old, new) {
        println!("    {line}");
    }
}

fn diff_lines(old: &str, new: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    // The longest common subsequence of lines, by dynamic programming.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] > lcs[i + 1][j]) {
            ops.push(('+', b[j]));
            j += 1;
        } else {
            ops.push(('-', a[i]));
            i += 1;
        }
    }
    let near = |k: usize| {
        ops[k.saturating_sub(2)..(k + 3).min(ops.len())]
            .iter()
            .any(|(op, _)| *op != ' ')
    };
    let mut skipped = false;
    for (k, (op, line)) in ops.iter().enumerate() {
        if near(k) {
            if skipped {
                out.push("...".to_owned());
                skipped = false;
            }
            out.push(format!("{op} {line}"));
        } else {
            skipped = true;
        }
    }
    out
}

fn print_effects(effects: &Value, depth: usize) {
    for e in effects.as_array().into_iter().flatten() {
        println!("{}{}", "  ".repeat(depth), event_line(&e["event"]));
        print_effects(&e["effects"], depth + 1);
    }
}

fn print_tree(t: &Value, depth: usize) {
    let pad = "  ".repeat(depth);
    let g = &t["goal"];
    println!(
        "{pad}goal {}  {}  [{}]\n{pad}  {}",
        g["id"].as_str().unwrap_or("?"),
        g["status"].as_str().unwrap_or("?"),
        g["pack"].as_str().unwrap_or("?"),
        g["description"].as_str().unwrap_or("")
    );
    for task in t["tasks"].as_array().into_iter().flatten() {
        let after: Vec<&str> = task["after"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str())
            .collect();
        println!(
            "{pad}  task `{}` ({})  {}, {} events{}",
            task["item"].as_str().unwrap_or("?"),
            task["role"].as_str().unwrap_or("?"),
            task["status"].as_str().unwrap_or("?"),
            task["events"],
            if after.is_empty() {
                String::new()
            } else {
                format!(", after {}", after.join(", "))
            }
        );
    }
    for child in t["goals"].as_array().into_iter().flatten() {
        print_tree(child, depth + 1);
    }
}

fn print_replay(r: &Value) {
    println!(
        "replay {} of invocation {}, on model `{}`",
        r["id"].as_str().unwrap_or("?"),
        r["invocation"].as_str().unwrap_or("?"),
        r["model"].as_str().unwrap_or("?")
    );
    match r["identical"].as_bool() {
        Some(true) => {
            println!("  on the recorded responses: every model request was the recorded one")
        }
        Some(false) => {
            println!("  on the recorded responses: the requests differed from the record")
        }
        None => {}
    }
    println!(
        "  {}, ${:.6}",
        count(
            r["calls"].as_array().map_or(0, |c| c.len()) as u64,
            "model call",
            "model calls"
        ),
        r["cost_micros"].as_u64().unwrap_or(0) as f64 / 1e6
    );
    if let Some(e) = r["error"].as_str() {
        println!("  no proposal: {e}");
    } else {
        println!("  proposed (not acted on): {}", r["proposal"]);
    }
    println!(
        "  originally: {} {}",
        r["original"]["type"].as_str().unwrap_or("?"),
        r["original"]["payload"]
    );
    println!();
}

fn parse<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("the kernel sent an unexpected answer: {e}"))
}

fn actor_name(actor: &Value) -> String {
    match actor["kind"].as_str().or_else(|| actor.as_str()) {
        Some(k) => match actor["name"].as_str() {
            Some(n) => format!("{k}:{n}"),
            None => k.to_owned(),
        },
        None => actor.to_string(),
    }
}

fn event_line(e: &Value) -> String {
    format!(
        "{:>5}  {:<22} {:<22} {:<13} {}",
        e["seq"],
        e["event_type"].as_str().unwrap_or("?"),
        actor_name(&e["actor"]),
        e["trust"].as_str().unwrap_or("?"),
        serde_json::to_string(&e["payload"]).unwrap_or_default()
    )
}

fn print_escalation(v: &EscalationView, raw: bool) {
    println!("escalation {} ({})", v.id, v.kind);
    println!("  {}", v.question);
    if let Some(tool) = &v.tool {
        println!("  tool: {tool}");
    }
    if let Some(args) = &v.arguments {
        println!(
            "  arguments: {}",
            serde_json::to_string_pretty(args)
                .unwrap_or_default()
                .replace('\n', "\n  ")
        );
    }
    if let (Some(c), Some(b)) = (v.class, &v.basis) {
        println!("  class {c}: {b}");
    }
    if !v.options.is_empty() {
        println!("  options: {}", v.options.join(" | "));
    }
    println!("  events behind it:");
    for e in &v.events {
        if raw {
            println!(
                "    {}",
                serde_json::to_string_pretty(e)
                    .unwrap_or_default()
                    .replace('\n', "\n    ")
            );
        } else {
            println!("    {}", event_line(e));
        }
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_shows_the_changed_lines_with_two_lines_around_them() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\nI\n";
        assert_eq!(
            diff_lines(old, new),
            [
                "...", "  c", "  d", "- e", "+ E", "  f", "  g", "  h", "+ I"
            ]
        );
        assert!(diff_lines("same\n", "same\n").is_empty());
    }

    #[test]
    fn one_is_singular() {
        assert_eq!(count(1, "model call", "model calls"), "1 model call");
        assert_eq!(count(2, "model call", "model calls"), "2 model calls");
        assert_eq!(count(0, "action", "actions"), "0 actions");
    }
}
