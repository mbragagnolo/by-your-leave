//! Windows agent sandbox: one AppContainer profile with no capabilities
//! (D-25). Proven by the spike in `docs/spikes/P-3-appcontainer.md`. Every
//! agent process starts on By Your Leave's private desktop, in a job with the UI
//! limits, so that its windows never reach the user's screen and it cannot
//! read the clipboard (D-44). Windows still lets any AppContainer open the
//! user's desktop; the self-test reports that as a known limit.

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
use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS};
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
    sid: OwnedSid,
    bin_dir: PathBuf,
    agent_exe: PathBuf,
}

impl Sandbox {
    /// Create (or reuse) the profile, copy the agent binary into `bin_dir`, and
    /// grant the profile read and execute there and nowhere else.
    pub fn prepare(agent_src: &Path, bin_dir: &Path) -> Result<Self, String> {
        let sid = create_profile(
            PROFILE,
            "By Your Leave agent",
            "Sandbox for By Your Leave role invocations",
        )?;
        let sandbox = Sandbox {
            sid,
            bin_dir: bin_dir.to_owned(),
            agent_exe: bin_dir.join("byleave-agent.exe"),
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
        grant(
            bin_dir,
            sandbox.sid.psid(),
            GENERIC_READ.0 | GENERIC_EXECUTE.0,
        )?;
        Ok(sandbox)
    }

    pub fn bin_dir(&self) -> &Path {
        &self.bin_dir
    }

    /// Grant the profile read access to `path`. Used only by the tests that
    /// prove the self-test catches a leak.
    pub fn grant_read(&self, path: &Path) -> Result<(), String> {
        grant(path, self.sid.psid(), GENERIC_READ.0)
    }

    /// Start one agent process inside the sandbox.
    pub fn spawn(&self) -> Result<AgentProcess, String> {
        self.spawn_inner(&self.agent_exe)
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
        grant(&dest, self.sid.psid(), GENERIC_READ.0 | GENERIC_EXECUTE.0)?;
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
        self.spawn_inner(exe)
    }

    fn spawn_inner(&self, exe: &Path) -> Result<AgentProcess, String> {
        let mut env = Vec::new();
        for k in AGENT_ENV {
            let v = std::env::var(k).map_err(|_| format!("kernel environment lacks {k}"))?;
            env.push((k.to_owned(), v));
        }
        launch(&Launch {
            package: self.sid.psid(),
            exe,
            args: &[],
            cwd: &self.bin_dir,
            env: &env,
        })
    }
}

/// A SID in memory of its own.
struct OwnedSid(Vec<u8>);

impl OwnedSid {
    fn psid(&self) -> PSID {
        PSID(self.0.as_ptr() as *mut c_void)
    }

