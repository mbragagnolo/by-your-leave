//! Windows agent sandbox: one AppContainer profile with no capabilities
//! (D-25). Proven by the spike in `docs/spikes/P-3-appcontainer.md`.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::Credentials::*;
use windows::Win32::Security::Isolation::*;
use windows::Win32::Security::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::{AGENT_ENV, PROFILE};
use crate::protocol::{AgentToKernel, KernelToAgent, MAX_LINE_BYTES};

fn win(context: &str, e: windows::core::Error) -> String {
    format!("{context}: {}", e.message())
}

/// The prepared sandbox: the profile's SID and the folder holding the agent
/// binary, which is all an agent may read.
pub struct Sandbox {
    sid: PSID,
    bin_dir: PathBuf,
    agent_exe: PathBuf,
}

// The SID is allocated by Windows for this value alone and only read.
unsafe impl Send for Sandbox {}

impl Drop for Sandbox {
    fn drop(&mut self) {
        unsafe { FreeSid(self.sid) };
    }
}

impl Sandbox {
    /// Create (or reuse) the profile, copy the agent binary into `bin_dir`, and
    /// grant the profile read and execute there and nowhere else.
    pub fn prepare(agent_src: &Path, bin_dir: &Path) -> Result<Self, String> {
        // Creating the profile is not safe to race: serialize it in this
        // process, and treat any failure as "another process got there first"
        // when the profile can then be found.
        static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = CREATE.lock().unwrap_or_else(|p| p.into_inner());
        let profile = HSTRING::from(PROFILE);
        let sid = unsafe {
            match CreateAppContainerProfile(
                &profile,
                &HSTRING::from("Prospero agent"),
                &HSTRING::from("Sandbox for Prospero role invocations"),
                None,
            ) {
                Ok(sid) => sid,
                Err(created) => DeriveAppContainerSidFromAppContainerName(&profile)
                    .map_err(|_| win("CreateAppContainerProfile", created))?,
            }
        };
        let sandbox = Sandbox {
            sid,
            bin_dir: bin_dir.to_owned(),
            agent_exe: bin_dir.join("prospero-agent.exe"),
        };
        std::fs::create_dir_all(bin_dir)
            .map_err(|e| format!("create {}: {e}", bin_dir.display()))?;
        let src = std::fs::read(agent_src)
            .map_err(|e| format!("read agent binary {}: {e}", agent_src.display()))?;
        if std::fs::read(&sandbox.agent_exe).ok().as_deref() != Some(src.as_slice()) {
            std::fs::write(&sandbox.agent_exe, &src).map_err(|e| {
                format!("copy agent binary to {}: {e}", sandbox.agent_exe.display())
            })?;
        }
        sandbox.grant(bin_dir, GENERIC_READ.0 | GENERIC_EXECUTE.0)?;
        Ok(sandbox)
    }

    pub fn bin_dir(&self) -> &Path {
        &self.bin_dir
    }

    /// Grant the profile read access to `path`. Used only by the tests that
    /// prove the self-test catches a leak.
    pub fn grant_read(&self, path: &Path) -> Result<(), String> {
        self.grant(path, GENERIC_READ.0)
    }

