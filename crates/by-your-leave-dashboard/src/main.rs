//! `byleave-dashboard`: the dashboard's server (stage C part 1, D-95).
//! `byleave dashboard` starts it and opens the browser; it is not usually
//! run by hand.
//!
//! ```text
//! byleave-dashboard --data <folder> [--pages <folder>] [--port <n>] [--with-parent]
//! ```
//!
//! With `--with-parent`, it stops when its input closes: when the
//! `byleave` that started it exits.
//!
//! It prints one line, the link to open, with the secret that works once,
//! and serves until it is stopped.

use by_your_leave_dashboard::{Dashboard, Options, PipeKernel};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: byleave-dashboard --data <folder> [--pages <folder>] [--port <n>]";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("byleave-dashboard: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut data = None;
    let mut options = Options::default();
    let mut with_parent = false;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value. {USAGE}"))
        };
        match a.as_str() {
            "--data" => data = Some(PathBuf::from(value()?)),
            "--with-parent" => with_parent = true,
            "--pages" => options.pages = Some(PathBuf::from(value()?)),
            "--port" => {
                options.port = value()?
                    .parse()
                    .map_err(|_| format!("--port is a number. {USAGE}"))?
            }
            _ => return Err(format!("unknown argument {a}. {USAGE}")),
        }
    }
    let data = data.ok_or(USAGE)?;
    if let Some(pages) = &options.pages
        && !pages.is_dir()
    {
        return Err(format!("no folder of pages at {}", pages.display()));
    }
    let dashboard = Dashboard::start(Arc::new(PipeKernel { data }), options)?;
    // Started by `byleave dashboard`, it stops with it: `byleave` holds the
    // other end of its input, which closes when `byleave` exits.
    if with_parent {
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            std::process::exit(0);
        });
    }
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", dashboard.link).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    dashboard.wait();
    Ok(())
}
