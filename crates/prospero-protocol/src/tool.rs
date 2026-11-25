//! Kernel <-> tool adapter (FR-TOOL-2, FR-TOOL-3). One request per adapter
//! process: the kernel writes one `ToolCall` line and reads one `ToolReply`
//! line. The adapter holds its own credentials; the kernel never sees them.
//!
//! Two operations:
//! - `classify`: given the arguments, how hard would this action be to undo?
//!   Only asked of tools whose declaration says their class depends on the
//!   arguments. The kernel never lets the answer go below the declared class.
//! - `execute`: run the action. `approved_class` is the class it was approved
//!   at; an adapter that finds the class has risen since must refuse.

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ToolReply {
    Classified { class: u8, basis: String },
    Executed { result: Value },
    Error { message: String },
}
