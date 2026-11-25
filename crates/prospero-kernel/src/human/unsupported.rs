//! Placeholder for platforms without the human channel yet. Linux arrives with
//! Linux support (D-26); the kernel already refuses to start there.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use super::Handler;

const MESSAGE: &str = "the human channel is implemented for Windows only so far (D-26)";

pub struct Server(());

impl Server {
    pub fn start(_name: &str, _handler: Arc<Handler>) -> Result<Self, String> {
        Err(MESSAGE.into())
    }
}

pub fn connect(_data_dir: &Path) -> Result<File, String> {
    Err(MESSAGE.into())
}
