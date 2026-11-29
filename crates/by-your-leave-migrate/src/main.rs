//! `byleave-migrate`: move an installation made under the project's first
//! name, Prospero, to By Your Leave (D-72; `docs/MIGRATING.md`).
//!
//! ```text
//! byleave-migrate --data DIR [--config FILE] [--apply] [--remove-old-volumes]
//! ```
//!
//! It shows what it finds and what it would do, and changes nothing without
//! `--apply`. Run it with the kernel stopped, as the owner. The log is never
//! written.

// An installation under the first name exists only on Windows; elsewhere
// this program only says so.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

mod moves;

use by_your_leave::human;
use by_your_leave::protocol::human::HumanRequest;
use by_your_leave::sandbox;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str =
    "usage: byleave-migrate --data DIR [--config FILE] [--apply] [--remove-old-volumes]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match migrate(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn data_dir(args: &[String]) -> Result<PathBuf, String> {
    flag(args, "--data")
        .map(PathBuf::from)
        .ok_or_else(|| USAGE.into())
}

/// The migration (D-72): see `moves.rs`.
#[cfg(windows)]
fn migrate(args: &[String]) -> Result<(), String> {
    use by_your_leave::{container, log::LogReader, state::State};
    use moves as m;
    let data = data_dir(args)?;
    let apply = has(args, "--apply");
    let volumes = has(args, "--remove-old-volumes");
    let doing = if apply { "" } else { "would " };

    // The kernel, under either name, must be stopped: nothing here goes
    // through it, and the old one holds the credentials in use.
    let pipe = human::pipe_name(&data)?;
    let old_pipe = pipe.replacen(r"\pipe\byleave-", r"\pipe\prospero-", 1);
    for p in [&pipe, &old_pipe] {
        if human::request_on(p, HumanRequest::Status).is_ok() {
            return Err(format!(
                "a kernel is running on {} ({p}); stop it first",
                data.display()
            ));
        }
    }
    println!(
        "Moving the installation on {} from Prospero to By Your Leave.",
        data.display()
    );
    if !apply {
        println!("Nothing is changed without --apply.");
    }
    println!("The log is not written: every event stays as it is.");

    println!("\n1. Owner devices (Windows Hello keys)");
    let log = data.join("log.db");
    if !log.exists() {
        println!("   no log at {}; nothing enrolled", log.display());
    } else {
        match LogReader::open(&log).and_then(|r| r.read_after(0, usize::MAX)) {
            Ok(events) => devices(&data, &State::replay(&events))?,
            // A log in an older format is read once the kernel has brought
            // it up to date. This step only reports, so the others go on.
            Err(e) => println!(
                "   the log could not be read ({e}). This step changes nothing: a key enrolled \
                 under Prospero is found under its old name either way. Run this again after \
                 the kernel's next start to see the list."
            ),
        }
    }

    println!("\n2. Stored credentials");
    let old = m::credentials_with(m::OLD_CREDENTIALS)?;
    if old.is_empty() {
        println!("   none named {}*", m::OLD_CREDENTIALS);
    }
    for target in &old {
        let new = format!(
            "{}{}",
            m::NEW_CREDENTIALS,
            &target[m::OLD_CREDENTIALS.len()..]
        );
        if apply {
            match m::move_credential(target, &new) {
                Ok(()) => println!("   moved `{target}` to `{new}`"),
                Err(e) => println!("   NOT MOVED: {e}"),
            }
        } else {
            println!("   {doing}move `{target}` to `{new}`");
        }
    }

    println!("\n3. The Claude Code adapter's home");
    match m::claude_code_homes() {
        Some((old, new)) if old.exists() => {
            if apply {
                match m::move_folder(&old, &new) {
                    Ok(_) => println!("   moved {} to {}", old.display(), new.display()),
                    Err(e) => println!("   NOT MOVED: {e}"),
                }
            } else {
                println!("   {doing}move {} to {}", old.display(), new.display());
            }
        }
        _ => println!("   no %LOCALAPPDATA%\\prospero folder; nothing to move"),
    }
    println!("   (a binding whose settings name a `home` keeps it: check it in the configuration)");

    println!("\n4. The agent sandbox's old profile");
    if apply {
        match m::delete_profile(m::OLD_PROFILE) {
            Ok(()) => println!("   deleted `{}`, or it was not there", m::OLD_PROFILE),
            Err(e) => println!("   NOT DELETED: {e}"),
        }
    } else {
        println!(
            "   {doing}delete the AppContainer profile `{}`",
            m::OLD_PROFILE
        );
    }

    println!("\n5. This kernel's old Docker volumes");
    let tag = container::kernel_tag(&data);
    let label = format!("label=prospero.kernel={tag}");
    match std::process::Command::new("docker")
        .args(["volume", "ls", "-q", "--filter", &label])
        .output()
    {
        Ok(out) if out.status.success() => {
            let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            if names.is_empty() {
                println!("   none labelled prospero.kernel={tag}");
            }
            for v in &names {
                if apply && volumes {
                    let gone = std::process::Command::new("docker")
                        .args(["volume", "rm", v])
                        .status()
                        .is_ok_and(|s| s.success());
                    println!("   {} {v}", if gone { "removed" } else { "NOT REMOVED" });
                } else {
                    println!(
                        "   {v}: a working clone, left as it is (--remove-old-volumes removes it; \
                         the project's repository is the authority, and By Your Leave makes a new \
                         clone)"
                    );
                }
            }
        }
        _ => println!("   the container engine did not answer; nothing checked"),
    }

    println!("\n6. The configuration");
    match flag(args, "--config") {
        Some(c) => {
            let found = m::old_names_in(Path::new(&c))?;
            if found.is_empty() {
                println!("   {c} names nothing of the old project");
            } else {
                println!("   {c} still names the old project; change these by hand:");
                for (n, line) in found {
                    println!("   line {n}: {line}");
                }
            }
        }
        None => println!("   pass --config FILE to list what still names the old project"),
    }

    println!("\n7. Left to you");
    println!(
        "   - In a terminal run as administrator: `byleave sandbox install`. It adds the agent \
         sandbox's network block for the new profile, `{}`, beside Prospero's.",
        sandbox::PROFILE
    );
    let clients = human::client_pipe_name(&data)?;
    println!(
        "   - As each client account (D-56), in Claude Code: `claude mcp remove prospero`, then \
         `claude mcp add byleave -- \"<folder>\\byleave-mcp.exe\" --pipe \"{clients}\"`."
    );
    println!(
        "   - Shortcuts, scheduled tasks and scripts that start `prospero.exe` or its adapters: \
         point them at the `byleave` programs."
    );
    println!(
        "   - Each project's `.git\\prospero-project.lock` is no longer used; delete it when no \
         old kernel runs."
    );
    println!(
        "   - Once no Prospero kernel runs here, as administrator: `byleave sandbox remove-old`, \
         to remove the network block Prospero installed."
    );
    Ok(())
}

/// Step 1: each enrolled device, and where its Windows Hello key is.
#[cfg(windows)]
fn devices(data: &Path, state: &by_your_leave::state::State) -> Result<(), String> {
    use by_your_leave::hello;
    let active: Vec<&String> = state
        .devices
        .iter()
        .filter(|(_, d)| d.revoked.is_none())
        .map(|(n, _)| n)
        .collect();
    if active.is_empty() {
        println!("   none enrolled");
    }
    for name in active {
        let new = hello::key_name(data, name)?;
        let legacy = hello::legacy_key_name(data, name)?;
        if hello::exists(&new) {
            println!("   `{name}`: its key is `{new}`; nothing to do");
        } else if hello::exists(&legacy) {
            println!(
                "   `{name}`: kept, no new enrolment. Its key stays `{legacy}`: Windows Hello \
                 cannot rename a key, and By Your Leave looks for it under that name"
            );
        } else {
            println!(
                "   `{name}`: its key is not on this machine (it may be another device's); \
                 nothing to do here"
            );
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn migrate(_args: &[String]) -> Result<(), String> {
    Err("an installation made under the first name exists only on Windows".into())
}
