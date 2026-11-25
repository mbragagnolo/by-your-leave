//! The `prospero` command line.
//!
//! ```text
//! prospero sandbox install            Install the agent network block (admin, once)
//! prospero sandbox remove             Remove it (admin)
//! prospero sandbox check --data DIR   Run the sandbox self-test and show each route
//! prospero run --data DIR --config FILE [--goal TEXT]
//!                                     Start the kernel, finish pending work, submit
//!                                     the goal if given, run until idle, report.
//! ```

use prospero_kernel::config::Config;
use prospero_kernel::kernel::{CrashPoint, Kernel, KernelOptions};
use prospero_kernel::sandbox::{self, Sandbox};
use prospero_kernel::state::GoalStatus;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("sandbox") => sandbox_cmd(&args[1..]),
        Some("run") => run(&args[1..]),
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
  prospero run --data DIR --config FILE [--goal TEXT]";

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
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
            let data = PathBuf::from(flag(args, "--data").ok_or(USAGE)?);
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
                let verdict = if c.result.open { "OPEN  " } else { "closed" };
                println!("{verdict}  {:<36} {}", c.route, c.result.detail);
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
    let data = PathBuf::from(flag(args, "--data").ok_or(USAGE)?);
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
        Some(text) => Some(kernel.submit_goal(&text).map_err(|e| e.to_string())?),
        None => None,
    };
    kernel.run_until_idle().map_err(|e| e.to_string())?;

    for (id, g) in &kernel.state().goals {
        if goal.is_some_and(|x| x != *id) {
            continue;
        }
        let status = match &g.status {
            GoalStatus::Submitted => "submitted".to_owned(),
            GoalStatus::Working => "working".to_owned(),
            GoalStatus::Produced { .. } => "work produced".to_owned(),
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
    Ok(())
}
