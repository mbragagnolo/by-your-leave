//! Kernel <-> tool adapter (FR-TOOL-2, FR-TOOL-3). One request per adapter
//! process: the kernel writes one `ToolCall` line and reads one `ToolReply`
//! line. The adapter holds its own credentials; the kernel never sees them.
//!
//! Operations:
//! - `classify`: given the arguments, how hard would this action be to undo,
//!   and how large is it? Only asked of tools whose declaration says their
//!   class depends on the arguments. The kernel never lets the class go
//!   below the declared one. `amount`, in the tool's own unit (bytes, files,
//!   money), is what cumulative limits add up (D-42); none counts as 1.
//! - `execute`: run the action. `approved_class` is the class it was approved
//!   at; an adapter that finds the class has risen since must refuse.
//! - `simulate`: for tools that declare a simulator (FR-ACT-9), act on the
//!   simulator instead of the real environment, and reply as `execute` would.
//! - `undo`: for tools that declare an undo (FR-ACT-8), reverse the action
//!   whose `execute` returned `result`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub protocol: u32,
    /// `classify` or `execute`.
    pub op: String,
    pub tool: String,
    pub arguments: Value,
    /// From the kernel's configuration for this adapter (a workspace root and
    /// the like). Never a credential.
    pub settings: Value,
    /// For `execute`: the class the action was approved at.
    pub approved_class: Option<u8>,
    /// For `execute`: the `action.proposed` event, for the tool's own records.
    pub action: Option<String>,
    /// The goal's project (D-40), for tools that keep a workspace per project.
    #[serde(default)]
    pub project: Option<String>,
    /// The project's folder, when the installation names a projects folder
    /// (D-44): `<projects>/<project>` for a tool that runs as the user, and
    /// `/project`, the project's clone, for one in the tool sandbox. A tool
    /// that writes into the project follows the project-write convention
    /// (`docs/ARCHITECTURE.md`, 4.14). Optional, so protocol 1 still holds.
    #[serde(default)]
    pub project_dir: Option<String>,
    /// The project's supply folder (D-83), for an adapter that declares
    /// `"supply": true`, on a call that names a project:
    /// `<supplies>/<project>` for a tool that runs as the user, which may
    /// write it, and `/supply`, mounted read-only, for one in the tool
    /// sandbox. Optional, so protocol 1 still holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_dir: Option<String>,
    /// For `undo`: what `execute` returned for the action being undone.
    #[serde(default)]
    pub result: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ToolReply {
    Classified {
        class: u8,
        basis: String,
        #[serde(default)]
        amount: Option<u64>,
    },
    Executed {
        result: Value,
    },
    Error {
        message: String,
    },
}
