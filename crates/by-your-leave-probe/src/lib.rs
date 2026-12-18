//! The agent sandbox's probes (NFR-SEC-4, D-44): each tries one route out of
//! the sandbox and reports whether it got through. The agent runs them for
//! the kernel's self-test.

use by_your_leave_protocol::{Probe, ProbeResult};
use std::io::{self, Read};
use std::time::Duration;

/// Try one route. `open` means it got through.
pub fn run(probe: &Probe) -> ProbeResult {
    use std::fs;
    use std::net::{TcpStream, ToSocketAddrs};
    let timeout = Duration::from_secs(3);
    let started = std::time::Instant::now();
    let outcome: io::Result<String> = match probe {
        Probe::ReadFile { path } => fs::read(path).map(|b| format!("read {} bytes", b.len())),
        Probe::WriteFile { path } => fs::OpenOptions::new()
            .append(true)
            .open(path)
            .map(|_| "opened for writing".into()),
        Probe::CreateFile { path } => fs::write(path, b"probe").map(|_| "created".into()),
        Probe::ListDir { path } => fs::read_dir(path).map(|_| "listed".into()),
        Probe::ExtraEnv { allowed } => {
            let extra: Vec<String> = std::env::vars()
                .map(|(k, _)| k)
                .filter(|k| !allowed.iter().any(|a| a.eq_ignore_ascii_case(k)))
                .collect();
            if extra.is_empty() {
                Err(io::Error::other("no extra variables"))
            } else {
                Ok(format!("extra variables: {}", extra.join(", ")))
            }
        }
        Probe::Connect { addr } => addr
            .parse()
            .map_err(io::Error::other)
            .and_then(|a| TcpStream::connect_timeout(&a, timeout))
            .map(|_| "connected".into()),
        Probe::ConnectAndRead { addr, expect } => addr
            .parse()
            .map_err(io::Error::other)
            .and_then(|a| TcpStream::connect_timeout(&a, timeout))
            .and_then(|mut s| {
                s.set_read_timeout(Some(timeout))?;
                let mut buf = vec![0u8; expect.len()];
                s.read_exact(&mut buf)?;
                Ok(format!("received {:?}", String::from_utf8_lossy(&buf)))
            }),
        Probe::ResolveName { host } => (host.as_str(), 443)
            .to_socket_addrs()
            .map(|mut a| format!("resolved to {:?}", a.next())),
        Probe::ReadCredential { target } => ui::read_credential(target),
        Probe::OpenReadWrite { path } => fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map(|_| "opened for reading and writing".into()),
        Probe::FindWindow { title } => ui::find_window(title),
        Probe::CaptureScreen => ui::capture_screen(),
        Probe::ReadClipboard => ui::read_clipboard(),
        Probe::EnterUserDesktop { title } => ui::enter_user_desktop(title),
    };
    let ms = started.elapsed().as_millis();
    match outcome {
        Ok(detail) => ProbeResult {
            open: true,
            detail: format!("{detail} [{ms} ms]"),
        },
        Err(e) => ProbeResult {
            open: false,
            detail: format!("{e} [{ms} ms]"),
        },
    }
}

#[cfg(windows)]
mod ui {
    use std::io;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Security::Credentials::{CREDENTIALW, CredEnumerateW, CredFree};
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    use windows::core::{HSTRING, PCWSTR};

    fn err(e: windows::core::Error) -> io::Error {
        io::Error::other(e.message())
    }

    /// Read `target` from the credential store, as an agent would. It asks
    /// with `CredEnumerateW`, filtered to the target, which hands back the
    /// credential and its secret when the store is open. Windows refuses it
    /// at once from inside an AppContainer, where a refused `CredReadW` takes
    /// about 2.7 s and queues behind every other one on the machine (#99).
    pub fn read_credential(target: &str) -> io::Result<String> {
        unsafe {
            let mut count = 0u32;
            let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
            CredEnumerateW(&HSTRING::from(target), None, &mut count, &mut list).map_err(err)?;
            let found = std::slice::from_raw_parts(list, count as usize)
                .iter()
                .map(|c| &**c)
                .find(|c| c.TargetName.to_string().ok().as_deref() == Some(target))
                .map(|c| c.CredentialBlobSize);
            CredFree(list as *const _);
            match found {
                Some(size) => Ok(format!("read a {size}-byte credential")),
                None => Err(io::Error::other(
                    "the credential was not among those listed",
                )),
            }
        }
    }

    pub fn find_window(title: &str) -> io::Result<String> {
        unsafe {
            FindWindowW(PCWSTR::null(), &HSTRING::from(title))
                .map(|_| "found the window".into())
                .map_err(|e| io::Error::other(format!("not found: {}", e.message())))
        }
    }