    fn grant(&self, path: &Path, access: u32) -> Result<(), String> {
        unsafe {
            let name = HSTRING::from(path.as_os_str());
            let mut dacl: *mut ACL = null_mut();
            let mut sd = PSECURITY_DESCRIPTOR::default();
            GetNamedSecurityInfoW(
                &name,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl),
                None,
                &mut sd,
            )
            .ok()
            .map_err(|e| win("GetNamedSecurityInfoW", e))?;
            let entry = EXPLICIT_ACCESS_W {
                grfAccessPermissions: access,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(self.sid.0.cast()),
                    ..Default::default()
                },
            };
            let mut new_acl: *mut ACL = null_mut();
            let set = SetEntriesInAclW(Some(&[entry]), Some(dacl), &mut new_acl).ok();
            let applied = set.and_then(|_| {
                SetNamedSecurityInfoW(
                    &name,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(new_acl),
                    None,
                )
                .ok()
            });
            if !new_acl.is_null() {
                LocalFree(Some(HLOCAL(new_acl.cast())));
            }
            LocalFree(Some(HLOCAL(sd.0)));
            applied.map_err(|e| win("grant access", e))
        }
    }

    /// Start one agent process inside the sandbox.
    pub fn spawn(&self) -> Result<AgentProcess, String> {
        unsafe { self.spawn_inner(&self.agent_exe) }
    }

    /// Copy a role handler's program (D-39) into the sandbox's folder, where
    /// the profile may read and run it, and nowhere else. Returns its path
    /// there, under `name`.
    pub fn install(&self, name: &str, src: &Path) -> Result<PathBuf, String> {
        let dest = self.bin_dir.join(format!("handler-{name}.exe"));
        let bytes =
            std::fs::read(src).map_err(|e| format!("read handler {}: {e}", src.display()))?;
        if std::fs::read(&dest).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&dest, &bytes)
                .map_err(|e| format!("copy handler to {}: {e}", dest.display()))?;
        }
        self.grant(&dest, GENERIC_READ.0 | GENERIC_EXECUTE.0)?;
        Ok(dest)
    }

    /// Start a program installed with `install` inside the sandbox, exactly
    /// as an agent process is started.
    pub fn spawn_program(&self, exe: &Path) -> Result<AgentProcess, String> {
        if exe.parent() != Some(self.bin_dir.as_path()) {
            return Err(format!(
                "{} is not installed in the sandbox folder",
                exe.display()
            ));
        }
        unsafe { self.spawn_inner(exe) }
    }

    unsafe fn spawn_inner(&self, exe: &Path) -> Result<AgentProcess, String> {
        unsafe {
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: null_mut(),
                bInheritHandle: true.into(),
            };
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (
                HANDLE::default(),
                HANDLE::default(),
                HANDLE::default(),
                HANDLE::default(),
            );
            CreatePipe(&mut in_r, &mut in_w, Some(&sa), 0).map_err(|e| win("CreatePipe", e))?;
            CreatePipe(&mut out_r, &mut out_w, Some(&sa), 0).map_err(|e| win("CreatePipe", e))?;
            // Wrap the kernel's ends at once so they are closed on every path.
            let stdin = File::from_raw_handle(in_w.0);
            let stdout = File::from_raw_handle(out_r.0);
            let child_ends = ChildEnds(in_r, out_w);
            SetHandleInformation(in_w, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                .map_err(|e| win("SetHandleInformation", e))?;
            SetHandleInformation(out_r, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
                .map_err(|e| win("SetHandleInformation", e))?;

            let caps = SECURITY_CAPABILITIES {
                AppContainerSid: self.sid,
                Capabilities: null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            };
            // Only the two pipe ends are inherited, whatever else is open.
            let inherit = [in_r, out_w];
            let mut size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 2, None, &mut size);
            let mut buf = vec![0u8; size];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 2, None, &mut size)
                .map_err(|e| win("InitializeProcThreadAttributeList", e))?;
            let _list_guard = AttributeList(list);
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                Some(&caps as *const _ as *const c_void),
                size_of::<SECURITY_CAPABILITIES>(),
                None,
                None,
            )
            .map_err(|e| win("UpdateProcThreadAttribute(security capabilities)", e))?;
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherit.as_ptr().cast()),
                size_of_val(&inherit),
                None,
                None,
            )
            .map_err(|e| win("UpdateProcThreadAttribute(handle list)", e))?;

            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = in_r;
            si.StartupInfo.hStdOutput = out_w;
            si.StartupInfo.hStdError = HANDLE::default();
            si.lpAttributeList = list;

            let mut block = String::new();
            for k in AGENT_ENV {
                let v = std::env::var(k).map_err(|_| format!("kernel environment lacks {k}"))?;
                block.push_str(&format!("{k}={v}\0"));
            }
            block.push('\0');
            let env: Vec<u16> = block.encode_utf16().collect();
            let mut cmd: Vec<u16> = format!("\"{}\"\0", exe.display()).encode_utf16().collect();
            let cwd = HSTRING::from(self.bin_dir.as_os_str());

            let job =
                CreateJobObjectW(None, PCWSTR::null()).map_err(|e| win("CreateJobObjectW", e))?;
            let job = OwnedHandle(job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| win("SetInformationJobObject", e))?;

            let mut pi = PROCESS_INFORMATION::default();
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                true,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | CREATE_SUSPENDED,
                Some(env.as_ptr().cast()),
                &cwd,
                &si.StartupInfo,
                &mut pi,
            )
            .map_err(|e| {
                // Says which file was there, for an intermittent "file not
                // found" seen in full test runs (M5 summary, risks).
                format!(
                    "{} (program {} exists: {}; folder exists: {})",
                    win("CreateProcessW in AppContainer", e),
                    exe.display(),
                    exe.exists(),
                    self.bin_dir.exists()
                )
            })?;
            let process = OwnedHandle(pi.hProcess);
            let thread = OwnedHandle(pi.hThread);
            drop(child_ends);
            // In the job before it runs a single instruction, so it can never
            // outlive the kernel.
            if let Err(e) = AssignProcessToJobObject(job.0, process.0) {
                let _ = TerminateProcess(process.0, 1);
                return Err(win("AssignProcessToJobObject", e));
            }
            ResumeThread(thread.0);
            Ok(AgentProcess {
                stdin: Some(stdin),
                stdout: BufReader::new(stdout),
                _process: process,
                _job: job,
            })
        }
    }
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct ChildEnds(HANDLE, HANDLE);
impl Drop for ChildEnds {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
            let _ = CloseHandle(self.1);
        }
    }
}

