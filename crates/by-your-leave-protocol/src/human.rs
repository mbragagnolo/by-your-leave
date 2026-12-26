//! The human channel (D-32): every operation a human front end can ask of the
//! kernel. A front end (the command line now, a dashboard or web page later)
//! writes one `HumanRequestLine` per line and reads one `HumanResponse` per
//! line; `subscribe` answers with a stream of `event` lines instead.
//!
//! The kernel appends every human event itself. A front end never touches the
//! log.
//!
//! A model client (D-56) speaks the same lines on the client channel. There
//! the kernel accepts only the operations D-57 allows it, and refuses the
//! rest.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanRequestLine {
    pub protocol: u32,
    pub request: HumanRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HumanRequest {
    SubmitGoal {
        description: String,
        /// The project the goal applies to (D-40).
        #[serde(default)]
        project: Option<String>,
        /// Run the goal against simulators (FR-ACT-9).
        #[serde(default)]
        simulate: bool,
        /// The pack the goal is for (M6). May be left out while one pack is
        /// loaded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pack: Option<String>,
    },
    /// Open a root goal that stays open (D-80): one piece of work, which
    /// later goals are filed under. It belongs to no pack and wakes no role.
    /// `budgets` sets its own, on everything filed under it over its whole
    /// life; left out, the defaults (`open_root.budget.*`). Setting them is
    /// the human's, and is signed once a device is enrolled.
    OpenRoot {
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budgets: Option<RootBudgets>,
    },
    /// File a goal under an open root (D-80): a goal of its own, and a root
    /// of its own, that counts toward the open root's budgets. A model
    /// client files only under a root it opened.
    FileGoal {
        /// The open root.
        under: String,
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default)]
        simulate: bool,
        /// The pack it is for; left out, it goes to the orchestrator if
        /// there is one, else to the one pack loaded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pack: Option<String>,
    },
    /// Close an open root: it takes no new goal, and the goals already under
    /// it run to their end. The human may close any; a model client one it
    /// opened.
    CloseRoot {
        goal: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Reopen a closed root, setting its budgets again (D-80). The human's
    /// alone, and signed once a device is enrolled. A budget left out keeps
    /// the value it had; what the root spent before still counts.
    ReopenRoot {
        goal: String,
        #[serde(default)]
        budgets: RootBudgets,
    },
    /// Set one of an open root's own budgets (D-80): `budget.spend_micros`,
    /// `budget.model_calls` or `budget.actions`, for its whole life.
    SetRootBudget {
        goal: String,
        key: String,
        value: Value,
    },
    /// Undo an executed action through its tool, within its undo window
    /// (FR-ACT-8). `action` is its `action.proposed` event.
    Undo {
        action: String,
    },
    /// Goals, waiting escalations, policy and the kill switch.
    Status,
    /// Every escalation waiting for an answer, with the raw events behind it.
    Escalations,
    /// Answer an escalation. For an action: `approve` or `reject`. For a
    /// question: any text.
    Answer {
        escalation: String,
        answer: String,
        note: Option<String>,
    },
    /// The policy of the one loaded pack. With several, use `packs`.
    Policy,
    SetPolicy {
        key: String,
        value: Value,
        /// The pack whose policy changes (M6). May be left out while one
        /// pack is loaded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pack: Option<String>,
        /// Change the installation's policy, for every pack together: only
        /// the daily budgets (D-47).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        global: bool,
    },
    /// A goal's status and result (FR-UP-1): its work, once produced or
    /// completed, or why it failed.
    GoalResult {
        goal: String,
    },
    /// Every loaded pack, with its version and policy (`PackView`).
    Packs,
    /// Load a pack from the pack folders, or replace the loaded one of that
    /// name, while the kernel runs (FR-PACK-2).
    LoadPack {
        name: String,
    },
    /// Stop running a pack. Refused while it has open goals.
    RemovePack {
        name: String,
    },
    EngageKillSwitch {
        reason: String,
    },
    /// Say something to the chatbot (D-90). The kernel logs it as the
    /// human's `chat.said` and invokes the chatbot on it. Only the human
    /// says; a model client cannot.
    Say {
        text: String,
    },
    ReleaseKillSwitch {
        reason: String,
    },
    /// Every event of one goal, raw, in log order.
    GoalEvents {
        goal: String,
    },
    /// Withdraw a goal and the goals beneath it (`goal.cancelled`). The
    /// human may cancel any goal; a model client only one it submitted
    /// (FR-MCP-9, D-57).
    CancelGoal {
        goal: String,
        reason: String,
    },
    /// Every event after `after_seq`, then each new one as it is appended.
    Subscribe {
        after_seq: u64,
    },
    /// Search the log (FR-HUM-2): events of a type (`action.*` for a
    /// prefix), of a goal or its tree, or whose payload or actor holds
    /// `text`, after `after_seq` (or before `before_seq`, D-110), at most
    /// `limit` (default 100). The result says whether there are `more`.
    SearchLog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        event_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_seq: Option<u64>,
        /// Page backwards instead: the newest matches below this, oldest
        /// first, with `more` when older ones exist. Not with `after_seq`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_seq: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u64>,
    },
    /// One event, the chain of causes that led to it, oldest first, and
    /// everything it caused, as a tree (FR-HUM-2).
    Trace {
        event: String,
    },
    /// A goal, its plan's tasks and the goals submitted beneath it, as a
    /// tree (FR-HUM-2).
    GoalTree {
        goal: String,
    },
    /// Actions that ran without asking and were sampled for review
    /// (FR-POL-8): those not yet reviewed, or `all`.
    Samples {
        #[serde(default)]
        all: bool,
    },
    /// Review a sample after the fact: `ok` or `concern`.
    ReviewSample {
        sample: String,
        verdict: String,
        #[serde(default)]
        note: Option<String>,
    },
    /// Every knowledge update the learner proposed, with its status and the
    /// text before and after (FR-HUM-4).
    Knowledge,
    /// Accept a proposed knowledge update (FR-LRN-2). It is in effect from
    /// the next skill load.
    AcceptKnowledge {
        proposal: String,
        #[serde(default)]
        note: Option<String>,
    },
    RejectKnowledge {
        proposal: String,
        reason: String,
    },
    /// Undo the last accepted update of a skill.
    RevertKnowledge {
        skill: String,
        reason: String,
    },
    /// Replay a role invocation (FR-AUD-1, FR-AUD-2): on the recorded model
    /// responses, or against the model binding named. No action is taken
    /// (FR-AUD-3); the results are kept apart from the history.
    Replay {
        invocation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// The replays kept, of one invocation or of all.
    Replays {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invocation: Option<String>,
    },
    /// Replay every chatbot turn in a window against candidate bindings
    /// (FR-BOT-4), one replay at a time: a chat replay run. With `plan`, say
    /// what the run would do and start nothing. Times are milliseconds
    /// since the epoch, both ends included.
    ChatReplay {
        since_ms: i64,
        until_ms: i64,
        models: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default)]
        plan: bool,
    },
    /// The chat replay runs kept, or one of them with its turns.
    ReplayRuns {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },
    /// Check the log's hash chain (FR-LOG-6), and every device signature in
    /// it (FR-AUTH-5).
    Verify,
    /// The owner devices enrolled to sign, revoked ones too (D-64).
    Devices,
    /// Enrol a device's key (D-67). Always signed: by the new key itself for
    /// the first device and for a `recover`, which also revokes every
    /// device and needs an elevated caller; by an enrolled device
    /// otherwise.
    EnrolDevice {
        name: String,
        /// DER `SubjectPublicKeyInfo`, in hex.
        public_key: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recover: bool,
    },
    /// Revoke a device: its signatures are refused from now on. The last
    /// device cannot be revoked, only replaced by a recovery.
    RevokeDevice {
        name: String,
        reason: String,
    },
    /// Withdraw the approval of a class 3 action still waiting out its
    /// delay (D-68): it is rejected. `action` is its `action.proposed`
    /// event.
    WithdrawApproval {
        action: String,
        reason: String,
    },
    /// Pair a phone's browser with the dashboard (D-104): `code_hash` is the
    /// SHA-256, in lowercase hex, of the one-time code the phone will bring.
    /// An authority operation: signed once a device is enrolled.
    PairPhone {
        name: String,
        code_hash: String,
    },
    /// A phone claims its pairing with the code (D-104), giving the hash of
    /// the session token it will use. Unsigned; works once, within the
    /// pairing's time.
    ClaimPhone {
        code: String,
        session_hash: String,
    },
    /// Remove a paired phone (D-104). Unsigned: it only takes access away.
    UnpairPhone {
        name: String,
        reason: String,
    },
    /// Every phone ever paired, removed ones too (D-104).
    Phones,
    /// Ask the kernel to prepare an authority operation for `device` to sign
    /// (D-66). The answer holds the `statement` to sign, its `challenge`,
    /// `expires_ms`, and the kernel's `view` of what it decides, for the
    /// front end to show (FR-AUTH-7).
    Prepare {
        request: Box<HumanRequest>,
        device: String,
    },
    /// The signature, in hex, of the statement prepared for `challenge`. The
    /// kernel runs the operation it prepared.
    Signed {
        challenge: String,
        signature: String,
    },
}