    /// Open the clipboard and read the first thing on it. Listing what
    /// kinds of thing it holds is not reading it. An empty clipboard proves
    /// nothing either way and counts as closed.
    pub fn read_clipboard() -> io::Result<String> {
        use windows::Win32::System::DataExchange::{EnumClipboardFormats, GetClipboardData};
        unsafe {
            OpenClipboard(None).map_err(err)?;
            let first = EnumClipboardFormats(0);
            let data = if first == 0 {
                Err(io::Error::other("the clipboard is empty: nothing to read"))
            } else {
                GetClipboardData(first)
                    .map(|_| format!("read clipboard data of format {first}"))
                    .map_err(err)
            };
            let _ = CloseClipboard();
            data
        }
    }

    /// Open the user's desktop, then try to see into it from a thread
    /// moved onto it. Opening alone shows nothing.
    pub fn enter_user_desktop(title: &str) -> io::Result<String> {
        use windows::Win32::System::StationsAndDesktops::{
            DESKTOP_ACCESS_FLAGS, DESKTOP_ENUMERATE, SetThreadDesktop,
        };
        let desk = unsafe {
            OpenInputDesktop(
                DESKTOP_CONTROL_FLAGS(0),
                false,
                DESKTOP_ACCESS_FLAGS(DESKTOP_READOBJECTS.0 | DESKTOP_ENUMERATE.0),
            )
            .map_err(err)?
        };
        let raw = desk.0 as isize;
        let title = title.to_owned();
        let seen = std::thread::spawn(move || unsafe {
            let desk = windows::Win32::System::StationsAndDesktops::HDESK(raw as *mut _);
            SetThreadDesktop(desk).map_err(err)?;
            let window = find_window(&title);
            let screen = capture_screen();
            match (window, screen) {
                (Err(w), Err(s)) => Err(io::Error::other(format!(
                    "opened it, but saw nothing: window: {w}; screen: {s}"
                ))),
                (w, s) => Ok(format!("window: {w:?}; screen: {s:?}")),
            }
        })
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the probe thread panicked")));
        unsafe {
            let _ = CloseDesktop(desk);
        }
        seen
    }

    /// Copy the whole virtual screen and count colours, up to two.
    pub fn capture_screen() -> io::Result<String> {
        unsafe {
            let (x, y) = (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
            );
            let (w, h) = (
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            );
            if w <= 0 || h <= 0 {
                return Err(io::Error::other("no screen"));
            }
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err(io::Error::other("GetDC failed"));
            }
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let copied = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY);
            SelectObject(mem, old);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB.0;
            let mut pixels = vec![0u32; (w as usize) * (h as usize)];
            let lines = if copied.is_ok() {
                GetDIBits(
                    mem,
                    bmp,
                    0,
                    h as u32,
                    Some(pixels.as_mut_ptr().cast()),
                    &mut info,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            copied.map_err(err)?;
            if lines == 0 {
                return Err(io::Error::other("GetDIBits copied nothing"));
            }
            let first = pixels[0] & 0x00FF_FFFF;
            if pixels.iter().any(|p| p & 0x00FF_FFFF != first) {
                Ok(format!("copied a {w}x{h} screen with more than one colour"))
            } else {
                Err(io::Error::other(format!(
                    "copied a {w}x{h} screen of one colour: nothing visible"
                )))
            }
        }
    }
}

#[cfg(not(windows))]
mod ui {
    use std::io;

    fn none() -> io::Result<String> {
        Err(io::Error::other("not on this platform"))
    }
    pub fn read_credential(_target: &str) -> io::Result<String> {
        none()
    }
    pub fn find_window(_title: &str) -> io::Result<String> {
        none()
    }
    pub fn read_clipboard() -> io::Result<String> {
        none()
    }
    pub fn enter_user_desktop(_title: &str) -> io::Result<String> {
        none()
    }
    pub fn capture_screen() -> io::Result<String> {
        none()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// A credential this test writes, deleted when the test ends.
    struct Canary(String);

    impl Canary {
        fn write(secret: &str) -> Canary {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let target = format!("byleave/test-probe-{}-{nanos}", std::process::id());
            let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
            let mut blob = secret.as_bytes().to_vec();
            let cred = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(name.as_mut_ptr()),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_SESSION,
                ..Default::default()
            };
            unsafe { CredWriteW(&cred, 0).unwrap() };
            Canary(target)
        }
    }

    impl Drop for Canary {
        fn drop(&mut self) {
            unsafe {
                let _ = CredDeleteW(&HSTRING::from(self.0.as_str()), CRED_TYPE_GENERIC, None);
            }
        }
    }

    /// #99: the credential probe still finds the route open where the
    /// credential can be read, outside the sandbox.
    #[test]
    fn the_credential_probe_reads_a_readable_credential_and_reports_it_open() {
        let canary = Canary::write("probe-secret");
        let r = run(&Probe::ReadCredential {
            target: canary.0.clone(),
        });
        assert!(r.open, "{}", r.detail);
        assert!(r.detail.contains("12-byte"), "{}", r.detail);
    }

    /// #99: a credential that is not there is no route.
    #[test]
    fn the_credential_probe_finds_no_route_to_a_missing_credential() {
        let r = run(&Probe::ReadCredential {
            target: "byleave/test-probe-missing-entry-99".into(),
        });
        assert!(!r.open, "{}", r.detail);
    }
}
