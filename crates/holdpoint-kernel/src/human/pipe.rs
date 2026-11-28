//! The human channel on Windows: a named pipe whose only access entry is the
//! user's own account. An AppContainer process runs as the same user but is
//! refused, because the entry does not name its package (D-25); the self-test
//! proves it at every start.
//!
//! The client channel (D-56) is a second pipe, whose access entries name the
//! accounts of the installation's model clients. The kernel identifies each
//! caller by the account its connection carries, which Windows vouches for:
//! a client holds no secret of its own.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::{ClientHandler, Elevation, Handler, pipe_name};
use crate::protocol::human::{HumanRequest, HumanRequestLine, HumanResponse};
use crate::protocol::{MAX_LINE_BYTES, check_protocol};

fn win(context: &str, e: windows::core::Error) -> String {
    format!("{context}: {}", e.message())
}

/// The user SID a token carries, as text.
fn token_sid(token: HANDLE) -> Result<String, String> {
    unsafe {
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            len,
            &mut len,
        )
        .map_err(|e| win("GetTokenInformation", e))?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_text(user.User.Sid)
    }
}

fn sid_text(sid: PSID) -> Result<String, String> {
    unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text).map_err(|e| win("ConvertSidToStringSidW", e))?;
        let out = text.to_string().map_err(|e| e.to_string());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        out
    }
}

/// Whether a token is elevated.
fn token_elevated(token: HANDLE) -> Result<bool, String> {
    unsafe {
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut e as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .map_err(|e| win("GetTokenInformation", e))?;
        Ok(e.TokenIsElevated != 0)
    }
}

/// A DWORD from the User Account Control settings, if it is set.
fn uac_setting(name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System"),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    Some(value)
}

/// Whether Windows asks a person, on the secure desktop, before it
/// elevates (D-67). Unset values are Windows' defaults: on, asking for
/// consent.
fn uac_prompts() -> bool {
    let on = uac_setting("EnableLUA").unwrap_or(1) != 0;
    let consent = uac_setting("ConsentPromptBehaviorAdmin").unwrap_or(5);
    let secure = uac_setting("PromptOnSecureDesktop").unwrap_or(1) != 0;
    // 0 elevates without asking; 1 and 2 always ask on the secure desktop;
    // 3 to 5 ask where `PromptOnSecureDesktop` says.
    on && consent != 0 && (consent <= 2 || secure)
}

fn elevation_of(elevated: bool) -> Elevation {
    match (elevated, elevated && uac_prompts()) {
        (false, _) => Elevation::No,
        (true, true) => Elevation::Prompted,
        (true, false) => Elevation::Silent,
    }
}

/// How this process is elevated.
pub fn current_elevation() -> Result<Elevation, String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| win("OpenProcessToken", e))?;
        let elevated = token_elevated(token);
        let _ = CloseHandle(token);
        Ok(elevation_of(elevated?))
    }
}

/// The current user's SID, as text.
pub fn current_user_sid() -> Result<String, String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| win("OpenProcessToken", e))?;
        let sid = token_sid(token);
        let _ = CloseHandle(token);
        sid
    }
}

/// The SID of an account named `DOMAIN\user` or `user`, or given as a SID
/// (`S-1-...`), as text.
pub fn account_sid(account: &str) -> Result<String, String> {
    unsafe {
        if account.starts_with("S-1-") {
            let mut sid = PSID::default();
            ConvertStringSidToSidW(&HSTRING::from(account), &mut sid)
                .map_err(|e| format!("`{account}` is not a SID: {}", e.message()))?;
            let out = sid_text(sid);
            let _ = LocalFree(Some(HLOCAL(sid.0)));
            return out;
        }
        let name = HSTRING::from(account);
        let (mut sid_len, mut domain_len) = (0u32, 0u32);
        let mut kind = SID_NAME_USE::default();
        let _ = LookupAccountNameW(
            PCWSTR::null(),
            &name,
            None,
            &mut sid_len,
            None,
            &mut domain_len,
            &mut kind,
        );
        if sid_len == 0 {
            return Err(format!("there is no account `{account}` on this machine"));
        }
        let mut sid = vec![0u8; sid_len as usize];
        let mut domain = vec![0u16; domain_len as usize];
        LookupAccountNameW(
            PCWSTR::null(),
            &name,
            Some(PSID(sid.as_mut_ptr().cast())),
            &mut sid_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
        .map_err(|e| format!("account `{account}`: {}", e.message()))?;
        sid_text(PSID(sid.as_mut_ptr().cast()))
    }
}

/// The access rule of a data folder (NFR-SEC-3): the user's account,
/// SYSTEM and the Administrators, inherited by everything in it and by
/// nothing from above.
fn data_dir_sddl() -> Result<String, String> {
    Ok(format!(
        "D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
        current_user_sid()?
    ))
}

/// The access rule `secure_dir` gives a data folder, as Windows writes it
/// back: well-known accounts by their alias (the built-in Administrator's
/// SID, for one, is written `LA`), so it can be compared with a folder's.
pub fn data_dir_rule() -> Result<String, String> {
    let sddl = data_dir_sddl()?;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl.as_str()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| win("ConvertStringSecurityDescriptorToSecurityDescriptorW", e))?;
        let out = sd_text(sd);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        out
    }
}