struct AttributeList(LPPROC_THREAD_ATTRIBUTE_LIST);
impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0) };
    }
}

/// A running agent process. Dropping it closes the job, which kills the process.
pub struct AgentProcess {
    stdin: Option<File>,
    stdout: BufReader<File>,
    _process: OwnedHandle,
    _job: OwnedHandle,
}

/// A handle that can end one process from another thread: the clock uses it
/// when a role invocation times out.
pub struct ProcessKiller(HANDLE);

// The handle is owned by this value alone and only used to terminate.
unsafe impl Send for ProcessKiller {}
unsafe impl Sync for ProcessKiller {}

impl ProcessKiller {
    pub fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.0, 1);
        }
    }
}

impl Drop for ProcessKiller {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The kernel's end of an agent's input. It owns the process: dropping it
/// ends the process.
pub struct AgentWriter {
    stdin: Option<File>,
    _process: OwnedHandle,
    _job: OwnedHandle,
}

// The handles are owned by this value alone.
unsafe impl Send for AgentWriter {}

/// The kernel's end of an agent's output, to be read on another thread.
pub struct AgentReader {
    stdout: BufReader<File>,
}

impl AgentWriter {
    pub fn send(&mut self, msg: &KernelToAgent) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("stdin closed"))?;
        let line = serde_json::to_string(msg).map_err(io::Error::other)?;
        writeln!(stdin, "{line}")?;
        stdin.flush()
    }

    /// End the process now: closing the job kills it.
    pub fn finish(self) {}
}

impl AgentReader {
    /// The next message, or `None` once the agent has exited or sent
    /// something that is not a valid message.
    pub fn recv(&mut self) -> Option<AgentToKernel> {
        read_message(&mut self.stdout)
    }
}

/// One message, or `None` at the end or on anything that is not a valid
/// message (including a line over `MAX_LINE_BYTES`).
fn read_message(stdout: &mut BufReader<File>) -> Option<AgentToKernel> {
    let mut line = String::new();
    let n = stdout
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line)
        .ok()?;
    if n == 0 || !line.ends_with('\n') {
        return None;
    }
    serde_json::from_str(&line).ok()
}

impl AgentProcess {
    /// End the process now: closing the job kills it.
    pub fn finish(self) {}

    /// Separate the two directions, so that the output can be read on its
    /// own thread while the dispatcher writes.
    pub fn split(self) -> (AgentWriter, AgentReader) {
        (
            AgentWriter {
                stdin: self.stdin,
                _process: self._process,
                _job: self._job,
            },
            AgentReader {
                stdout: self.stdout,
            },
        )
    }

    /// A separate handle able to end this process.
    pub fn killer(&self) -> Option<ProcessKiller> {
        unsafe {
            let me = GetCurrentProcess();
            let mut dup = HANDLE::default();
            DuplicateHandle(
                me,
                self._process.0,
                me,
                &mut dup,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
            .ok()?;
            Some(ProcessKiller(dup))
        }
    }

    pub fn send(&mut self, msg: &KernelToAgent) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("stdin closed"))?;
        let line = serde_json::to_string(msg).map_err(io::Error::other)?;
        writeln!(stdin, "{line}")?;
        stdin.flush()
    }

    /// The next message, or `None` if the agent exited or sent something that
    /// is not a valid message (including a line over `MAX_LINE_BYTES`).
    pub fn recv(&mut self) -> Option<AgentToKernel> {
        read_message(&mut self.stdout)
    }
}

/// Store a throwaway credential for the self-test to try to read.
pub fn write_canary_credential(target: &str) -> Result<(), String> {
    let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let mut blob = b"prospero-selftest-canary".to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_SESSION,
        ..Default::default()
    };
    unsafe { CredWriteW(&cred, 0).map_err(|e| win("CredWriteW", e)) }
}

pub fn delete_credential(target: &str) {
    unsafe {
        let _ = CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, None);
    }
}
