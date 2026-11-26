//! The human channel on Windows: a named pipe whose only access entry is the
//! user's own account. An AppContainer process runs as the same user but is
//! refused, because the entry does not name its package (D-25); the self-test
//! proves it at every start.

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
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

use super::{Handler, pipe_name};
use crate::protocol::human::{HumanRequestLine, HumanResponse};
use crate::protocol::{MAX_LINE_BYTES, check_protocol};

fn win(context: &str, e: windows::core::Error) -> String {
    format!("{context}: {}", e.message())
}

/// The current user's SID, as text.
fn user_sid() -> Result<String, String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| win("OpenProcessToken", e))?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let got = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            len,
            &mut len,
        );
        let _ = CloseHandle(token);
        got.map_err(|e| win("GetTokenInformation", e))?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text)
            .map_err(|e| win("ConvertSidToStringSidW", e))?;
        let sid = text.to_string().map_err(|e| e.to_string());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

/// Create one instance of the pipe `name`, open to the current user only and
/// refusing remote clients. `first`: fail if any instance already exists, so
/// no other process can hold the name and pose as the kernel.
pub fn create_instance(name: &str, first: bool) -> Result<File, String> {
    let sddl = format!("D:P(A;;GA;;;{})", user_sid()?);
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

/// The running channel. Dropping it stops accepting new connections.
pub struct Server {
    name: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(name: &str, handler: Arc<Handler>) -> Result<Self, String> {
        let first = create_instance(name, true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let pipe = name.to_owned();
        let thread = std::thread::spawn(move || {
            let mut instance = Some(first);
            loop {
                let conn = match instance.take() {
                    Some(c) => c,
                    None => match create_instance(&pipe, false) {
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
                instance = create_instance(&pipe, false).ok();
                match connected {
                    Ok(()) => {}
                    Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {}
                    Err(_) => continue,
                }
                let h = handler.clone();
                std::thread::spawn(move || serve_connection(conn, &h));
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
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.name)
            {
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

fn serve_connection(conn: File, handler: &Arc<Handler>) {
    let Ok(read_half) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let mut writer = conn;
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
        handler(request, &mut send);
    }
}

/// Open the channel of the kernel running on `data_dir`.
pub fn connect(data_dir: &Path) -> Result<File, String> {
    let name = pipe_name(data_dir)?;
    for _ in 0..20 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
        {
            Ok(f) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => unsafe {
                // Every instance is taken: wait for one, without polling.
                let _ = WaitNamedPipeW(&HSTRING::from(name.as_str()), 2000);
            },
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32) => {
                return Err(format!(
                    "no kernel is running on {} (start one with `prospero run`)",
                    data_dir.display()
                ));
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
        let handler: Arc<Handler> = Arc::new(|_, _| {});
        let _server = Server::start(&name, handler).unwrap();
        for i in 0..500 {
            if let Err(e) = connect(dir.path()) {
                panic!("connection {i}: {e}");
            }
        }
    }
}