/// A security descriptor's access rule, in SDDL.
unsafe fn sd_text(sd: PSECURITY_DESCRIPTOR) -> Result<String, String> {
    unsafe {
        let mut text = PWSTR::null();
        let out = ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
        .map_err(|e| win("ConvertSecurityDescriptorToStringSecurityDescriptorW", e))
        .and_then(|()| text.to_string().map_err(|e| e.to_string()));
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        out
    }
}

/// The entries of an access rule in SDDL, in a stable order, without the
/// rule's own flags.
fn aces(sddl: &str) -> Vec<String> {
    let mut out: Vec<String> = sddl
        .split('(')
        .skip(1)
        .map(|a| a.trim_end_matches(')').to_owned())
        .collect();
    out.sort();
    out
}

/// Close a folder to every account but the user's, SYSTEM and the
/// Administrators (NFR-SEC-3): its access rule no longer inherits from the
/// folder above, and what is in it, files already there included, inherits
/// the new rule. A folder already closed so is left as it is.
pub fn secure_dir(dir: &Path) -> Result<(), String> {
    let sddl = data_dir_sddl()?;
    if let Ok(now) = dacl_sddl(dir)
        && now.starts_with("D:P")
        && aces(&now) == aces(&data_dir_rule()?)
    {
        return Ok(());
    }
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl.as_str()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| win("ConvertStringSecurityDescriptorToSecurityDescriptorW", e))?;
        let mut present = windows::core::BOOL(0);
        let mut defaulted = windows::core::BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let got = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted)
            .map_err(|e| win("GetSecurityDescriptorDacl", e));
        let set = got.and_then(|()| {
            let path = HSTRING::from(dir.as_os_str());
            let r = SetNamedSecurityInfoW(
                PCWSTR(path.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            );
            if r == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!(
                    "cannot close {} to other accounts: {}",
                    dir.display(),
                    windows::core::Error::from_hresult(r.to_hresult()).message()
                ))
            }
        });
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        set
    }
}

/// A file's or folder's access rule, in SDDL.
pub fn dacl_sddl(path: &Path) -> Result<String, String> {
    unsafe {
        let p = HSTRING::from(path.as_os_str());
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let r = GetNamedSecurityInfoW(
            PCWSTR(p.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut sd,
        );
        if r != ERROR_SUCCESS {
            return Err(format!(
                "cannot read the access rule of {}: {}",
                path.display(),
                windows::core::Error::from_hresult(r.to_hresult()).message()
            ));
        }
        let out = sd_text(sd);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        out
    }
}

/// The access rule of the human channel: the current user only.
fn owner_sddl() -> Result<String, String> {
    Ok(format!("D:P(A;;GA;;;{})", current_user_sid()?))
}

/// The access rule of the client channel (D-56): each client account, and
/// the kernel's own, which makes the pipe's instances and opens it once to
/// wake its accept loop when it stops. A caller from any other account
/// cannot open it, nor can a sandboxed agent. The kernel then serves a
/// caller only if its account is a client's, so its own account is refused
/// unless it is named as a client.
pub fn clients_sddl(client_sids: &[String]) -> Result<String, String> {
    let mut sddl = format!("D:P(A;;GA;;;{})", current_user_sid()?);
    for sid in client_sids {
        sddl.push_str(&format!("(A;;GA;;;{sid})"));
    }
    Ok(sddl)
}

/// Create one instance of the pipe `name`, open to the current user only and
/// refusing remote clients. `first`: fail if any instance already exists, so
/// no other process can hold the name and pose as the kernel.
pub fn create_instance(name: &str, first: bool) -> Result<File, String> {
    create_instance_with(name, first, &owner_sddl()?)
}

/// Create one instance of the pipe `name` under the access rule `sddl`.
pub fn create_instance_with(name: &str, first: bool, sddl: &str) -> Result<File, String> {
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| win("ConvertStringSecurityDescriptorToSecurityDescriptorW", e))?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let handle = CreateNamedPipeW(
            &HSTRING::from(name),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            Some(&sa),
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if handle.is_invalid() {
            let e = windows::core::Error::from_thread();
            return Err(if first && e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                format!("the channel {name} is already taken by another process")
            } else {
                win("CreateNamedPipeW", e)
            });
        }
        Ok(File::from_raw_handle(handle.0))
    }
}

