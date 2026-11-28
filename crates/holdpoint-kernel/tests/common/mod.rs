#![allow(dead_code)]

use holdpoint_kernel::log::{Actor, EventLog, Scope};
use std::path::PathBuf;
use tempfile::TempDir;

/// A throwaway log in its own temporary directory.
pub struct TempLog {
    pub dir: TempDir,
    pub log: EventLog,
}

impl TempLog {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = EventLog::open(dir.path().join("log.db")).expect("open log");
        Self { dir, log }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("log.db")
    }

    /// Close and reopen the same file, as after a restart.
    pub fn reopen(self) -> Self {
        let Self { dir, log } = self;
        drop(log);
        let log = EventLog::open(dir.path().join("log.db")).expect("reopen log");
        Self { dir, log }
    }
}

pub fn pack() -> Scope {
    Scope::pack("test-pack").unwrap()
}

pub fn role(name: &str) -> Actor {
    Actor::Role {
        name: name.to_owned(),
        model: "stub-model".to_owned(),
        model_version: "0".to_owned(),
        skills: vec![],
    }
}
