//! The human channel (D-32). Every human operation reaches the kernel through
//! one local channel: a named pipe, one JSON line each way, that only the
//! user's own account can open. No TCP port (D-25). Every front end is a
//! client of it; the kernel knows nothing about front ends.
//!
//! The channel is one of the routes the sandbox self-test proves closed to
//! agents (NFR-SEC-4), since a human event carries authority.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

use crate::protocol::human::{HumanRequest, HumanRequestLine, HumanResponse};
use crate::protocol::{MAX_LINE_BYTES, PROTOCOL_VERSION};

#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use pipe::{
    Server, account_sid, clients_sddl, connect, connect_pipe, create_instance,
    create_instance_with, current_elevation, current_user_sid, dacl_sddl, data_dir_rule,
    secure_dir,
};

#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
pub use unsupported::{Server, account_sid, connect, connect_pipe, current_elevation, secure_dir};

/// Handles one request, given how its caller is elevated. Calls `send`
/// once, or for a subscription once per event until `send` returns false
/// (the client has gone).
pub type Handler =
    dyn Fn(Elevation, HumanRequest, &mut dyn FnMut(&HumanResponse) -> bool) + Send + Sync;

/// How the process at the other end of the human channel is elevated
/// (D-67). Only an elevation Windows asked the person for shows that the
/// owner is at the kernel's machine: a process running as the owner cannot
/// answer that prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Elevation {
    /// Not elevated.
    #[default]
    No,
    /// Elevated, and Windows asks on the secure desktop before elevating.
    Prompted,
    /// Elevated, but Windows elevates without asking (User Account Control
    /// off, or set never to notify).
    Silent,
}

/// Handles one request on the client channel (D-56), given the SID of the
/// account that sent it.
pub type ClientHandler =
    dyn Fn(&str, HumanRequest, &mut dyn FnMut(&HumanResponse) -> bool) + Send + Sync;

/// The channel's name for a data folder: one kernel per folder (B-20), so one
/// channel per folder.
pub fn pipe_name(data_dir: &Path) -> Result<String, String> {
    let canonical = std::fs::canonicalize(data_dir)
        .map_err(|e| format!("data folder {}: {e}", data_dir.display()))?;
    let digest = Sha256::digest(canonical.to_string_lossy().to_lowercase().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(r"\\.\pipe\holdpoint-{hex}"))
}

/// The client channel's name for a data folder (D-56): the human channel's,
/// with `-clients`.
pub fn client_pipe_name(data_dir: &Path) -> Result<String, String> {
    Ok(format!("{}-clients", pipe_name(data_dir)?))
}

fn line(request: HumanRequest) -> String {
    serde_json::to_string(&HumanRequestLine {
        protocol: PROTOCOL_VERSION,
        request,
    })
    .expect("serialize request")
}

fn read_response(reader: &mut impl std::io::BufRead) -> Result<Option<HumanResponse>, String> {
    use std::io::{BufRead, Read};
    let mut text = String::new();
    let n = reader
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut text)
        .map_err(|e| format!("read from the kernel: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("the kernel sent something unreadable: {e}"))
}

/// Send one request to the kernel running on `data_dir` and wait for its answer.
pub fn request(data_dir: &Path, request: HumanRequest) -> Result<HumanResponse, String> {
    use std::io::Write;
    let mut pipe = connect(data_dir)?;
    writeln!(pipe, "{}", line(request)).map_err(|e| format!("send to the kernel: {e}"))?;
    let mut reader = std::io::BufReader::new(pipe);
    read_response(&mut reader)?.ok_or_else(|| "the kernel closed the channel".into())
}

/// Send one request on the pipe `name`, such as the client channel, and
/// wait for its answer.
pub fn request_on(name: &str, request: HumanRequest) -> Result<HumanResponse, String> {
    use std::io::Write;
    let mut pipe = connect_pipe(name).map_err(|e| {
        if e.is_empty() {
            format!("no kernel serves {name}")
        } else {
            e
        }
    })?;
    writeln!(pipe, "{}", line(request)).map_err(|e| format!("send to the kernel: {e}"))?;
    let mut reader = std::io::BufReader::new(pipe);
    read_response(&mut reader)?.ok_or_else(|| "the kernel closed the channel".into())
}

/// Every event after `after_seq`, then each new one as it is appended, until
/// `on_event` returns false or the kernel stops.
pub fn subscribe(
    data_dir: &Path,
    after_seq: u64,
    mut on_event: impl FnMut(Value) -> bool,
) -> Result<(), String> {
    use std::io::Write;
    let mut pipe = connect(data_dir)?;
    writeln!(pipe, "{}", line(HumanRequest::Subscribe { after_seq }))
        .map_err(|e| format!("send to the kernel: {e}"))?;
    let mut reader = std::io::BufReader::new(pipe);
    while let Some(response) = read_response(&mut reader)? {
        match response {
            HumanResponse::Event { event } => {
                if !on_event(event) {
                    return Ok(());
                }
            }
            HumanResponse::Error { message } => return Err(message),
            HumanResponse::Ok { .. } => {}
        }
    }
    Ok(())
}