    /// Copy a SID Windows allocated.
    unsafe fn copy(sid: PSID) -> Result<Self, String> {
        unsafe {
            let len = GetLengthSid(sid);
            let mut buf = vec![0u8; len as usize];
            CopySid(len, PSID(buf.as_mut_ptr().cast()), sid).map_err(|e| win("CopySid", e))?;
            Ok(Self(buf))
        }
    }
}

/// Create the AppContainer profile `name`, or find it if it exists.
fn create_profile(name: &str, display: &str, description: &str) -> Result<OwnedSid, String> {
    // Creating a profile is not safe to race: serialize it in this process,
    // and treat any failure as "another process got there first" when the
    // profile can then be found.
    static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = CREATE.lock().unwrap_or_else(|p| p.into_inner());
    let profile = HSTRING::from(name);
    unsafe {
        let sid = match CreateAppContainerProfile(
            &profile,
            &HSTRING::from(display),
            &HSTRING::from(description),
            None,
        ) {
            Ok(sid) => sid,
            Err(created) => DeriveAppContainerSidFromAppContainerName(&profile)
                .map_err(|_| win("CreateAppContainerProfile", created))?,
        };
        let owned = OwnedSid::copy(sid);
        FreeSid(sid);
        owned
    }
}

/// The SID of an AppContainer profile, which need not exist.
fn profile_sid(name: &str) -> Result<OwnedSid, String> {
    unsafe {
        let sid = DeriveAppContainerSidFromAppContainerName(&HSTRING::from(name))
            .map_err(|e| win("DeriveAppContainerSidFromAppContainerName", e))?;
        let owned = OwnedSid::copy(sid);
        FreeSid(sid);
        owned
    }
}

const READ_CONTROL_BIT: u32 = 0x0002_0000;
const WRITE_DAC_BIT: u32 = 0x0004_0000;
/// Add an inheritable allow entry for `sid` to `path`'s access list.
fn grant(path: &Path, sid: PSID, access: u32) -> Result<(), String> {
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
                ptstrName: PWSTR(sid.0.cast()),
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

/// By Your Leave's private desktop on the interactive window station, made once
/// per process and open while it lives. Agent processes start on it, so any
/// window they open stays off the user's screen.
fn private_desktop() -> Result<&'static str, String> {
    static DESKTOP: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    DESKTOP
        .get_or_init(|| unsafe {
            let name = format!("byleave-{}", std::process::id());
            // Every desktop right but none over its permissions and owner.
            const DESKTOP_ALL: u32 = 0x01FF;
            let desk = CreateDesktopW(
                &HSTRING::from(name.as_str()),
                PCWSTR::null(),
                None,
                DESKTOP_CONTROL_FLAGS(0),
                DESKTOP_ALL | READ_CONTROL_BIT | WRITE_DAC_BIT,
                None,
            )
            .map_err(|e| win("CreateDesktopW", e))?;
            let sid = profile_sid(PROFILE)?;
            set_object_access(
                HANDLE(desk.0),
                sid.psid(),
                DESKTOP_ALL | READ_CONTROL_BIT,
                GRANT_ACCESS,
            )?;
            // The handle stays open for the life of the process, which keeps
            // the desktop.
            Ok(format!(r"winsta0\{name}"))
        })
        .as_deref()
        .map_err(Clone::clone)
}

/// Set an entry for `sid` in a window object's access list.
unsafe fn set_object_access(
    handle: HANDLE,
    sid: PSID,
    access: u32,
    mode: ACCESS_MODE,
) -> Result<(), String> {
    unsafe {
        let mut dacl: *mut ACL = null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        GetSecurityInfo(
            handle,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
        .ok()
        .map_err(|e| win("GetSecurityInfo(desktop)", e))?;
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: mode,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: PWSTR(sid.0.cast()),
                ..Default::default()
            },
        };
        let mut new_acl: *mut ACL = null_mut();
        let set = SetEntriesInAclW(Some(&[entry]), Some(dacl), &mut new_acl).ok();
        let applied = set.and_then(|_| {
            SetSecurityInfo(
                handle,
                SE_WINDOW_OBJECT,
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
        applied.map_err(|e| win("SetSecurityInfo(desktop)", e))
    }
}

/// One argument on a Windows command line, quoted as programs parse it.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n('\\', slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// What one sandboxed process is started as.
struct Launch<'a> {
    package: PSID,
    exe: &'a Path,
    args: &'a [String],
    cwd: &'a Path,
    env: &'a [(String, String)],
}

/// Start one process in an AppContainer, on the private desktop, in a job
/// with the UI limits that ends it when the kernel lets go. It inherits its
/// two pipe ends and nothing else.
fn launch(l: &Launch) -> Result<AgentProcess, String> {
    let desktop = private_desktop()?;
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
            AppContainerSid: l.package,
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

        let mut desktop_w: Vec<u16> = desktop.encode_utf16().chain([0]).collect();
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = in_r;
        si.StartupInfo.hStdOutput = out_w;
        si.StartupInfo.hStdError = HANDLE::default();
        si.StartupInfo.lpDesktop = PWSTR(desktop_w.as_mut_ptr());
        si.lpAttributeList = list;

        let mut block = String::new();
        for (k, v) in l.env {
            block.push_str(&format!("{k}={v}\0"));
        }
        block.push('\0');
        let env: Vec<u16> = block.encode_utf16().collect();
        let mut line = format!("\"{}\"", l.exe.display());
        for a in l.args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        line.push('\0');
        let mut cmd: Vec<u16> = line.encode_utf16().collect();
        let cwd = HSTRING::from(l.cwd.as_os_str());

        let job = CreateJobObjectW(None, PCWSTR::null()).map_err(|e| win("CreateJobObjectW", e))?;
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
        // No handle to another job's windows, no clipboard, no global atoms,
        // no system settings, no switching or making desktops (D-44).
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_DESKTOP,
        };
        SetInformationJobObject(
            job.0,
            JobObjectBasicUIRestrictions,
            &ui as *const _ as *const c_void,
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        )
        .map_err(|e| win("SetInformationJobObject(UI limits)", e))?;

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
                l.exe.display(),
                l.exe.exists(),
                l.cwd.exists()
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
    let mut blob = b"byleave-selftest-canary".to_vec();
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
