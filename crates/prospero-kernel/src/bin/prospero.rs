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
            | "kill" | "release" | "events" | "watch" | "result" | "cancel"),
        ) => client(cmd, rest),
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
  prospero watch --data DIR [--after SEQ]";

/// Flags that take a value.
const VALUED: [&str; 8] = [
    "--pack",
    "--data",
    "--config",
    "--goal",
    "--note",
    "--reason",
    "--after",
    "--project",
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
                    "today (UTC), {whose}: {} spent ({}), {} model calls ({}), {} actions ({})",
                    dollars(d.used_spend_micros),
                    of(d.spend_micros, &dollars),
                    d.used_model_calls,
                    of(d.model_calls, &|n| n.to_string()),
                    d.used_actions,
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
        _ => return Err(USAGE.into()),
    }
    Ok(())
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
