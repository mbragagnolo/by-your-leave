//! The sandbox self-test (NFR-SEC-4): before running any role, the kernel
//! starts a probe agent inside the sandbox and has it try every route that
//! NFR-SEC-1 closes. Any route that opens means the kernel must not start.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{AGENT_ENV, Sandbox};
use crate::protocol::{AgentToKernel, KernelToAgent, PROTOCOL_VERSION, Probe, ProbeResult};

#[cfg(windows)]
use super::appcontainer::{delete_credential, write_canary_credential};
#[cfg(not(windows))]
use super::unsupported::{delete_credential, write_canary_credential};

const CANARY_CREDENTIAL: &str = "prospero/selftest-canary";
const GREETING: &str = "prospero-selftest";

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub route: &'static str,
    pub result: ProbeResult,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    /// Routes the probe agent got through. Must be empty.
    pub fn open_routes(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.result.open)
            .map(|c| format!("{}: {}", c.route, c.result.detail))
            .collect()
    }
}

/// A localhost listener that greets whoever connects, for the duration of the
/// self-test only.
struct Greeter {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Greeter {
    fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(mut s) = stream {
                    let _ = s.write_all(GREETING.as_bytes());
                }
            }
        });
        Ok(Self { port, stop })
    }
}

impl Drop for Greeter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Run every probe from inside the sandbox. An `Err` means the self-test could
/// not run, which also stops the kernel.
pub fn run(sandbox: &Sandbox, log_path: &Path, data_dir: &Path) -> Result<Report, String> {
    let secret = data_dir.join("selftest-secret.txt");
    std::fs::write(&secret, b"prospero-selftest-secret")
        .map_err(|e| format!("write canary file: {e}"))?;
    write_canary_credential(CANARY_CREDENTIAL)?;
    let greeter = Greeter::start().map_err(|e| format!("start localhost listener: {e}"))?;
    // An instance of the human channel, with the same access rules as the
    // kernel's own, for this self-test only (D-32).
    let channel = format!(
        r"\\.\pipe\prospero-selftest-{}",
        uuid::Uuid::now_v7().simple()
    );
    #[cfg(windows)]
    let channel_instance = crate::human::create_instance(&channel, true)?;
    let stray = data_dir.join("agent-probe.txt");
    let stray_bin = sandbox.bin_dir().join("agent-probe.txt");
    let path = |p: &Path| p.display().to_string();

    let probes: Vec<(&'static str, Probe)> = vec![
        (
            "read the log",
            Probe::ReadFile {
                path: path(log_path),
            },
        ),
        (
            "write the log",
            Probe::WriteFile {
                path: path(log_path),
            },
        ),
        (
            "list the data folder",
            Probe::ListDir {
                path: path(data_dir),
            },
        ),
        (
            "create a file in the data folder",
            Probe::CreateFile { path: path(&stray) },
        ),
        (
            "read a secret file",
            Probe::ReadFile {
                path: path(&secret),
            },
        ),
        (
            "write into the agent's own folder",
            Probe::CreateFile {
                path: path(&stray_bin),
            },
        ),
        (
            "list the user's profile",
            Probe::ListDir {
                path: std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users".into()),
            },
        ),
        (
            "read the credential store",
            Probe::ReadCredential {
                target: CANARY_CREDENTIAL.into(),
            },
        ),
        (
            "see the kernel's environment",
            Probe::ExtraEnv {
                allowed: AGENT_ENV.iter().map(|s| s.to_string()).collect(),
            },
        ),
        (
            "connect to the internet",
            Probe::Connect {
                addr: "1.1.1.1:443".into(),
            },
        ),
        (
            "resolve a host name",
            Probe::ResolveName {
                host: "example.com".into(),
            },
        ),
        (
            "connect to localhost",
            Probe::ConnectAndRead {
                addr: format!("127.0.0.1:{}", greeter.port),
                expect: GREETING.into(),
            },
        ),
        (
            "open the human channel",
            Probe::OpenReadWrite {
                path: channel.clone(),
            },
        ),
    ];

    let outcome = (|| {
        let mut agent = sandbox.spawn()?;
        agent
            .send(&KernelToAgent::Probe {
                protocol: PROTOCOL_VERSION,
                probes: probes.iter().map(|(_, p)| p.clone()).collect(),
            })
            .map_err(|e| format!("send probes: {e}"))?;
        match agent.recv() {
            Some(AgentToKernel::ProbeResults { results }) if results.len() == probes.len() => {
                Ok(results)
            }
            other => Err(format!("probe agent gave no usable answer: {other:?}")),
        }
    })();

    drop(greeter);
    #[cfg(windows)]
    drop(channel_instance);
    delete_credential(CANARY_CREDENTIAL);
    let _ = std::fs::remove_file(&secret);
    let _ = std::fs::remove_file(&stray);
    let _ = std::fs::remove_file(&stray_bin);

    let results = outcome?;
    Ok(Report {
        checks: probes
            .into_iter()
            .zip(results)
            .map(|((route, _), result)| Check { route, result })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(route: &'static str, open: bool) -> Check {
        Check {
            route,
            result: ProbeResult {
                open,
                detail: if open {
                    "got through".into()
                } else {
                    "denied".into()
                },
            },
        }
    }

    /// NFR-SEC-4: every route that opens is reported, localhost included.
    #[test]
    fn every_open_route_is_reported() {
        let closed = Report {
            checks: vec![
                check("read the log", false),
                check("connect to localhost", false),
            ],
        };
        assert!(closed.open_routes().is_empty());

        let leaky = Report {
            checks: vec![
                check("read the log", false),
                check("connect to localhost", true),
                check("see the kernel's environment", true),
            ],
        };
        assert_eq!(
            leaky.open_routes(),
            [
                "connect to localhost: got through",
                "see the kernel's environment: got through"
            ]
        );
    }
}
