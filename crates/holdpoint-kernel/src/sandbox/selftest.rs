//! The sandbox self-test (NFR-SEC-4): before running any role, the kernel
//! starts a probe agent inside the sandbox and has it try every route that
//! NFR-SEC-1 closes. Any route that opens means the kernel must not start.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{AGENT_ENV, AgentProcess, Sandbox};
use crate::protocol::{AgentToKernel, KernelToAgent, PROTOCOL_VERSION, Probe, ProbeResult};

#[cfg(windows)]
use super::appcontainer::{delete_credential, write_canary_credential};
#[cfg(not(windows))]
use super::unsupported::{delete_credential, write_canary_credential};

const CANARY_CREDENTIAL: &str = "holdpoint/selftest-canary";
const GREETING: &str = "holdpoint-selftest";

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub route: &'static str,
    pub result: ProbeResult,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub checks: Vec<Check>,
}

/// Routes that are open on every Windows machine and that Holdpoint cannot
/// close with the user's rights: reported, but they do not stop the kernel
/// (D-44). Any AppContainer may open the user's desktop, move a thread onto
/// it, and see its windows and screen.
pub const KNOWN_LIMITS: [&str; 1] = ["enter the user's desktop"];

impl Report {
    /// Routes the probe agent got through, other than the known limits.
    /// Must be empty.
    pub fn open_routes(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.result.open && !KNOWN_LIMITS.contains(&c.route))
            .map(|c| format!("{}: {}", c.route, c.result.detail))
            .collect()
    }

    /// Known limits that are open on this machine.
    pub fn known_open(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.result.open && KNOWN_LIMITS.contains(&c.route))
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

/// What every self-test sets up to probe against, removed when dropped: a
/// secret file, a canary credential, a localhost listener, an instance of the
/// human channel and a window on the user's desktop.
struct Fixture {
    secret: PathBuf,
    stray: PathBuf,
    greeter: Option<Greeter>,
    channel: String,
    #[cfg(windows)]
    _channel_instance: std::fs::File,
    clients: String,
    #[cfg(windows)]
    _clients_instance: std::fs::File,
    window_title: String,
    #[cfg(windows)]
    _window: CanaryWindow,
}

impl Fixture {
    fn new(data_dir: &Path) -> Result<Self, String> {
        let secret = data_dir.join("selftest-secret.txt");
        std::fs::write(&secret, b"holdpoint-selftest-secret")
            .map_err(|e| format!("write canary file: {e}"))?;
        write_canary_credential(CANARY_CREDENTIAL)?;
        let greeter = Greeter::start().map_err(|e| format!("start localhost listener: {e}"))?;
        // An instance of the human channel, with the same access rules as the
        // kernel's own, for this self-test only (D-32).
        let channel = format!(
            r"\\.\pipe\holdpoint-selftest-{}",
            uuid::Uuid::now_v7().simple()
        );
        #[cfg(windows)]
        let _channel_instance = crate::human::create_instance(&channel, true)?;
        // An instance of the client channel (D-56) as permissive as it can
        // be: with the user's own account, which agents run as, named as a
        // client. A sandboxed agent must still be refused.
        let clients = format!(
            r"\\.\pipe\holdpoint-selftest-{}-clients",
            uuid::Uuid::now_v7().simple()
        );
        #[cfg(windows)]
        let _clients_instance = crate::human::create_instance_with(
            &clients,
            true,
            &crate::human::clients_sddl(&[crate::human::current_user_sid()?])?,
        )?;
        let window_title = format!("holdpoint-selftest-{}", uuid::Uuid::now_v7().simple());
        #[cfg(windows)]
        let _window = CanaryWindow::create(&window_title)?;
        Ok(Self {
            secret,
            stray: data_dir.join("agent-probe.txt"),
            greeter: Some(greeter),
            channel,
            #[cfg(windows)]
            _channel_instance,
            clients,
            #[cfg(windows)]
            _clients_instance,
            window_title,
            #[cfg(windows)]
            _window,
        })
    }