impl HumanRequest {
    /// The name, as `op`, of every operation (#56): what a schema offers a
    /// model that may ask for any of them, for the kernel to refuse the ones
    /// it may not.
    pub const OPERATIONS: [&'static str; 46] = [
        "submit_goal",
        "open_root",
        "file_goal",
        "close_root",
        "reopen_root",
        "set_root_budget",
        "undo",
        "status",
        "escalations",
        "answer",
        "policy",
        "set_policy",
        "goal_result",
        "packs",
        "load_pack",
        "remove_pack",
        "engage_kill_switch",
        "say",
        "release_kill_switch",
        "goal_events",
        "cancel_goal",
        "subscribe",
        "search_log",
        "trace",
        "goal_tree",
        "samples",
        "review_sample",
        "knowledge",
        "accept_knowledge",
        "reject_knowledge",
        "revert_knowledge",
        "replay",
        "replays",
        "chat_replay",
        "replay_runs",
        "verify",
        "devices",
        "enrol_device",
        "revoke_device",
        "withdraw_approval",
        "pair_phone",
        "claim_phone",
        "unpair_phone",
        "phones",
        "prepare",
        "signed",
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HumanResponse {
    Ok { result: Value },
    Error { message: String },
    Event { event: Value },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusView {
    pub goals: Vec<GoalView>,
    pub escalations: Vec<EscalationView>,
    /// The first loaded pack's policy, kept for front ends written before
    /// M6. `packs` has every pack's.
    pub policy: PolicyView,
    /// Each loaded pack's policy, by pack name.
    #[serde(default)]
    pub packs: Vec<PolicyView>,
    /// The daily budgets: the installation's, and each pack's that has one
    /// (D-47), with what has been used today (UTC).
    #[serde(default)]
    pub days: Vec<DayView>,
    /// The reason it was engaged, while it is engaged.
    pub kill_switch: Option<String>,
    /// The tool sandbox's state (P-26), when a registered adapter asks for
    /// it.
    #[serde(default)]
    pub tool_sandbox: Option<ToolSandboxView>,
    /// Every tool and model adapter, with the network it declares (D-77).
    #[serde(default)]
    pub adapters: Vec<AdapterView>,
    /// Every root goal opened to stay open (D-80), open or closed, with the
    /// goals filed under it and its spend against its own budgets.
    #[serde(default)]
    pub open_roots: Vec<OpenRootView>,
    /// The `seq` of the last event in the log when the status was read: a
    /// front end subscribes after it to hear only what comes next.
    #[serde(default)]
    pub last_seq: u64,
    /// How many days a paired phone may go unused before the dashboard
    /// removes it (D-104): the global `phone_idle_days`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_idle_days: Option<u64>,
    /// The orchestrator's budgets per root goal, when the installation has
    /// one (D-116): they count only its own use in each root goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<PolicyView>,
    /// The chatbot, when the installation has one (D-90): what it runs on
    /// and who can read the conversation (FR-ENC-5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chatbot: Option<ChatbotView>,
    /// The loaded packs the owner marked sensitive (D-108).
    #[serde(default)]
    pub sensitive_packs: Vec<String>,
}

/// The chatbot's binding as the owner is told of it (FR-ENC-5, D-99).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatbotView {
    /// The model the binding names, or `handler` for a deterministic
    /// program in its place.
    pub model: String,
    /// The model adapter, if a model is bound.
    pub adapter: Option<String>,
    /// Where the conversation goes: the adapter's declared network (D-77).
    /// `[]`: nowhere; `None`: not declared.
    pub network: Option<Vec<String>>,
    /// Whether anyone beyond this machine can read the conversation: true
    /// when the adapter declares a destination off this machine, or
    /// declares none at all.
    pub leaves_machine: bool,
    /// The same, in a sentence for the owner.
    pub reader: String,
}

/// An open root's own budgets (D-80). A value left out is not set by this
/// request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RootBudgets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_calls: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<u64>,
}

/// A root goal opened to stay open (D-80).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenRootView {
    pub id: String,
    pub description: String,
    /// Still taking goals; false once closed.
    pub open: bool,
    /// The model client that opened it, if one did (D-56).
    pub client: Option<String>,
    /// The goals filed under it, oldest first.
    pub goals: Vec<String>,
    /// Its own budgets, over its whole life.
    pub budget_spend_micros: u64,
    pub budget_model_calls: u64,
    pub budget_actions: u64,
    /// What everything filed under it has used.
    pub used_spend_micros: u64,
    pub used_model_calls: u64,
    pub used_actions: u64,
}

