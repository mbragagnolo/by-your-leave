//! Background services that model or tool adapters need, such as a local
//! model server (D-37). Declared in configuration, never named here
//! (invariant 12). The kernel starts a service only if a configured role
//! uses an adapter that needs it, and stops it, with every process it
//! started, when the kernel stops.
//!
//! The kernel does not talk to a service: adapters do. So there is no
//! readiness check here; an adapter waits for its server to answer.
//! If a service cannot start because another copy already serves (its port
//! is taken), it exits on its own and the adapters use the other copy, which
//! the kernel neither owns nor stops.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::config::ServiceConfig;

/// Environment a service always receives; `env` and `pass_env` add to it.
const SERVICE_ENV: &[&str] = &[
    "SystemRoot",
    "TEMP",
    "TMP",
    "LOCALAPPDATA",
    "APPDATA",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATH",
];

struct Running {
    name: String,
    child: Child,
    #[cfg(windows)]
    _tree: job::Tree,
}

/// The services this kernel started. Dropping it stops them.
#[derive(Default)]
pub struct Services {
    running: Vec<Running>,
}

impl Services {
    /// Start each service, logging its output to `<log_dir>/<name>.log`.
    pub fn start(
        services: &BTreeMap<String, ServiceConfig>,
        log_dir: &Path,
    ) -> Result<Self, String> {
        let mut out = Services::default();
        if services.is_empty() {
            return Ok(out);
        }
        std::fs::create_dir_all(log_dir).map_err(|e| format!("{}: {e}", log_dir.display()))?;
        for (name, s) in services {
            let log = std::fs::File::create(log_dir.join(format!("{name}.log")))
                .map_err(|e| format!("service `{name}` log: {e}"))?;
            let mut cmd = Command::new(&s.command);
            cmd.args(&s.args)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::from(
                    log.try_clone()
                        .map_err(|e| format!("service `{name}` log: {e}"))?,
                ))
                .stderr(Stdio::from(log));
            for k in SERVICE_ENV
                .iter()
                .copied()
                .chain(s.pass_env.iter().map(String::as_str))
            {
                if let Ok(v) = std::env::var(k) {
                    cmd.env(k, v);
                }
            }
            for (k, v) in &s.env {
                cmd.env(k, v);
            }
            #[cfg(windows)]
            let tree = job::Tree::new().map_err(|e| format!("service `{name}`: {e}"))?;
            let child = cmd
                .spawn()
                .map_err(|e| format!("cannot start service `{name}` ({}): {e}", s.command))?;
            #[cfg(windows)]
            tree.add(&child)
                .map_err(|e| format!("service `{name}`: {e}"))?;
            out.running.push(Running {
                name: name.clone(),
                child,
                #[cfg(windows)]
                _tree: tree,
            });
        }
        Ok(out)
    }

    /// (name, process id) of each service this kernel started.
    pub fn started(&self) -> Vec<(String, u32)> {
        self.running
            .iter()
            .map(|r| (r.name.clone(), r.child.id()))
            .collect()
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        for r in &mut self.running {
            // Closing the job (when `r` drops) ends every process the service
            // started; this ends the service itself on any platform.
            let _ = r.child.kill();
            let _ = r.child.wait();
        }
    }
}

#[cfg(windows)]
mod job {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::*;
    use windows::core::PCWSTR;

    /// A job object that kills every process in it when it is closed, so a
    /// service's children (a model server's runners, holding video memory)
    /// end with it, even if the kernel itself dies.
    pub struct Tree(HANDLE);

    // The handle is owned by this value alone.
    unsafe impl Send for Tree {}

    impl Tree {
        pub fn new() -> Result<Self, String> {
            unsafe {
                let job = CreateJobObjectW(None, PCWSTR::null())
                    .map_err(|e| format!("CreateJobObjectW: {}", e.message()))?;
                let tree = Tree(job);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    tree.0,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
                .map_err(|e| format!("SetInformationJobObject: {}", e.message()))?;
                Ok(tree)
            }
        }

        pub fn add(&self, child: &Child) -> Result<(), String> {
            unsafe {
                AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle()))
                    .map_err(|e| format!("AssignProcessToJobObject: {}", e.message()))
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}
