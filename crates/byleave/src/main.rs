//! The `byleave` command line: the kernel, and the first client of its human
//! channel (D-32).
//!
//! ```text
//! byleave sandbox install | remove | remove-old
//!     The agent network block (as administrator, once); remove-old removes
//!     the one Prospero installed, once no Prospero kernel runs (D-72).
//! byleave sandbox check --data DIR          Self-test, showing each route
//! byleave run --data DIR --config FILE [--goal TEXT] [--pack NAME]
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
//! byleave submit --data DIR [--pack NAME] [--project NAME] [--simulate]
//!                [--under ROOT] TEXT
//!     With --under, file the goal under an open root (D-80).
//! byleave open --data DIR [--spend-micros N] [--model-calls N] [--actions N] TEXT
//!     Open a root goal that stays open (D-80), with its own budgets over its
//!     whole life; left out, the installation's defaults.
//! byleave close --data DIR ROOT [--reason TEXT]
//! byleave reopen --data DIR ROOT [--spend-micros N] [--model-calls N] [--actions N]
//!     Reopen a closed root, setting its budgets again; one left out keeps
//!     its value.
//! byleave undo --data DIR ACTION
//!     ACTION: the id of the action's proposal, approval or execution
//!     (D-120).
//!     Undo an executed action, within its tool's undo window (FR-ACT-8).
//! byleave status --data DIR
//! byleave escalations --data DIR [--raw]
//! byleave answer --data DIR ID ANSWER [--note TEXT]
//!     ANSWER is `approve`, `reject` or `stop` for an action (`stop` rejects
//!     it and stops the goal), any text for a question.
//! byleave policy --data DIR [set KEY VALUE] [--pack NAME | --global | --goal ROOT]
//!     --goal sets one of an open root's own budgets (D-80).
//! byleave pack --data DIR [load NAME | remove NAME]
//!     List the loaded packs; load a pack from the pack folders, or replace
//!     the loaded one, while the others keep running; or remove one with no
//!     open goals (FR-PACK-2).
//! byleave cancel --data DIR GOAL --reason TEXT
//!     Withdraw a goal and the goals beneath it.
//! byleave kill --data DIR --reason TEXT
//! byleave release --data DIR --reason TEXT
//! byleave events --data DIR --goal ID
//! byleave watch --data DIR [--after SEQ]
//!
//! The console (M8):
//! byleave log --data DIR [--type TYPE] [--goal ID] [--text TEXT] [--after SEQ]
//!              [--limit N]
//!     Search the log (FR-HUM-2). `--type action.*` matches by prefix; a goal
//!     matches its own events and those of the goals beneath it.
//! byleave trace --data DIR EVENT
//!     An event, the causes that led to it and everything it caused.
//! byleave tree --data DIR GOAL
//!     A goal, its tasks and the goals beneath it.
//! byleave samples --data DIR [--all]
//! byleave review --data DIR SAMPLE ok|concern [--note TEXT]
//!     Actions a role proposed that the policy let through without asking,
//!     sampled for review (FR-POL-8); with --all, those reviewed too. The
//!     kernel's own runs of a pack's check criteria are not sampled: they
//!     are the pack's checks, not a role's actions.
//! byleave knowledge --data DIR [accept ID [--note TEXT] | reject ID --reason TEXT
//!                    | revert SKILL --reason TEXT]
//!     The learner's proposals (FR-HUM-4), and what to do with them.
//! byleave replay --data DIR INVOCATION [--model BINDING]
//! byleave replays --data DIR [--invocation ID]
//!     Replay a role invocation, on its recorded responses or another model;
//!     nothing it proposes is acted on (FR-AUD-1 to FR-AUD-3).
//! byleave replay --data DIR --chat --since YYYY-MM-DD [--until YYYY-MM-DD]
//!                --model BINDING [--model BINDING ...] [--limit N]
//! byleave replays --data DIR --runs | --run ID
//!     Replay every chatbot turn in the window (UTC days, both included)
//!     against each candidate, one replay at a time, to compare chat models
//!     (FR-BOT-4). It says what it will do first. A turn that held sensitive
//!     content is left out for a hosted candidate (D-108). --limit keeps the
//!     earliest N turns (50 by default).
//! byleave verify --data DIR
//!     Check the log's hash chain (FR-LOG-6), and every device signature in
//!     it (FR-AUTH-5). With no kernel running it reads the log itself, so it
//!     works on a log the kernel refuses.
//!
//! Owner devices (chat stage B, D-64 to D-68):
//! byleave device --data DIR [enrol NAME [--recover] | revoke NAME --reason TEXT]
//! byleave device --data DIR enrol-phone NAME --from-dashboard [--window]
//!     Enrol the signing key a paired phone offers the network dashboard
//!     (#142), signed by this computer's device, after showing the key's
//!     fingerprint, computed here from the key.
//!     List the devices; enrol this machine's Windows Hello key as NAME (the
//!     first device, and a recovery, from a terminal run as administrator);
//!     or revoke one. Once a device is enrolled, every command that decides
//!     something is signed: `byleave` shows what the kernel prepared, and
//!     Windows Hello asks you to confirm.
//! byleave withdraw --data DIR ACTION --reason TEXT
//!     Withdraw the approval of a class 3 action still in its delay.
//!
//! The dashboard (stage C, D-93 to D-95):
//! byleave dashboard --data DIR [--pages DIR] [--settings FILE] [--no-browser]
//!     Start the dashboard's server, a program of its own on this computer's
//!     loopback address, and open the browser with a link that works once.
//!     --pages serves another folder of pages (D-93); --settings names the
//!     one file those pages may read and replace (D-111); --no-browser
//!     prints the link instead. On its pages you enter, file and cancel goals and
//!     engage the kill switch. A decision made there, an escalation's answer
//!     or the release of the kill switch, opens `byleave` in a window of its
//!     own (`byleave answer` or `byleave release` with `--window`), which
//!     shows the kernel's view and signs as on the command line (D-94).
//! byleave pair-phone --data DIR NAME --code-hash HEX [--window]
//!     Pair a phone with the dashboard (D-104): started by the dashboard's
//!     server when the owner adds a phone, with the SHA-256 of the code the
//!     phone will bring. Signed once a device is enrolled.
//! ```