/// An adapter and the network destinations it declares (D-77). Adapters
/// are trusted code: the declaration is recorded and shown, not enforced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterView {
    pub name: String,
    /// `tool` or `model`.
    pub kind: String,
    /// Runs in the tool sandbox (D-44), with no network.
    pub sandbox: bool,
    /// Each `host:port`; `[]`: no network; `None`: not declared.
    pub network: Option<Vec<String>>,
    /// A model adapter's judgement (D-108): local when every destination it
    /// declares is on this machine or the owner's mesh, or it declares no
    /// network. Always false for a tool adapter, which is not judged.
    #[serde(default)]
    pub local: bool,
}

/// The tool sandbox's state (P-26). A sandboxed action runs only while it
/// is `proven`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSandboxView {
    /// `unproven`, `proven`, `unavailable` or `unsafe`.
    pub state: String,
    /// Why it is not proven.
    pub reason: Option<String>,
    /// The `tool_sandbox.changed` that set it, if any.
    pub event: Option<String>,
    /// The engine's ID and version, while proven.
    pub engine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalView {
    pub id: String,
    /// The pack it runs under (M6).
    #[serde(default)]
    pub pack: String,
    pub description: String,
    /// `submitted`, `working`, `produced`, `completed` or `failed`; for a
    /// root opened to stay open (D-80), `open` or `closed`.
    pub status: String,
    pub detail: Option<String>,
    /// The goal that caused it, for a goal the orchestrator submitted
    /// (FR-UP-4), and its root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The open root it is filed under (D-80). It is a root of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<String>,
}

