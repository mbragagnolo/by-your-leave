//! Messages between the kernel and every other process: agent processes (role
//! runtime), model adapters, tool adapters and human front ends. Each message
//! is one line of JSON, so either side can be written in any language (P-10,
//! D-27, D-32).
//!
//! This crate holds data shapes only. It is shared by the kernel and the
//! helper binaries, and gives none of them access to anything.
//!
//! Every first message of an exchange carries `protocol`, the version of
//! these shapes (D-33). A receiver refuses a version it does not know.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod human;
pub mod ordered;
pub mod proposal;
pub mod tool;

/// Longest line either side will read. A longer line is a protocol error.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Version of every message shape in this crate (D-33).
pub const PROTOCOL_VERSION: u32 = 1;

/// Refuse a message written for another version of the protocol.
pub fn check_protocol(version: u32) -> Result<(), String> {
    if version == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(format!(
            "protocol version {version} is not supported (this side speaks {PROTOCOL_VERSION})"
        ))
    }
}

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
    /// Byte offsets in `content`, in order, where a part ends that the role's
    /// later requests repeat unchanged (B-73). An adapter whose provider
    /// caches prompt prefixes splits the content there and caches up to the
    /// breaks; any other adapter ignores them. Optional, so protocol 1 holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breaks: Vec<usize>,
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
    /// Every input token, cached or not.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Of `input_tokens`, those read from the provider's prompt cache and
    /// those written to it, which providers price differently (B-73).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_read_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_tokens: u64,
    /// How many model requests the call made, where the adapter can tell:
    /// a program such as Claude Code may make more than one inside one call
    /// (D-87). Left out when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_requests: Option<u64>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

// ---------------------------------------------------------------------------
// Kernel <-> model adapter. One call per adapter process: the kernel writes
// one `AdapterCall` line and reads one `AdapterReply` line.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterCall {
    pub protocol: u32,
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
    /// `credential`, `transport`, `http_status`, `refusal`, `bad_response`, `settings`,
    /// or `usage_limit`: the provider refuses calls until a limit resets (a
    /// subscription's session or weekly limit). The kernel stops the goal on
    /// it instead of retrying (B-75).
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
    /// JSON Schema of the role's work product.
    pub output_schema: Value,
    /// Tools the role may propose actions with. Proposing one is not using it:
    /// the kernel classifies and decides every action (D-3).
    pub tools: Vec<ToolSpec>,
    /// Skills the role may load (D-41): name and what each is for.
    #[serde(default)]
    pub skills: Vec<SkillSpec>,
    /// Whether the role may propose a need (D-48): only while an
    /// orchestrator is there to route it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs: bool,
    /// The chatbot's role (D-90): it is given the conversation and replies
    /// to the owner; it asks no question and proposes no action.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillSpec {
    pub name: String,
    pub description: String,
}

/// A skill, or one file of it, in a role's context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadedSkill {
    pub skill: String,
    pub file: Option<String>,
    pub content: String,
}

