//! Placeholder for platforms without an agent sandbox yet. Linux arrives with
//! Linux support (D-26). Until then the kernel refuses to start there.

use std::path::{Path, PathBuf};

use crate::protocol::{AgentToKernel, KernelToAgent};

const MESSAGE: &str = "the agent sandbox is implemented for Windows only so far (D-26)";

pub struct Sandbox(());

impl Sandbox {
    pub fn prepare(_agent_exe: &Path, _bin_dir: &Path) -> Result<Self, String> {
        Err(MESSAGE.into())
    }
    pub fn bin_dir(&self) -> &Path {
        unreachable!()
    }
    pub fn spawn(&self) -> Result<AgentProcess, String> {
        Err(MESSAGE.into())
    }
    pub fn grant_read(&self, _path: &Path) -> Result<(), String> {
        Err(MESSAGE.into())
    }
    pub fn install(&self, _name: &str, _src: &Path) -> Result<PathBuf, String> {
        Err(MESSAGE.into())
    }
    pub fn spawn_program(&self, _exe: &Path) -> Result<AgentProcess, String> {
        Err(MESSAGE.into())
    }
}

pub struct AgentWriter(());
pub struct AgentReader(());

impl AgentWriter {
    pub fn send(&mut self, _msg: &KernelToAgent) -> std::io::Result<()> {
        unreachable!()
    }
    pub fn finish(self) {}
}

impl AgentReader {
    pub fn recv(&mut self) -> Option<AgentToKernel> {
        unreachable!()
    }
}

pub struct AgentProcess(());

pub struct ProcessKiller(());

impl ProcessKiller {
    pub fn kill(&self) {}
}

impl AgentProcess {
    pub fn finish(self) {}

    pub fn split(self) -> (AgentWriter, AgentReader) {
        unreachable!()
    }

    pub fn killer(&self) -> Option<ProcessKiller> {
        None
    }

    pub fn send(&mut self, _msg: &KernelToAgent) -> std::io::Result<()> {
        unreachable!()
    }
    pub fn recv(&mut self) -> Option<AgentToKernel> {
        unreachable!()
    }
}

pub fn write_canary_credential(_target: &str) -> Result<(), String> {
    Err(MESSAGE.into())
}

pub fn delete_credential(_target: &str) {}