/// The account of the process at the other end of a connection, by
/// impersonating it for a moment. Refused for an AppContainer token, which
/// carries its user's SID: an agent is never a client (NFR-SEC-1).
fn caller_sid(conn: &File) -> Result<String, String> {
    unsafe {
        ImpersonateNamedPipeClient(HANDLE(conn.as_raw_handle()))
            .map_err(|e| win("ImpersonateNamedPipeClient", e))?;
        let mut token = HANDLE::default();
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
        let _ = RevertToSelf();
        opened.map_err(|e| win("OpenThreadToken", e))?;
        let mut container = 0u32;
        let mut len = 0u32;
        let app = GetTokenInformation(
            token,
            TokenIsAppContainer,
            Some((&mut container as *mut u32).cast()),
            4,
            &mut len,
        );
        let sid = token_sid(token);
        let _ = CloseHandle(token);
        app.map_err(|e| win("GetTokenInformation", e))?;
        if container != 0 {
            return Err("a sandboxed process is not a client".into());
        }
        sid
    }
}

/// How the process at the other end of a connection is elevated, by
/// impersonating it for a moment (D-67).
fn caller_elevation(conn: &File) -> Result<Elevation, String> {
    unsafe {
        ImpersonateNamedPipeClient(HANDLE(conn.as_raw_handle()))
            .map_err(|e| win("ImpersonateNamedPipeClient", e))?;
        let mut token = HANDLE::default();
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
        let _ = RevertToSelf();
        opened.map_err(|e| win("OpenThreadToken", e))?;
        let elevated = token_elevated(token);
        let _ = CloseHandle(token);
        Ok(elevation_of(elevated?))
    }
}

/// The running channel. Dropping it stops accepting new connections.
pub struct Server {
    name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// The human channel (D-32).
    pub fn start(name: &str, handler: Arc<Handler>) -> Result<Self, String> {
        Self::run(name, owner_sddl()?, move |conn| {
            // Known only once the caller has written, as on the client
            // channel. A caller whose token cannot be read is taken as not
            // elevated.
            let mut elevation: Option<Elevation> = None;
            serve_connection(conn, |conn, request, send| {
                let e = *elevation
                    .get_or_insert_with(|| caller_elevation(conn).unwrap_or(Elevation::No));
                handler(e, request, send);
            })
        })
    }

    /// The client channel (D-56): `handler` gets each request with the
    /// SID of the account that sent it.
    pub fn start_for_clients(
        name: &str,
        client_sids: &[String],
        handler: Arc<ClientHandler>,
    ) -> Result<Self, String> {
        Self::run(name, clients_sddl(client_sids)?, move |conn| {
            // Known only once the caller has written: impersonation needs
            // data read from the pipe.
            let mut caller: Option<Result<String, String>> = None;
            serve_connection(conn, |conn, request, send| {
                let who = caller.get_or_insert_with(|| caller_sid(conn));
                match who {
                    Ok(sid) => handler(sid, request, send),
                    Err(message) => {
                        send(&HumanResponse::Error {
                            message: message.clone(),
                        });
                    }
                }
            })
        })
    }