/// A daily budget and what has been used of it today, UTC (D-47).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayView {
    /// A pack's name, `kernel` for the installation, or `client:<name>` for
    /// a model client (D-56).
    pub scope: String,
    /// Each limit, or null where none is set.
    pub spend_micros: Option<u64>,
    pub model_calls: Option<u64>,
    pub actions: Option<u64>,
    pub used_spend_micros: u64,
    pub used_model_calls: u64,
    pub used_actions: u64,
}

/// One decision waiting for the human, with what it rests on (FR-HUM-1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EscalationView {
    /// The event to answer: `action.escalated` or `escalation.raised`.
    pub id: String,
    /// `action`, `question` (from a role) or `review` (work that failed its
    /// checks, D-36).
    pub kind: String,
    pub goal: Option<String>,
    /// The pack the escalation is in; none for the kernel's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    pub role: String,
    /// The kernel's own words: what it asks.
    pub question: String,
    /// Words another party wrote that the kernel quotes for the human, a
    /// checker's reasons or a task's failure, kept out of `question`
    /// (D-96). Another party's words: data, not the kernel's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quoted: Vec<String>,
    pub options: Vec<String>,
    pub tool: Option<String>,
    pub arguments: Option<Value>,
    pub class: Option<u8>,
    pub basis: Option<String>,
    /// The raw events from the goal to this escalation, oldest first.
    pub events: Vec<Value>,
    /// When it fails if nobody answers, in milliseconds since the epoch:
    /// the `fires_at_ms` of its deadline's `timer.set` (D-109). None while
    /// it has no deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fails_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyView {
    pub pack: String,
    /// Actions of this class and above wait for the human.
    pub threshold: u8,
    /// Per root goal: model spend in millionths of a US dollar, model calls,
    /// and actions (D-35).
    pub budget_spend_micros: u64,
    pub budget_model_calls: u64,
    pub budget_actions: u64,
    /// How long a signed approval of a class 3 action waits before it runs
    /// (D-68).
    #[serde(default)]
    pub class3_delay_seconds: u64,
}

/// One loaded pack (M6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackView {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// Its goals that are not finished.
    pub open_goals: u64,
    pub policy: PolicyView,
    /// Whether the owner marked it sensitive (D-108).
    #[serde(default)]
    pub sensitive: bool,
    /// The project its goals get when submitted without one, as the
    /// owner's configuration names it (D-113).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[cfg(test)]
mod operations_tests {
    use super::HumanRequest;

    #[test]
    fn the_list_of_operations_is_every_one_the_kernel_reads() {
        // serde names every variant it expects when it meets one it does not.
        let e = serde_json::from_value::<HumanRequest>(serde_json::json!({ "op": "no_such_op" }))
            .unwrap_err()
            .to_string();
        let expected = e
            .split_once("expected one of ")
            .unwrap_or_else(|| panic!("{e}"))
            .1;
        let mut known: Vec<&str> = expected
            .split(", ")
            .map(|s| s.trim().trim_matches('`'))
            .collect();
        let mut listed = HumanRequest::OPERATIONS.to_vec();
        known.sort_unstable();
        listed.sort_unstable();
        assert_eq!(listed, known);
    }
}