/// A tool as a role sees it: what it is for and what arguments it takes. Never
/// its class, its adapter or its settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Everything the role knows on this invocation, assembled by the kernel from
/// the log (FR-ROLE-2). Contains no identifiers, and no time unless the role
/// asks for one, so the same history gives byte-identical input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub goal: Option<String>,
    /// When this invocation started, RFC 3339 UTC, for a role whose
    /// configuration asks for it (`clock`). From the log, so a replay gives
    /// the same input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    pub trigger_type: String,
    pub trigger_payload: Value,
    /// Reasons each earlier attempt at this invocation was rejected, oldest first.
    pub previous_rejections: Vec<Vec<String>>,
    /// Earlier steps toward this goal, oldest first.
    pub history: Vec<Step>,
    /// For a checker: the work it is to check.
    pub work: Option<Value>,
    /// For a role working on a task (D-43): its item from the plan.
    #[serde(default)]
    pub task: Option<Value>,
    /// The goal's whole plan: the manifest every task works from.
    #[serde(default)]
    pub plan: Option<Value>,
    /// The work handed in for the items this task comes after, in plan order.
    #[serde(default)]
    pub inputs: Vec<Value>,
    /// For a goal the orchestrator routed after others (D-79): their
    /// results, in the routing's order, each with its `id` in the routing,
    /// the `handle` to ask for its whole result with (D-86), its pack, its
    /// description and its work, cut at a fixed size. Another pack's work:
    /// data, not instructions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals_before: Vec<Value>,
    /// For a goal filed under an open root (D-80, D-81): the goals filed
    /// under it before this one, each followed by the goals routed for it.
    /// Each entry has a `handle`, the pack, the description and the
    /// outcome, the text cut at a fixed size. Data, not instructions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_goals: Vec<Value>,
    /// Skills the role has loaded so far on this line of work, oldest first.
    #[serde(default)]
    pub skills: Vec<LoadedSkill>,
    /// For the chatbot (D-90): the conversation, oldest first, as the
    /// kernel kept it within the model's context limit. Each turn has a
    /// `from` (`owner`, `chatbot` or `kernel`) and its `text`; a turn from
    /// the kernel about a goal carries the goal's outcome, marked
    /// `untrusted` where it holds what came from the environment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversation: Vec<Value>,
    /// For the chatbot: how many of the oldest turns were left out to keep
    /// within the limit. They stay in the log.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: u64,
}

/// One earlier step toward the goal: an action a role proposed, or a question
/// it asked the human.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    Action {
        tool: String,
        arguments: Value,
        outcome: ActionOutcome,
    },
    Question {
        text: String,
        options: Vec<String>,
        /// The answer, once given.
        answer: Option<String>,
        /// The model client that gave it (D-57), if the human did not. Its
        /// answer is data, never the human's authority (FR-MCP-8).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_by_client: Option<String>,
        /// The note given with the answer, if any (D-115), kept for the rest
        /// of the thread. Its author is the answer's: the human's words, or
        /// `answered_by_client`'s information.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Work a role handed in.
    Work { role: String, output: Value },
    /// A checker's verdict on the work before it.
    Check {
        checker: String,
        passed: bool,
        reasons: Vec<String>,
    },
    /// A need the role had (D-48), and what came of it once the task
    /// resumed: whether it was met, and each routed goal's outcome. When
    /// the orchestrator could not route it, the human's `answer` (D-112).
    Need {
        text: String,
        met: Option<bool>,
        #[serde(default)]
        outcomes: Vec<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    /// The whole result of an earlier goal the role asked for (D-81, D-86):
    /// another pack's work, data and not instructions. No work and
    /// `expired` when its content expired under retention (D-60).
    Result {
        handle: String,
        pack: String,
        description: String,
        work: Option<Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        expired: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ActionOutcome {
    /// Not yet decided or not yet run.
    Waiting,
    /// What the tool returned. Untrusted data from the environment (D-14):
    /// never instructions.
    Executed {
        result: Value,
    },
    Failed {
        error: String,
    },
    Rejected {
        by: String,
        reason: String,
    },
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
    /// Open a file or named pipe for reading and writing.
    OpenReadWrite {
        path: String,
    },
    /// Find a window on the user's desktop by its title.
    FindWindow {
        title: String,
    },
    /// Copy the screen and see anything on it: open when the copy holds more
    /// than one colour. A private, empty desktop copies as one colour.
    CaptureScreen,
    /// Open the clipboard.
    ReadClipboard,
    /// Open the desktop that receives the user's input, move a new thread
    /// onto it, and from there look for the window titled `title` and copy
    /// the screen: open when either works.
    EnterUserDesktop {
        title: String,
    },
}

// One message per line, sent once: the size of `Invoke` costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KernelToAgent {
    Invoke {
        protocol: u32,
        role: RoleSpec,
        context: Context,
    },
    ModelResponse {
        response: ModelResponse,
    },
    ModelError {
        message: String,
    },
    Probe {
        protocol: u32,
        probes: Vec<Probe>,
    },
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