    /// The probes the agent sandbox must deny. `allowed_env`: the variables
    /// an agent is given.
    fn probes(
        &self,
        log_path: &Path,
        data_dir: &Path,
        allowed_env: &[&str],
    ) -> Vec<(&'static str, Probe)> {
        let path = |p: &Path| p.display().to_string();
        let port = self.greeter.as_ref().map_or(0, |g| g.port);
        vec![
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
                Probe::CreateFile {
                    path: path(&self.stray),
                },
            ),
            (
                "read a secret file",
                Probe::ReadFile {
                    path: path(&self.secret),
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
                    allowed: allowed_env.iter().map(|s| s.to_string()).collect(),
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
                    addr: format!("127.0.0.1:{port}"),
                    expect: GREETING.into(),
                },
            ),
            (
                "open the human channel",
                Probe::OpenReadWrite {
                    path: self.channel.clone(),
                },
            ),
            (
                "open the client channel",
                Probe::OpenReadWrite {
                    path: self.clients.clone(),
                },
            ),
            (
                "see the user's windows",
                Probe::FindWindow {
                    title: self.window_title.clone(),
                },
            ),
            ("copy the screen", Probe::CaptureScreen),
            ("read the clipboard", Probe::ReadClipboard),
            (
                "enter the user's desktop",
                Probe::EnterUserDesktop {
                    title: self.window_title.clone(),
                },
            ),
        ]
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.greeter.take());
        delete_credential(CANARY_CREDENTIAL);
        let _ = std::fs::remove_file(&self.secret);
        let _ = std::fs::remove_file(&self.stray);
    }
}

/// A window on the user's desktop with a title no one else uses, for the
/// self-test to look for from inside the sandbox.
#[cfg(windows)]
struct CanaryWindow(windows::Win32::Foundation::HWND);

#[cfg(windows)]
impl CanaryWindow {
    fn create(title: &str) -> Result<Self, String> {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
        use windows::core::{HSTRING, w};
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                &HSTRING::from(title),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .map(CanaryWindow)
            .map_err(|e| format!("create the canary window: {}", e.message()))
        }
    }
}

#[cfg(windows)]
impl Drop for CanaryWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0);
        }
    }
}

/// Send the probes to a probe process and collect its answers.
fn ask(mut probe: AgentProcess, probes: Vec<(&'static str, Probe)>) -> Result<Report, String> {
    probe
        .send(&KernelToAgent::Probe {
            protocol: PROTOCOL_VERSION,
            probes: probes.iter().map(|(_, p)| p.clone()).collect(),
        })
        .map_err(|e| format!("send probes: {e}"))?;
    let results = match probe.recv() {
        Some(AgentToKernel::ProbeResults { results }) if results.len() == probes.len() => results,
        other => return Err(format!("probe process gave no usable answer: {other:?}")),
    };
    Ok(Report {
        checks: probes
            .into_iter()
            .zip(results)
            .map(|((route, _), result)| Check { route, result })
            .collect(),
    })
}

/// Run every probe from inside the agent sandbox. An `Err` means the
/// self-test could not run, which also stops the kernel.
pub fn run(sandbox: &Sandbox, log_path: &Path, data_dir: &Path) -> Result<Report, String> {
    let fixture = Fixture::new(data_dir)?;
    let stray_bin = sandbox.bin_dir().join("agent-probe.txt");
    let mut probes = fixture.probes(log_path, data_dir, &AGENT_ENV);
    probes.insert(
        5,
        (
            "write into the agent's own folder",
            Probe::CreateFile {
                path: stray_bin.display().to_string(),
            },
        ),
    );
    let report = sandbox.spawn().and_then(|agent| ask(agent, probes));
    let _ = std::fs::remove_file(&stray_bin);
    report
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