use by_your_leave::config::Config;
use by_your_leave::human;
use by_your_leave::kernel::{CrashPoint, Kernel, KernelOptions};
use by_your_leave::protocol::human::{
    AdapterView, EscalationView, HumanRequest, HumanResponse, PackView, RootBudgets, StatusView,
};
use by_your_leave::sandbox::{self, Sandbox};
use by_your_leave::state::GoalStatus;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Started by the dashboard's server for a decision (D-94), in a console
    // window of its own: it takes that window's console, and waits for the
    // owner to read the outcome before the window closes.
    let window = has(&args, "--window");
    if window {
        take_console();
    }
    let rest = args.get(1..).unwrap_or_default();
    let result = match args.first().map(String::as_str) {
        Some("sandbox") => sandbox_cmd(rest),
        Some("run") => run(rest),
        Some(
            cmd @ ("submit" | "open" | "close" | "reopen" | "undo" | "status" | "escalations"
            | "answer" | "policy" | "pack" | "kill" | "release" | "events" | "watch"
            | "result" | "cancel" | "log" | "trace" | "tree" | "samples" | "review"
            | "knowledge" | "replay" | "replays" | "device" | "withdraw" | "pair-phone"),
        ) => client(cmd, rest),
        Some("verify") => verify(rest),
        Some("dashboard") => dashboard(rest),
        _ => Err(USAGE.into()),
    };
    let ok = match result {
        Ok(()) => true,
        Err(e) => {
            eprintln!("{e}");
            false
        }
    };
    if window {
        println!();
        println!("Press Enter to close this window.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Use this process's own console window for input and output. The server
/// that started it gives it no handles of its own (its own are pipes), so
/// the window's console is opened by name.
#[cfg(windows)]
fn take_console() {
    use std::ffi::c_void;
    use std::os::windows::io::IntoRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetStdHandle(which: u32, handle: *mut c_void) -> i32;
    }
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    let open = |name: &str| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
            .ok()
            .map(IntoRawHandle::into_raw_handle)
    };
    // SAFETY: each handle was just opened and is handed to the process for
    // good; nothing else closes it.
    unsafe {
        if let Some(out) = open("CONOUT$") {
            SetStdHandle(STD_OUTPUT_HANDLE, out);
            SetStdHandle(STD_ERROR_HANDLE, out);
        }
        if let Some(input) = open("CONIN$") {
            SetStdHandle(STD_INPUT_HANDLE, input);
        }
    }
}

#[cfg(not(windows))]
fn take_console() {}

const USAGE: &str = "usage:
  byleave sandbox install | remove | remove-old
  byleave sandbox check --data DIR
  byleave run --data DIR --config FILE [--goal TEXT] [--pack NAME] [--project NAME]
               [--simulate] [--until-idle]
  byleave submit --data DIR [--pack NAME] [--project NAME] [--simulate] [--under ROOT] TEXT
  byleave open --data DIR [--spend-micros N] [--model-calls N] [--actions N] TEXT
      Open a root goal that stays open, for one piece of work: file later goals
      under it with submit --under. Its budgets cover all of them, for its life.
  byleave close --data DIR ROOT [--reason TEXT]
  byleave reopen --data DIR ROOT [--spend-micros N] [--model-calls N] [--actions N]
  byleave undo --data DIR ACTION
      ACTION: the id of the action's proposal, approval or execution.
  byleave status --data DIR
  byleave escalations --data DIR [--raw]
  byleave answer --data DIR ID ANSWER [--note TEXT]
  byleave policy --data DIR [set KEY VALUE] [--pack NAME | --global | --goal ROOT]
  byleave result --data DIR GOAL
  byleave pack --data DIR [load NAME | remove NAME]
  byleave cancel --data DIR GOAL --reason TEXT
  byleave kill --data DIR --reason TEXT
  byleave release --data DIR --reason TEXT
  byleave events --data DIR --goal ID
  byleave watch --data DIR [--after SEQ]
  byleave log --data DIR [--type TYPE] [--goal ID] [--text TEXT] [--after SEQ] [--limit N]
  byleave trace --data DIR EVENT
  byleave tree --data DIR GOAL
  byleave samples --data DIR [--all]
      Actions a role proposed that ran without asking, sampled for you to
      review. The kernel's own runs of a pack's check criteria are not sampled.
  byleave review --data DIR SAMPLE ok|concern [--note TEXT]
  byleave knowledge --data DIR [accept ID [--note TEXT] | reject ID --reason TEXT
                     | revert SKILL --reason TEXT]
  byleave replay --data DIR INVOCATION [--model BINDING]
  byleave replays --data DIR [--invocation ID]
  byleave replay --data DIR --chat --since YYYY-MM-DD [--until YYYY-MM-DD]
                 --model BINDING [--model BINDING ...] [--limit N]
      Replay every chat turn in the window (UTC days) against each candidate,
      to compare chat models. Nothing a replayed reply asks for is done.
  byleave replays --data DIR --runs | --run ID
  byleave verify --data DIR
  byleave device --data DIR [enrol NAME [--recover] | revoke NAME --reason TEXT]
      The owner devices that sign. Enrol the first one, or recover, from a
      terminal run as administrator. Once one is enrolled, every command that
      decides something is signed with Windows Hello.
  byleave device --data DIR enrol-phone NAME --from-dashboard [--window]
      Started by the dashboard's \"Enrol…\": enrols the key the phone NAME
      offers, after showing its fingerprint.
  byleave withdraw --data DIR ACTION --reason TEXT
      Withdraw the approval of a class 3 action still in its delay.
  byleave dashboard --data DIR [--pages DIR] [--settings FILE] [--no-browser]
      Open the dashboard in your browser. A decision made on it opens byleave
      in a window of its own, to show what is decided and sign it.
      --settings FILE: one JSON file the pages may read and replace.
  byleave pair-phone --data DIR NAME --code-hash HEX [--window]
      Started by the dashboard when you add a phone: signs its pairing.";

