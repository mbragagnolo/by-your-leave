//! The agent sandbox (D-25, NFR-SEC-1, NFR-SEC-4).
//!
//! Every role invocation runs as an agent process that the OS denies every
//! file, the network, localhost and the credential store, except what this
//! module grants: read and execute on the folder holding the agent binary, its
//! two pipe ends, and a minimal environment. Before running any role the
//! kernel checks all of this from inside a probe agent and refuses to start
//! if any route is open.

mod selftest;

#[cfg(windows)]
mod appcontainer;
#[cfg(windows)]
pub mod wfp;
#[cfg(windows)]
pub use appcontainer::{AgentProcess, AgentReader, AgentWriter, ProcessKiller, Sandbox};

#[cfg(not(windows))]
mod unsupported;
#[cfg(not(windows))]
pub use unsupported::{AgentProcess, AgentReader, AgentWriter, ProcessKiller, Sandbox};

pub use selftest::{Check, KNOWN_LIMITS, Report, run as self_test};

/// Name of the AppContainer profile every agent process runs in.
pub const PROFILE: &str = "holdpoint.agent";

/// The only environment variables an agent process receives. Windows refuses
/// to start an AppContainer process without the last three, and rewrites them
/// to the container's own folders.
pub const AGENT_ENV: [&str; 4] = ["SystemRoot", "LOCALAPPDATA", "TEMP", "TMP"];
