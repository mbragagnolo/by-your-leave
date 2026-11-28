//! Placeholder for platforms without the human channel yet. Linux arrives with
//! Linux support (D-26); the kernel already refuses to start there.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use super::{ClientHandler, Elevation, Handler};

const MESSAGE: &str = "the human channel is implemented for Windows only so far (D-26)";

pub struct Server(());

impl Server {
    pub fn start(_name: &str, _handler: Arc<Handler>) -> Result<Self, String> {
        Err(MESSAGE.into())
    }
}

impl Server {
    pub fn start_for_clients(
        _name: &str,
        _client_sids: &[String],
        _handler: Arc<ClientHandler>,
    ) -> Result<Self, String> {
        Err(MESSAGE.into())
    }
}

pub fn connect(_data_dir: &Path) -> Result<File, String> {
    Err(MESSAGE.into())
}

pub fn connect_pipe(_name: &str) -> Result<File, String> {
    Err(MESSAGE.into())
}

pub fn account_sid(_account: &str) -> Result<String, String> {
    Err(MESSAGE.into())
}

pub fn current_elevation() -> Result<Elevation, String> {
    Err(MESSAGE.into())
}

/// Closing a folder to other accounts waits for Linux support (D-26).
pub fn secure_dir(_dir: &Path) -> Result<(), String> {
    Err(MESSAGE.into())
}
