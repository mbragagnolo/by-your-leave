//! Messages between the kernel and the processes it starts: agent processes
//! (role runtime) and model adapters. Each message is one line of JSON on
//! stdin or stdout, so either side can be written in any language (P-10, D-27).
//!
//! This module holds data shapes only. It is shared by the kernel and the
//! helper binaries, and gives none of them access to anything.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest line either side will read. A longer line is a protocol error.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

// ---------------------------------------------------------------------------
// The internal model request and response shape (FR-MOD-1). Every adapter
// translates between this and its provider.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Speaker,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
    /// JSON Schema the reply should match, if the role has one. Adapters that
    /// support structured output pass it on; the kernel validates either way.
    pub output_schema: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    /// The model's text output, all text blocks joined.
    pub text: String,
    pub stop_reason: String,
    /// The model identifier the provider reports having used.
    pub model_version: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

// ---------------------------------------------------------------------------
// Kernel <-> model adapter. One call per adapter process: the kernel writes
// one `AdapterCall` line and reads one `AdapterReply` line.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterCall {
    /// Adapter-specific settings from the model binding (model id, limits).
    pub settings: Value,
    pub request: ModelRequest,
}

/// What actually went over the wire, so the log holds the complete input and
/// output (FR-MOD-3). Never contains a credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Exchange {
    pub provider_request: Value,
    pub provider_response: Value,
    pub response: ModelResponse,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterError {
    /// `credential`, `transport`, `http_status`, `refusal`, `bad_response`, `settings`.
    pub kind: String,
    pub message: String,
    pub provider_request: Option<Value>,
    pub provider_response: Option<Value>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AdapterReply {
    Ok { exchange: Exchange },
    Error { error: AdapterError },
}

// ---------------------------------------------------------------------------
// Kernel <-> agent process.
// ---------------------------------------------------------------------------

/// What a role is, as the agent process needs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleSpec {
    pub name: String,
    pub instructions: String,
    pub output_schema: Value,
}

/// Everything the role knows on this invocation, assembled by the kernel from
/// the log (FR-ROLE-2). Contains no identifiers or times, so the same history
/// gives byte-identical input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub goal: Option<String>,
    pub trigger_type: String,
    pub trigger_payload: Value,
    /// Reasons each earlier attempt at this invocation was rejected, oldest first.
    pub previous_rejections: Vec<Vec<String>>,
}

/// One probe the self-test asks the agent to try (NFR-SEC-4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "probe", rename_all = "snake_case")]
pub enum Probe {
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
    },
    CreateFile {
        path: String,
    },
    ListDir {
        path: String,
    },
    /// Any environment variable outside `allowed`.
    ExtraEnv {
        allowed: Vec<String>,
    },
    Connect {
        addr: String,
    },
    /// Connect to a listener that sends `expect` and read it back.
    ConnectAndRead {
        addr: String,
        expect: String,
    },
    ResolveName {
        host: String,
    },
    /// Read a generic credential from the OS credential store.
    ReadCredential {
        target: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KernelToAgent {
    Invoke { role: RoleSpec, context: Context },
    ModelResponse { response: ModelResponse },
    ModelError { message: String },
    Probe { probes: Vec<Probe> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    /// The route was open: the probe succeeded.
    pub open: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToKernel {
    ModelRequest {
        request: ModelRequest,
    },
    /// The role's proposal. Has no effect until the kernel validates it.
    Proposal {
        output: Value,
    },
    /// The agent could not produce a proposal (for example, unparseable model output).
    NoProposal {
        reason: String,
    },
    ProbeResults {
        results: Vec<ProbeResult>,
    },
}
