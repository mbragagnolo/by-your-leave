//! `byleave-dashboard`: the dashboard's server (stage C, D-95).
//! `byleave dashboard` starts it and opens the browser; it is not usually
//! run by hand.
//!
//! ```text
//! byleave-dashboard --data <folder> [--pages <folder>] [--settings <file>] [--port <n>] [--with-parent]
//! byleave-dashboard --data <folder> --listen <addr:port> --host <name> [--host <name>...] [--pages <folder>] [--settings <file>]
//! ```
//!
//! With `--with-parent`, it stops when its input closes: when the
//! `byleave` that started it exits.
//!
//! It prints one line, the link to open, with the secret that works once,
//! and serves until it is stopped. A decision made on a page is handed to the
//! `byleave` beside it, for the same data folder (D-94). With `--settings`,
//! the pages may read and replace that one file (D-111).
//!
//! With `--listen`, it is the network dashboard instead (stage C part 4,
//! D-104 to D-106): started at sign-in, it listens on the private network's
//! address for paired phones, answers that address and the `--host` names,
//! writes `dashboard-network.json` (`{"link": "http://NAME:PORT"}`, the first
//! name) into the data folder, and hands no decision to anything. If the
//! address is not this machine's yet, it exits with an error naming it, and
//! the sign-in task starts it again; it does not retry on a timer.

use by_your_leave_dashboard::{
    ByleaveLauncher, Dashboard, NETWORK_LINK, Network, Options, PipeKernel, SystemClock,
};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: byleave-dashboard --data <folder> [--pages <folder>] [--settings <file>] [--port <n>] \
                     | --data <folder> --listen <addr:port> --host <name> [--host <name>...]";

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
    let mut listen: Option<std::net::SocketAddr> = None;
    let mut hosts = Vec::new();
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
            "--settings" => options.settings = Some(PathBuf::from(value()?)),
            "--port" => {
                options.port = value()?
                    .parse()
                    .map_err(|_| format!("--port is a number. {USAGE}"))?
            }
            "--listen" => {
                let v = value()?;
                listen = Some(
                    v.parse()
                        .map_err(|_| format!("--listen is an address and a port: {v}. {USAGE}"))?,
                )
            }
            "--host" => hosts.push(host(&value()?)?),
            _ => return Err(format!("unknown argument {a}. {USAGE}")),
        }
    }
    let data = data.ok_or(USAGE)?;
    if listen.is_none() && !hosts.is_empty() {
        return Err(format!("--host goes with --listen. {USAGE}"));
    }
    if let Some(pages) = &options.pages
        && !pages.is_dir()
    {
        return Err(format!("no folder of pages at {}", pages.display()));
    }
    if let Some(listen) = listen {
        return network(data, listen, hosts, options);
    }
    // The data folder `byleave` is started with is the server's own (D-94).
    let byleave = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(format!("byleave{}", std::env::consts::EXE_SUFFIX));
    options.launcher = Some(Arc::new(ByleaveLauncher {
        exe: byleave,
        data: data.clone(),
    }));
    // A phone is added with the network dashboard's link, from here.
    options.data = Some(data.clone());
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

/// A name the private network gives this machine: letters, digits, `-` and
/// `.`, as a `Host` header carries it.
fn host(name: &str) -> Result<String, String> {
    let ok = !name.is_empty()
        && name.len() <= 253
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if ok {
        Ok(name.to_ascii_lowercase())
    } else {
        Err(format!("--host is a name of this machine: {name}. {USAGE}"))
    }
}

/// The network mode: no launcher, a phone's sessions from the kernel.
fn network(
    data: PathBuf,
    listen: std::net::SocketAddr,
    hosts: Vec<String>,
    mut options: Options,
) -> Result<(), String> {
    if hosts.is_empty() {
        return Err(format!("--listen needs a --host. {USAGE}"));
    }
    options.launcher = None;
    // The phones' offered keys are kept in the data folder, where the
    // desktop's server and `byleave` read them (#142, B-154).
    options.data = Some(data.clone());
    options.network = Some(Network {
        listen,
        hosts,
        clock: Arc::new(SystemClock),
    });
    let dashboard = Dashboard::start(Arc::new(PipeKernel { data: data.clone() }), options)
        .map_err(|e| {
            format!("{e}: is the private network up, and {listen} this machine's address?")
        })?;
    let file = data.join(NETWORK_LINK);
    let text = serde_json::json!({ "link": dashboard.link }).to_string();
    std::fs::write(&file, text).map_err(|e| format!("write {}: {e}", file.display()))?;
    dashboard.wait();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_a_plain_name() {
        assert_eq!(host("Desk.Mesh").unwrap(), "desk.mesh");
        assert_eq!(host("desk").unwrap(), "desk");
        for bad in ["", "desk:80", "desk/x", "desk mesh", "dësk"] {
            assert!(host(bad).is_err(), "{bad}");
        }
    }
}
