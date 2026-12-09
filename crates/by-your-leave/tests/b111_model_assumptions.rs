//! B-111: the OS behaviors the TLA+ models in `models/` take as given, each
//! pinned on the real OS. `models/models.toml` names these tests; the model
//! check fails if one disappears.
//!
//! Here, not in `src/`, because bounding a wait needs `recv_timeout`, and
//! only the clock may wait on time in the kernel's sources (invariant 11).
#![cfg(windows)]

use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::time::Duration;

use by_your_leave::human::{create_instance, pipe_name};
use windows::Win32::Foundation::{ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::System::Pipes::ConnectNamedPipe;

/// The result of `ConnectNamedPipe` on `instance`, or `None` if it has not
/// returned within five seconds.
fn connect_within_5s(instance: &File) -> Option<Result<(), windows::core::HRESULT>> {
    let raw = instance.as_raw_handle() as usize;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = unsafe { ConnectNamedPipe(HANDLE(raw as *mut std::ffi::c_void), None) };
        let _ = tx.send(r.map_err(|e| e.code()));
    });
    rx.recv_timeout(Duration::from_secs(5)).ok()
}

/// A client's open, as `connect_pipe` and `Server::drop`'s wake make it.
fn open(name: &str) -> File {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .unwrap()
}

/// `ConnectNamedPipe` on an instance whose client has already opened and
/// closed it returns at once, with ERROR_NO_DATA; with the client still
/// there, with ERROR_PIPE_CONNECTED. `models/HumanChannel.tla` takes this
/// as given (issue #24): if the call waited for a new client instead, a wake
/// that came and went just before the accept loop called it would leave
/// `Server::drop` waiting forever, as the model's `connect-blocks` config
/// shows.
#[test]
fn connecting_an_instance_whose_client_has_gone_returns_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let name = pipe_name(dir.path()).unwrap();

    let instance = create_instance(&name, true).unwrap();
    let client = open(&name);
    assert_eq!(
        connect_within_5s(&instance),
        Some(Err(ERROR_PIPE_CONNECTED.to_hresult())),
        "the client is still there"
    );
    drop(client);
    drop(instance);

    let instance = create_instance(&name, true).unwrap();
    drop(open(&name));
    assert_eq!(
        connect_within_5s(&instance),
        Some(Err(ERROR_NO_DATA.to_hresult())),
        "the client has gone"
    );
}