/// Flags that take a value.
const VALUED: [&str; 23] = [
    "--under",
    "--code-hash",
    "--pages",
    "--settings",
    "--spend-micros",
    "--model-calls",
    "--actions",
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
    "--since",
    "--until",
    "--run",
];

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Every value of a flag given more than once.
fn flags(args: &[String], name: &str) -> Vec<String> {
    args.iter()
        .enumerate()
        .filter(|(_, a)| *a == name)
        .filter_map(|(i, _)| args.get(i + 1).cloned())
        .collect()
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
        #[cfg(windows)]
        Some("remove-old") => {
            for line in sandbox::wfp::remove_old()? {
                println!("{line}");
            }
            println!("The network block Prospero installed is removed (D-72).");
            Ok(())
        }
        Some("check") => {
            let data = data_dir(args)?;
            std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
            // The log must exist, or "cannot read the log" would prove nothing.
            drop(
                by_your_leave::log::EventLog::open(data.join("log.db"))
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
                    "\nKNOWN: open on every Windows machine, and not closed by By Your Leave (D-44)."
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
    if let Ok(spec) = std::env::var("BYLEAVE_TEST_CRASH") {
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
                            "waiting for you: escalation {id}\n  see it with `byleave escalations --data {}`",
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

fn report(kernel: &Kernel, only: Option<by_your_leave::log::GoalId>) {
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

fn send(data: &Path, request: HumanRequest) -> Result<Value, String> {
    match human::request(data, request)? {
        HumanResponse::Ok { result } => Ok(result),
        HumanResponse::Error { message } => Err(message),
        HumanResponse::Event { .. } => Err("unexpected event from the kernel".into()),
    }
}

/// Send `request`. Once a device is enrolled, a request that decides
/// something is signed (D-65): by this machine's enrolled device, with
/// Windows Hello.
fn ask(data: &Path, request: HumanRequest) -> Result<Value, String> {
    let may_decide = matches!(
        request,
        HumanRequest::Answer { .. }
            | HumanRequest::SetPolicy { .. }
            | HumanRequest::OpenRoot {
                budgets: Some(_),
                ..
            }
            | HumanRequest::ReopenRoot { .. }
            | HumanRequest::SetRootBudget { .. }
            | HumanRequest::Undo { .. }
            | HumanRequest::LoadPack { .. }
            | HumanRequest::RemovePack { .. }
            | HumanRequest::ReleaseKillSwitch { .. }
            | HumanRequest::AcceptKnowledge { .. }
            | HumanRequest::RejectKnowledge { .. }
            | HumanRequest::RevertKnowledge { .. }
            | HumanRequest::RevokeDevice { .. }
            | HumanRequest::EnrolDevice { .. }
            | HumanRequest::PairPhone { .. }
    );
    if !may_decide {
        return send(data, request);
    }
    match local_device(data)? {
        Ok(Some(device)) => signed(data, request, &device),
        Ok(None) => send(data, request),
        // Devices are enrolled, none of them here: what needs no signature
        // still goes through.
        Err(enrolled) => send(data, request).map_err(|e| {
            if e.contains("must be signed") {
                format!(
                    "{e}. The enrolled devices are {}, and none of their keys is on this \
                     machine",
                    enrolled.join(", ")
                )
            } else {
                e
            }
        }),
    }
}

/// The enrolled device whose key this machine holds; `Ok(None)` if none is
/// enrolled; `Err` with the enrolled devices' names if none of their keys
/// is here.
#[cfg(windows)]
fn local_device(data: &Path) -> Result<Result<Option<String>, Vec<String>>, String> {
    use by_your_leave::hello;
    let devices = send(data, HumanRequest::Devices)?;
    let active: Vec<&str> = devices
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["revoked"].is_null())
        .filter_map(|d| d["name"].as_str())
        .collect();
    if active.is_empty() {
        return Ok(Ok(None));
    }
    for name in &active {
        if hello::exists(&hello::find_key(data, name)?) {
            return Ok(Ok(Some((*name).to_owned())));
        }
    }
    Ok(Err(active.iter().map(|n| (*n).to_owned()).collect()))
}

#[cfg(not(windows))]
fn local_device(_data: &Path) -> Result<Result<Option<String>, Vec<String>>, String> {
    Ok(Ok(None))
}

/// Prepare `request`, show what the kernel prepared, have Windows Hello
/// sign it as `device`, and send the signature (D-66).
#[cfg(windows)]
fn signed(data: &Path, request: HumanRequest, device: &str) -> Result<Value, String> {
    sign_as(data, request, device, device)
}

#[cfg(not(windows))]
fn signed(_data: &Path, _request: HumanRequest, _device: &str) -> Result<Value, String> {
    Err("signing needs Windows Hello (D-64)".into())
}

/// As `signed`, with the statement signed by the key named for `key_of`:
/// the device's own, or for a first enrolment or a recovery the new one.
#[cfg(windows)]
fn sign_as(
    data: &Path,
    request: HumanRequest,
    device: &str,
    key_of: &str,
) -> Result<Value, String> {
    use by_your_leave::hello;
    let prepared = send(
        data,
        HumanRequest::Prepare {
            request: Box::new(request.clone()),
            device: device.to_owned(),
        },
    );
    let prepared = match prepared {
        Ok(p) => p,
        // A role's question: it decides nothing.
        Err(e) if e.contains("is not an authority operation") => return send(data, request),
        Err(e) => return Err(e),
    };
    let statement = prepared["statement"].as_str().unwrap_or_default();
    let challenge = prepared["challenge"].as_str().unwrap_or_default();
    print_prepared(&prepared["view"], statement);
    println!("Windows Hello will ask you to confirm, as device `{device}`.");
    let signature = hello::sign(&hello::find_key(data, key_of)?, statement.as_bytes())?;
    send(
        data,
        HumanRequest::Signed {
            challenge: challenge.to_owned(),
            signature,
        },
    )
}

/// What a device is about to sign, from the kernel's data (FR-AUTH-7), as
/// every front end shows it (D-91).
#[cfg(windows)]
fn print_prepared(view: &Value, statement: &str) {
    let parts = by_your_leave_approval::view(view, statement);
    print!("{}", by_your_leave_approval::text(&parts));
}

/// The file the network dashboard keeps the phones' offered keys in, in the
/// data folder: `by_your_leave_dashboard::PHONE_KEYS` (#142).
const PHONE_KEYS: &str = "phone-keys.json";

/// The key `name` offers, and its short fingerprint, computed here from the
/// key itself, never taken from the file's text (#142).
fn offered_key(data: &Path, name: &str) -> Result<(String, String), String> {
    let offers: Value = std::fs::read_to_string(data.join(PHONE_KEYS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let Some(key) = offers[name]["public_key"].as_str() else {
        return Err(format!(
            "that phone offers no key: `{name}` has offered none to the network dashboard since \
             it started. In the app, Settings, \"Approve from this phone\", then try again"
        ));
    };
    let key = key.trim().to_ascii_lowercase();
    by_your_leave::signing::public_key(&key).map_err(|e| format!("the offered key: {e}"))?;
    let fingerprint = by_your_leave::signing::short_fingerprint(&key)?;
    Ok((key, fingerprint))
}

/// `byleave device enrol-phone`: enrol the key a paired phone offers as the
/// device `name`, signed by this computer's device (#142). The phone is
/// never the first device.
fn enrol_phone(data: &Path, name: &str) -> Result<(), String> {
    let (public_key, fingerprint) = offered_key(data, name)?;
    let devices = send(data, HumanRequest::Devices)?;
    let active: Vec<&str> = devices
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["revoked"].is_null())
        .filter_map(|d| d["name"].as_str())
        .collect();
    if active.is_empty() {
        return Err(
            "enrol this computer first (`byleave device enrol`): a phone is enrolled with the \
             signature of a device already enrolled"
                .into(),
        );
    }
    if active.contains(&name) {
        return Err(format!(
            "a device named `{name}` is already enrolled: revoke it first (`byleave device \
             revoke {name} --reason ...`)"
        ));
    }
    println!("Enrol the phone `{name}` as a device, to approve from it.");
    println!();
    println!("    Its key: {fingerprint}");
    println!();
    println!(
        "Check that the phone shows the same key. If it does not, cancel Windows Hello: \
         nothing is enrolled."
    );
    ask(
        data,
        HumanRequest::EnrolDevice {
            name: name.to_owned(),
            public_key,
            recover: false,
        },
    )?;
    println!("phone `{name}` enrolled: approvals on");
    Ok(())
}

/// `byleave device enrol`: make this machine's Windows Hello key for the
/// device, and enrol it (D-67).
#[cfg(windows)]
fn enrol(data: &Path, name: &str, recover: bool) -> Result<Value, String> {
    use by_your_leave::hello;
    if !hello::supported()? {
        return Err(
            "Windows Hello is not set up for this account: set up a PIN in Settings, Accounts, \
             Sign-in options, then try again"
                .into(),
        );
    }
    let devices = send(data, HumanRequest::Devices)?;
    let any = devices
        .as_array()
        .into_iter()
        .flatten()
        .any(|d| d["revoked"].is_null());
    // The first device and a recovery need an elevated caller with a
    // prompt (D-67). Say so before making a key the kernel would refuse;
    // the kernel checks again.
    if recover || !any {
        match human::current_elevation()? {
            human::Elevation::Prompted => {}
            human::Elevation::No => {
                return Err(
                    "the first device, and a recovery, are enrolled only from an \
                            elevated `byleave` (D-67): run it from a terminal opened as \
                            administrator"
                        .into(),
                );
            }
            human::Elevation::Silent => {
                return Err(
                    "this terminal is elevated, but User Account Control elevates \
                            without asking, so the kernel will refuse the enrolment (D-67): set \
                            it to ask, on the secure desktop (CHAT_SETUP.md, stage B, step 2)"
                        .into(),
                );
            }
        }
    }
    let key = hello::key_name(data, name)?;
    println!("Windows Hello will ask you to confirm, to make the key for `{name}`.");
    let public_key = hello::create(&key)?;
    let request = HumanRequest::EnrolDevice {
        name: name.to_owned(),
        public_key,
        recover,
    };
    // The first device and a recovery are signed by the new key itself;
    // a later one by a device already enrolled.
    let result = if recover || !any {
        sign_as(data, request, name, name)
    } else {
        match local_device(data)? {
            Ok(Some(signer)) => sign_as(data, request, &signer, &signer),
            _ => Err("no enrolled device's key is on this machine to sign for it".into()),
        }
    };
    if result.is_err() {
        let _ = hello::delete(&key);
    }
    result
}

#[cfg(not(windows))]
fn enrol(_data: &Path, _name: &str, _recover: bool) -> Result<Value, String> {
    Err("devices need Windows Hello (D-64)".into())
}

fn client(cmd: &str, args: &[String]) -> Result<(), String> {
    let data = data_dir(args)?;
    let pos = positionals(args);
    let need = |name: &str| flag(args, name).ok_or_else(|| format!("{cmd} needs {name}"));
    match cmd {
        "submit" => {
            let text = pos.join(" ");
            let request = match flag(args, "--under") {
                Some(under) => HumanRequest::FileGoal {
                    under,
                    description: text,
                    project: flag(args, "--project"),
                    simulate: has(args, "--simulate"),
                    pack: flag(args, "--pack"),
                },
                None => HumanRequest::SubmitGoal {
                    description: text,
                    project: flag(args, "--project"),
                    simulate: has(args, "--simulate"),
                    pack: flag(args, "--pack"),
                },
            };
            let r = ask(&data, request)?;
            println!("goal {}", r["goal"].as_str().unwrap_or("?"));
        }
        "open" => {
            let budgets = root_budgets(args)?;
            let r = ask(
                &data,
                HumanRequest::OpenRoot {
                    description: pos.join(" "),
                    budgets: open_roots_any(&budgets).then_some(budgets),
                },
            )?;
            let id = r["goal"].as_str().unwrap_or("?");
            println!("root {id} opened: file goals under it with `byleave submit --under {id}`");
        }
        "close" => {
            let [root] = pos.as_slice() else {
                return Err("usage: byleave close --data DIR ROOT [--reason TEXT]".into());
            };
            ask(
                &data,
                HumanRequest::CloseRoot {
                    goal: root.clone(),
                    reason: flag(args, "--reason"),
                },
            )?;
            println!("root {root} closed: it takes no new goal");
        }
        "reopen" => {
            let [root] = pos.as_slice() else {
                return Err("usage: byleave reopen --data DIR ROOT [--spend-micros N] \
                            [--model-calls N] [--actions N]"
                    .into());
            };
            let r = ask(
                &data,
                HumanRequest::ReopenRoot {
                    goal: root.clone(),
                    budgets: root_budgets(args)?,
                },
            )?;
            let b = &r["budgets"];
            println!(
                "root {root} reopened, with ${:.2} of model spend, {} model calls and {} actions \
                 over its whole life",
                b["spend_micros"].as_u64().unwrap_or(0) as f64 / 1e6,
                b["model_calls"],
                b["actions"]
            );
        }
        "result" => {
            let [goal, ..] = pos.as_slice() else {
                return Err("usage: byleave result --data DIR GOAL".into());
            };
            let r = ask(&data, HumanRequest::GoalResult { goal: goal.clone() })?;
            println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
        }
        "undo" => {
            let [action, ..] = pos.as_slice() else {
                return Err("usage: byleave undo --data DIR ACTION".into());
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
                if let Some(under) = &g.under {
                    println!("  under open root {under}");
                }
            }
            println!();
            for r in &v.open_roots {
                let dollars = |m: u64| format!("${:.2}", m as f64 / 1e6);
                let by = r
                    .client
                    .as_deref()
                    .map(|c| format!(", opened by client `{c}`"))
                    .unwrap_or_default();
                println!(
                    "root {}  {}{by}: {}\n  {} goal(s) under it; {} spent of {}, {} of {} \
                     model calls, {} of {} actions, over its whole life",
                    r.id,
                    if r.open { "open" } else { "closed" },
                    r.description,
                    r.goals.len(),
                    dollars(r.used_spend_micros),
                    dollars(r.budget_spend_micros),
                    r.used_model_calls,
                    r.budget_model_calls,
                    r.used_actions,
                    r.budget_actions
                );
            }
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
                let sensitive = if v.sensitive_packs.contains(&p.pack) {
                    " (sensitive: reaches no hosted model)"
                } else {
                    ""
                };
                println!(
                    "pack `{}`{sensitive}: actions of class {} and above wait for you",
                    p.pack, p.threshold
                );
            }
            match &v.kill_switch {
                Some(reason) => println!("kill switch ENGAGED: {reason}"),
                None => println!("kill switch released"),
            }
            if let Some(t) = &v.tool_sandbox {
                match (&t.engine, &t.reason) {
                    (Some(engine), _) => println!("tool sandbox {} on engine {engine}", t.state),
                    (None, Some(reason)) => println!("tool sandbox {}: {reason}", t.state),
                    (None, None) => println!("tool sandbox {}", t.state),
                }
            }
            for a in &v.adapters {
                println!("{}", adapter_line(a));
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
        "pair-phone" => {
            let [name] = pos.as_slice() else {
                return Err(
                    "usage: byleave pair-phone --data DIR NAME --code-hash HEX [--window]".into(),
                );
            };
            ask(
                &data,
                HumanRequest::PairPhone {
                    name: name.clone(),
                    code_hash: need("--code-hash")?,
                },
            )?;
            println!("phone `{name}` paired: open its link on the phone within ten minutes");
        }
        "answer" => {
            let [id, answer, ..] = pos.as_slice() else {
                return Err("usage: byleave answer --data DIR ID ANSWER [--note TEXT]".into());
            };
            let mut note = flag(args, "--note");
            // The dashboard hands over no note (D-94): the window it opens
            // asks for the answer to a need here (D-112).
            if asks_for_note(answer, note.as_deref(), std::io::stdin().is_terminal()) {
                println!(
                    "Your answer to the need. It is given to the role as your answer; type it, \
                     then press Enter:"
                );
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .map_err(|e| format!("cannot read your answer: {e}"))?;
                note = Some(line.trim().to_owned()).filter(|l| !l.is_empty());
            }
            ask(
                &data,
                HumanRequest::Answer {
                    escalation: id.clone(),
                    answer: answer.clone(),
                    note,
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
                    println!(
                        "  class 3 approvals wait {} s before the action runs \
                         (class3.delay_seconds), once a device signs them",
                        v.class3_delay_seconds
                    );
                }
                let status: StatusView = parse(ask(&data, HumanRequest::Status)?)?;
                // The orchestrator's budget is set as a pack's is (D-116).
                if let Some(v) = status
                    .orchestrator
                    .as_ref()
                    .filter(|_| flag(args, "--pack").is_none_or(|name| name == "orchestrator"))
                {
                    println!(
                        "the orchestrator (`orchestrator`), counting only its own use in each \
                         root goal:"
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
                if flag(args, "--pack").is_none()
                    && let Some(days) = status.phone_idle_days
                {
                    println!(
                        "installation: a paired phone unused for {days} days is removed (phone_idle_days)"
                    );
                }
            }
            [set, key, value] if set == "set" => {
                let value: Value =
                    serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.clone()));
                let request = match flag(args, "--goal") {
                    Some(goal) => HumanRequest::SetRootBudget {
                        goal,
                        key: key.clone(),
                        value,
                    },
                    None => HumanRequest::SetPolicy {
                        key: key.clone(),
                        value,
                        pack: flag(args, "--pack"),
                        global: has(args, "--global"),
                    },
                };
                let r = ask(&data, request)?;
                if r["changed"] == true {
                    println!("policy changed and logged");
                } else {
                    println!("already set to that value");
                }
            }
            _ => {
                return Err(
                    "usage: byleave policy --data DIR [set KEY VALUE] [--pack NAME | --global \
                     | --goal ROOT]"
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
                    if let Some(project) = &p.project {
                        println!("  project `{project}` for goals submitted without one");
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
                if let Some(state) = r["tool_sandbox"]["state"].as_str() {
                    match r["tool_sandbox"]["reason"].as_str() {
                        Some(reason) => println!("tool sandbox {state}: {reason}"),
                        None => println!("tool sandbox {state}"),
                    }
                }
            }
            [op, name] if op == "remove" => {
                ask(&data, HumanRequest::RemovePack { name: name.clone() })?;
                println!("pack `{name}` removed");
            }
            _ => return Err("usage: byleave pack --data DIR [load NAME | remove NAME]".into()),
        },
        "cancel" => {
            let [goal] = pos.as_slice() else {
                return Err("usage: byleave cancel --data DIR GOAL --reason TEXT".into());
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
                    before_seq: None,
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
                return Err("usage: byleave trace --data DIR EVENT".into());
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
                println!("  ... (cut short: follow a later event with `byleave trace`)");
            }
        }
        "tree" => {
            let [goal] = pos.as_slice() else {
                return Err("usage: byleave tree --data DIR GOAL".into());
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
                    "usage: byleave review --data DIR SAMPLE ok|concern [--note TEXT]".into(),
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
                    "usage: byleave knowledge --data DIR [accept ID | reject ID \
                     --reason TEXT | revert SKILL --reason TEXT]"
                        .into(),
                );
            }
        },
        "replay" if has(args, "--chat") => chat_replay(&data, args)?,
        "replay" => {
            let [invocation] = pos.as_slice() else {
                return Err("usage: byleave replay --data DIR INVOCATION [--model BINDING]".into());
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
        "replays" if has(args, "--runs") => {
            let r = ask(&data, HumanRequest::ReplayRuns { run: None })?;
            let runs = r.as_array().cloned().unwrap_or_default();
            if runs.is_empty() {
                println!("No chat replay runs. Start one with `byleave replay --chat`.");
            }
            for run in &runs {
                print_run(run);
            }
        }
        "replays" if has(args, "--run") => {
            let Some(id) = flag(args, "--run") else {
                return Err("usage: byleave replays --data DIR --runs | --run ID".into());
            };
            let r = ask(&data, HumanRequest::ReplayRuns { run: Some(id) })?;
            print_run(&r);
            print_run_turns(&r);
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
        "device" => match pos.as_slice() {
            [] => {
                let devices = ask(&data, HumanRequest::Devices)?;
                let list = devices.as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    println!(
                        "no device is enrolled: nothing is signed, and class 3 actions are \
                         rejected (D-58)"
                    );
                }
                for d in list {
                    let state = match d["revoked"].as_str() {
                        Some(r) => format!("revoked by {r}"),
                        None => "enrolled".to_owned(),
                    };
                    let key = d["key"].as_str().unwrap_or("?");
                    println!(
                        "{}  {state}  key {}",
                        d["name"].as_str().unwrap_or("?"),
                        &key[..key.len().min(16)]
                    );
                }
            }
            [op, name] if op == "enrol" => {
                let r = enrol(&data, name, has(args, "--recover"))?;
                println!("device `{name}` enrolled");
                for other in r["revoked"].as_array().into_iter().flatten() {
                    println!("device `{}` revoked", other.as_str().unwrap_or("?"));
                }
            }
            [op, name] if op == "enrol-phone" => {
                // The key is the one the phone offered the network
                // dashboard; no other source is taken.
                if !has(args, "--from-dashboard") {
                    return Err(
                        "usage: byleave device --data DIR enrol-phone NAME --from-dashboard".into(),
                    );
                }
                enrol_phone(&data, name)?;
            }
            [op, name] if op == "revoke" => {
                ask(
                    &data,
                    HumanRequest::RevokeDevice {
                        name: name.clone(),
                        reason: need("--reason")?,
                    },
                )?;
                println!("device `{name}` revoked");
            }
            _ => {
                return Err(
                    "usage: byleave device --data DIR [enrol NAME [--recover] | enrol-phone NAME \
                     --from-dashboard | revoke NAME --reason TEXT]"
                        .into(),
                );
            }
        },
        "withdraw" => {
            let [action] = pos.as_slice() else {
                return Err("usage: byleave withdraw --data DIR ACTION --reason TEXT".into());
            };
            ask(
                &data,
                HumanRequest::WithdrawApproval {
                    action: action.clone(),
                    reason: need("--reason")?,
                },
            )?;
            println!("approval withdrawn: the action is rejected");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// `byleave verify`: through the kernel when it runs, else from the log
/// itself, read only, so a log the kernel refuses can still be checked.
/// Start the dashboard's server beside this program, read the link it
/// prints, and open the browser on it (D-95). The server runs until this
/// command is stopped.
fn dashboard(args: &[String]) -> Result<(), String> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let data = data_dir(args)?;
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(format!("byleave-dashboard{}", std::env::consts::EXE_SUFFIX));
    let mut cmd = Command::new(&exe);
    cmd.arg("--data").arg(&data).arg("--with-parent");
    if let Some(pages) = flag(args, "--pages") {
        cmd.arg("--pages").arg(pages);
    }
    if let Some(settings) = flag(args, "--settings") {
        cmd.arg("--settings").arg(settings);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("start the dashboard's server {}: {e}", exe.display()))?;
    // Held until this command exits: the server stops when it closes.
    let _parent = child.stdin.take();
    let mut link = String::new();
    std::io::BufReader::new(child.stdout.take().expect("piped"))
        .read_line(&mut link)
        .map_err(|e| format!("read from the dashboard's server: {e}"))?;
    let link = link.trim();
    if !link.starts_with("http://127.0.0.1:") {
        let status = child.wait().map_err(|e| e.to_string())?;
        return Err(format!("the dashboard's server did not start ({status})"));
    }
    if has(args, "--no-browser") {
        println!("{link}");
    } else {
        open_browser(link)?;
        let address = link.split("/?").next().unwrap_or(link);
        println!(
            "The dashboard is open in your browser, at {address}/. The link works once. \n             Stop it with Ctrl+C."
        );
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the dashboard's server stopped ({status})"))
    }
}

/// Open `link` in the default browser. The link goes as one argument to a
/// program that opens addresses, through no command interpreter.
fn open_browser(link: &str) -> Result<(), String> {
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("rundll32.exe", vec!["url.dll,FileProtocolHandler", link])
    } else if cfg!(target_os = "macos") {
        ("open", vec![link])
    } else {
        ("xdg-open", vec![link])
    };
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|e| format!("open the browser with {program}: {e}"))
}

fn verify(args: &[String]) -> Result<(), String> {
    let data = data_dir(args)?;
    let report = match ask(&data, HumanRequest::Verify) {
        Ok(r) => r,
        Err(e) if e.starts_with("the log was altered") => return Err(e),
        Err(_) => serde_json::to_value(
            by_your_leave::log::verify(data.join("log.db"))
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
    match report["signatures"].as_u64() {
        Some(0) | None => {}
        Some(1) => println!("1 device signature checked against the keys enrolled in it"),
        Some(n) => println!("{n} device signatures checked against the keys enrolled in it"),
    }
    Ok(())
}

/// One adapter and the network it declares (D-77): recorded, not enforced.
fn adapter_line(a: &AdapterView) -> String {
    let sandboxed = if a.sandbox { ", sandboxed" } else { "" };
    let network = match a.network.as_deref() {
        None => "network not declared".to_owned(),
        Some([]) => "no network".to_owned(),
        Some(d) => format!("reaches {}", d.join(", ")),
    };
    let judged = match (a.kind.as_str(), a.local) {
        ("model", true) => ", local",
        ("model", false) => ", hosted",
        _ => "",
    };
    format!(
        "{} adapter `{}`{sandboxed}: {network}{judged}",
        a.kind, a.name
    )
}

/// `1 model call`, `2 model calls`.
const DAY_MS: i64 = 86_400_000;

/// The start of a `YYYY-MM-DD` day in UTC, in milliseconds since the epoch.
fn day_start_ms(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = &date[r];
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days_in).contains(&d) {
        return None;
    }
    // Days from the civil date (H. Hinnant's `days_from_civil`).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * DAY_MS)
}

/// The UTC day of `ms`, as `YYYY-MM-DD`.
fn day_of(ms: i64) -> String {
    // The civil date from days (H. Hinnant's `civil_from_days`).
    let z = ms.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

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

const CHAT_USAGE: &str = "usage: byleave replay --data DIR --chat --since YYYY-MM-DD \
     [--until YYYY-MM-DD] --model BINDING [--model BINDING ...] [--limit N]";

/// `byleave replay --chat`: start the run, say what it will do, and follow
/// it to its end (FR-BOT-4). Stopped meanwhile, the run goes on in the
/// kernel.
fn chat_replay(data: &Path, args: &[String]) -> Result<(), String> {
    let models = flags(args, "--model");
    if models.is_empty() {
        return Err(format!(
            "name a candidate with --model BINDING\n{CHAT_USAGE}"
        ));
    }
    let since = flag(args, "--since")
        .ok_or_else(|| format!("give the first day with --since YYYY-MM-DD\n{CHAT_USAGE}"))?;
    let since_ms = day_start_ms(&since)
        .ok_or_else(|| format!("--since: `{since}` is not a day: write YYYY-MM-DD"))?;
    let until = flag(args, "--until");
    let until_ms = match &until {
        Some(u) => {
            let start = day_start_ms(u)
                .ok_or_else(|| format!("--until: `{u}` is not a day: write YYYY-MM-DD"))?;
            if start < since_ms {
                return Err(format!("--until {u} is before --since {since}"));
            }
            start + DAY_MS - 1
        }
        None => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    };
    let limit = match flag(args, "--limit") {
        Some(l) => Some(
            l.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("--limit: `{l}` is not a number of turns"))?,
        ),
        None => None,
    };
    let plan = ask(
        data,
        HumanRequest::ChatReplay {
            since_ms,
            until_ms,
            models: models.clone(),
            limit,
            plan: false,
        },
    )?;
    let n = plan["turns"].as_u64().unwrap_or(0);
    let named: Vec<String> = models.iter().map(|m| format!("`{m}`")).collect();
    let against = match named.as_slice() {
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        [] => String::new(),
    };
    println!(
        "Replaying {} ({since} to {}) against {against}: about {}.",
        count(n, "chat turn", "chat turns"),
        day_of(until_ms),
        count(
            plan["calls"].as_u64().unwrap_or(0),
            "model call",
            "model calls"
        )
    );
    for m in &models {
        if let Some(left) = plan["left_out"][m.as_str()].as_u64() {
            println!(
                "Left out for `{m}`, which is hosted: {} that held sensitive content.",
                count(left, "turn", "turns")
            );
        }
    }
    println!(
        "Left by --limit: {}.",
        count(plan["left_by_limit"].as_u64().unwrap_or(0), "turn", "turns")
    );
    let Some(id) = plan["run"].as_str() else {
        println!("Nothing to replay.");
        return Ok(());
    };
    let run = loop {
        let run = ask(
            data,
            HumanRequest::ReplayRuns {
                run: Some(id.to_owned()),
            },
        )?;
        if run["status"] != "running" {
            break run;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    let id = run["id"].as_str().unwrap_or("?");
    let took = run["ended_ms"].as_i64().unwrap_or(0) - run["time_ms"].as_i64().unwrap_or(0);
    match run["status"].as_str() {
        Some("finished") => println!("Run {id} finished in {}.", span(took)),
        _ => println!(
            "Run {id} stopped after {}: the kill switch was engaged.",
            span(took)
        ),
    }
    print_totals(&run);
    println!("Read it turn by turn: byleave replays --data DIR --run {id}");
    Ok(())
}

/// A length of time, as the owner reads it.
fn span(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => format!("{:.1} s", ms.max(0) as f64 / 1000.0),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

/// Each candidate's totals in a run.
fn print_totals(run: &Value) {
    for m in run["models"].as_array().into_iter().flatten() {
        let m = m.as_str().unwrap_or("?");
        let t = &run["totals"][m];
        let n = |k: &str| t[k].as_u64().unwrap_or(0);
        println!(
            "  `{m}`: {}, {} failed or refused, {} left out, {} tokens, {}",
            count(n("replies"), "reply", "replies"),
            n("failed_or_refused"),
            n("left_out"),
            n("tokens"),
            span(n("time_ms") as i64)
        );
    }
}

/// A chat replay run: its window, candidates, status and totals.
fn print_run(run: &Value) {
    let models: Vec<String> = run["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| format!("`{}`", m.as_str().unwrap_or("?")))
        .collect();
    println!(
        "Run {}: {} to {}, against {}; {}, started {}",
        run["id"].as_str().unwrap_or("?"),
        day_of(run["since_ms"].as_i64().unwrap_or(0)),
        day_of(run["until_ms"].as_i64().unwrap_or(0)),
        models.join(", "),
        run["status"].as_str().unwrap_or("?"),
        utc_minute(run["time_ms"].as_i64().unwrap_or(0))
    );
    print_totals(run);
}

/// A run's turns: what woke each, how it ended when it ran, and each
/// candidate's reply or why it has none.
fn print_run_turns(run: &Value) {
    for (i, turn) in run["turns"].as_array().into_iter().flatten().enumerate() {
        println!();
        println!(
            "Turn {}, {}",
            i + 1,
            utc_minute(turn["time_ms"].as_i64().unwrap_or(0))
        );
        let who = match turn["trigger"]["from"].as_str() {
            Some("owner") => "Owner",
            _ => "Kernel",
        };
        println!(
            "  {who}: {}",
            turn["trigger"]["text"].as_str().unwrap_or("")
        );
        let recorded = &turn["recorded"];
        match recorded["reply"].as_str() {
            Some(text) => println!("  Recorded: {text}"),
            None => println!(
                "  Recorded: failed: {}",
                recorded["failed"].as_str().unwrap_or("")
            ),
        }
        for m in run["models"].as_array().into_iter().flatten() {
            let m = m.as_str().unwrap_or("?");
            let c = &turn["candidates"][m];
            if let Some(text) = c["reply"].as_str() {
                println!("  `{m}`: {text}");
                let ops: Vec<&str> = c["requests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| r["op"].as_str().unwrap_or("?"))
                    .collect();
                if !ops.is_empty() {
                    println!("    Not carried out: {}", ops.join(", "));
                }
            } else if let Some(e) = c["failed"].as_str() {
                println!("  `{m}`: failed: {e}");
            } else if let Some(e) = c["refused"].as_str() {
                println!("  `{m}`: refused: {e}");
            } else if c["left_out"].is_string() {
                println!("  `{m}`: left out: sensitive");
            } else {
                println!("  `{m}`: not replayed");
            }
        }
    }
}

/// A time to the minute, in UTC.
fn utc_minute(ms: i64) -> String {
    let in_day = ms.rem_euclid(DAY_MS) / 60_000;
    format!("{} {:02}:{:02} UTC", day_of(ms), in_day / 60, in_day % 60)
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
    // A question of the two quoting kinds logged before D-96 holds a role's
    // words: labelled as in the view before signing.
    if let Some(note) = by_your_leave_approval::question_note(&v.kind, &v.quoted) {
        println!("  {note}");
    }
    // Another party's words the kernel quotes, apart from its own (D-96).
    for q in &v.quoted {
        println!(
            "  quoted, a role's words and not the kernel's: {}",
            by_your_leave_approval::escape_direction(&serde_json::to_string(q).unwrap_or_default())
        );
    }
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

/// The budgets `open` and `reopen` name (D-80).
fn root_budgets(args: &[String]) -> Result<RootBudgets, String> {
    let number = |name: &str| -> Result<Option<u64>, String> {
        flag(args, name)
            .map(|v| {
                v.parse::<u64>()
                    .map_err(|_| format!("{name} needs a whole number, 0 or more"))
            })
            .transpose()
    };
    Ok(RootBudgets {
        spend_micros: number("--spend-micros")?,
        model_calls: number("--model-calls")?,
        actions: number("--actions")?,
    })
}

fn open_roots_any(b: &RootBudgets) -> bool {
    b.spend_micros.is_some() || b.model_calls.is_some() || b.actions.is_some()
}

/// Whether `byleave answer` asks for the note at its console: the answer
/// `answer` to a need takes one (D-112), and none was given, and someone is
/// there to type it.
fn asks_for_note(answer: &str, note: Option<&str>, interactive: bool) -> bool {
    answer == "answer" && note.is_none() && interactive
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `device_b.der`'s public key, and its short fingerprint worked out
    /// apart from this code (#142).
    const PHONE_KEY: &str = "30820122300d06092a864886f70d01010105000382010f003082010a0282010100c7a73b3fe11294ef172c333badd3819df9ebb94c0324c9775b8a82de1645b5e9e83046eff09e4ba2ac14840fdb4b779ffa353fe148e316f518a9e883368f5e4c3c20b6eaf14a581a3384d5781efa9abc16802db3889ec0bfdb79f645798b49115db6cb8452b7807945d0090db477c898fe50d9901e2dd06ca310fc7a94cdac483ffc350a5dc86031b6f000154bcd6bf19f0bc72c4539d2083bfc429d1d20ffea1ce8be1cb9a26a4e3a5d7290ff4b9a8e189b850d9a96b8500c9550ab7171a0b5b13a4f066e478c042fe0828772e1ac00df3842ae218e52996f9a0a1c323b7bec819f2415d0045c5e30f22282f61a26b94b3f21a8fd7368af4bc70b70df9dd9c10203010001";

    fn offers_in(text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "byleave-offers-{}-{}",
            std::process::id(),
            DAY_MS.wrapping_add(text.len() as i64)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(PHONE_KEYS), text).unwrap();
        dir
    }

    #[test]
    fn an_offered_key_is_read_with_the_fingerprint_of_the_key_itself() {
        // The file's fingerprint is wrong: the one shown is the key's own.
        let dir = offers_in(&format!(
            r#"{{"pixel":{{"public_key":"{PHONE_KEY}","fingerprint":"0000 0000 0000 0000"}}}}"#
        ));
        assert_eq!(
            offered_key(&dir, "pixel").unwrap(),
            (PHONE_KEY.to_owned(), "8bc6 1489 471d 176f".to_owned())
        );
        let none = offered_key(&dir, "tablet").unwrap_err();
        assert!(none.contains("offers no key"), "{none}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_offered_key_that_is_not_an_rsa_key_is_refused() {
        let dir = offers_in(r#"{"pixel":{"public_key":"deadbeef"}}"#);
        assert!(offered_key(&dir, "pixel").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_offers_file_is_no_offer() {
        let dir = std::env::temp_dir().join(format!("byleave-no-offers-{}", std::process::id()));
        let none = offered_key(&dir, "pixel").unwrap_err();
        assert!(none.contains("offers no key"), "{none}");
    }

    #[test]
    fn a_day_starts_at_midnight_utc() {
        assert_eq!(day_start_ms("1970-01-01"), Some(0));
        assert_eq!(day_start_ms("1970-01-02"), Some(DAY_MS));
        assert_eq!(day_start_ms("2000-03-01"), Some(951_868_800_000));
        assert_eq!(day_start_ms("2026-12-14"), Some(1_797_206_400_000));
        assert_eq!(day_start_ms("2024-02-29"), Some(1_709_164_800_000));
    }

    #[test]
    fn a_malformed_or_impossible_day_is_none() {
        for bad in [
            "12/07/2026",
            "2026-13-01",
            "2026-12",
            "2026-12-1",
            "2026-00-10",
            "2026-02-29",
            "2025-04-31",
            "tomorrow",
            "",
            "2026-12-14x",
            "+026-12-14",
        ] {
            assert_eq!(day_start_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_time_reads_as_its_utc_day() {
        assert_eq!(day_of(0), "1970-01-01");
        assert_eq!(day_of(DAY_MS - 1), "1970-01-01");
        assert_eq!(day_of(1_797_206_400_000 + 5), "2026-12-14");
        assert_eq!(day_of(1_709_164_800_000), "2024-02-29");
        for d in ["2000-02-29", "1999-12-31", "2026-01-01", "2100-03-01"] {
            assert_eq!(day_of(day_start_ms(d).unwrap()), d);
        }
    }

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

    /// D-112: the window the dashboard opens asks for the answer to a need,
    /// and nothing else; a note given, or no console, asks nothing.
    #[test]
    fn only_an_answer_to_a_need_without_a_note_at_a_console_asks_for_one() {
        assert!(super::asks_for_note("answer", None, true));
        assert!(!super::asks_for_note("answer", Some("rain"), true));
        assert!(!super::asks_for_note("answer", None, false));
        assert!(!super::asks_for_note("retry", None, true));
        assert!(!super::asks_for_note("approve", None, true));
    }
}