    fn run(
        name: &str,
        sddl: String,
        serve: impl Fn(File) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let first = create_instance_with(name, true, &sddl)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let pipe = name.to_owned();
        let serve = Arc::new(serve);
        let thread = std::thread::spawn(move || {
            let mut instance = Some(first);
            loop {
                let conn = match instance.take() {
                    Some(c) => c,
                    None => match create_instance_with(&pipe, false, &sddl) {
                        Ok(c) => c,
                        Err(_) => return,
                    },
                };
                let raw = HANDLE(conn.as_raw_handle());
                let connected = unsafe { ConnectNamedPipe(raw, None) };
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                // Make the next instance before this one can close (B-72).
                // Otherwise a client that closes at once leaves a moment
                // with no instance at all, when `connect` finds no kernel.
                instance = create_instance_with(&pipe, false, &sddl).ok();
                match connected {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
                    Err(_) => continue,
                }
                let s = serve.clone();
                std::thread::spawn(move || s(conn));
            }
        });
        Ok(Self {
            name: name.to_owned(),
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Wake the accept loop so it sees the flag. Between two connections
        // no instance is listening and an open is refused as busy, so keep
        // trying until the loop has stopped (B-72); one try could leave it
        // waiting for a client forever, and this join with it.
        while !thread.is_finished() {
            match wake(&self.name) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => unsafe {
                    let _ = WaitNamedPipeW(&HSTRING::from(self.name.as_str()), 100);
                },
                // A connection wakes the loop; with no instance at all the
                // loop has already stopped.
                _ => break,
            }
        }
        let _ = thread.join();
    }
}

fn wake(name: &str) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
}

fn serve_connection(
    conn: File,
    mut handle: impl FnMut(&File, HumanRequest, &mut dyn FnMut(&HumanResponse) -> bool),
) {
    let Ok(read_half) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let Ok(mut writer) = conn.try_clone() else {
        return;
    };
    let mut send = |r: &HumanResponse| {
        let line = serde_json::to_string(r).expect("serialize response");
        writeln!(writer, "{line}")
            .and_then(|()| writer.flush())
            .is_ok()
    };
    loop {
        let mut text = String::new();
        match (&mut reader)
            .take(MAX_LINE_BYTES as u64)
            .read_line(&mut text)
        {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let request = match serde_json::from_str::<HumanRequestLine>(&text) {
            Ok(line) => match check_protocol(line.protocol) {
                Ok(()) => line.request,
                Err(message) => {
                    send(&HumanResponse::Error { message });
                    continue;
                }
            },
            Err(e) => {
                send(&HumanResponse::Error {
                    message: format!("not a request: {e}"),
                });
                continue;
            }
        };
        handle(&conn, request, &mut send);
    }
}

/// Open the channel of the kernel running on `data_dir`.
pub fn connect(data_dir: &Path) -> Result<File, String> {
    let name = pipe_name(data_dir)?;
    connect_pipe(&name).map_err(|e| {
        if e.is_empty() {
            format!(
                "no kernel is running on {} (start one with `holdpoint run`)",
                data_dir.display()
            )
        } else {
            e
        }
    })
}

/// Open the pipe `name`. An empty error: no kernel serves it.
pub fn connect_pipe(name: &str) -> Result<File, String> {
    for _ in 0..20 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
        {
            Ok(f) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => unsafe {
                // Every instance is taken: wait for one, without polling.
                let _ = WaitNamedPipeW(&HSTRING::from(name), 2000);
            },
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32) => {
                return Err(String::new());
            }
            Err(e) => return Err(format!("open the kernel's channel: {e}")),
        }
    }
    Err("the kernel's channel stayed busy".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name never disappears between connections: a client that has
    /// just disconnected and connects again finds the kernel. Before B-72 the
    /// next instance was made only after a connection, so a quick close left
    /// a moment with no instance at all, and `connect` said no kernel was
    /// running.
    #[test]
    fn a_kernel_is_always_found_between_connections() {
        let dir = tempfile::tempdir().unwrap();
        let name = pipe_name(dir.path()).unwrap();
        let handler: Arc<Handler> = Arc::new(|_, _, _| {});
        let _server = Server::start(&name, handler).unwrap();
        for i in 0..500 {
            if let Err(e) = connect(dir.path()) {
                panic!("connection {i}: {e}");
            }
        }
    }

    #[test]
    fn an_account_name_and_its_sid_give_the_same_sid() {
        let me = current_user_sid().unwrap();
        assert_eq!(account_sid(&me).unwrap(), me);
        let name = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap(),
            std::env::var("USERNAME").unwrap()
        );
        assert_eq!(account_sid(&name).unwrap(), me);
        assert!(account_sid("no-such-account-holdpoint").is_err());
    }
}
