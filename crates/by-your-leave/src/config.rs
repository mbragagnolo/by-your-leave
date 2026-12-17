//! Kernel configuration: roles, model bindings and model adapters, defined by
//! configuration alone (FR-ROLE-1, FR-MOD-4). One JSON file.
//!
//! The file names the packs the kernel runs (`packs`, or one `pack`). Each
//! pack's own part (its roles, check criteria, default limits) comes from a
//! pack folder found in `pack_dirs` (`pack.rs`, D-38), or, for one pack, is
//! written in this file directly, as the tests do. Model bindings, adapters,
//! services and the folders of tools and skills belong to the installation,
//! not to a pack, and stay here (M6, D-45).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The configuration's `commit_identity` (D-74).
pub use crate::container::CommitIdentity;
use crate::log::{Catalogue, Scope};

/// The configuration file as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    /// One pack. With `roles` here, the pack is written in this file.
    #[serde(default)]
    pack: Option<String>,
    /// The packs to run, each found in `pack_dirs` (M6).
    #[serde(default)]
    packs: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    pack_dirs: Vec<PathBuf>,
    #[serde(default)]
    skill_dirs: Vec<PathBuf>,
    #[serde(default)]
    criteria: BTreeMap<String, Vec<Criterion>>,
    #[serde(default)]
    limits: BTreeMap<String, Value>,
    #[serde(default)]
    tool_classes: BTreeMap<String, u8>,
    #[serde(default = "default_max_attempts")]
    max_attempts: u32,
    #[serde(default = "default_max_model_calls")]
    max_model_calls_per_invocation: u32,
    #[serde(default = "default_max_invocations_per_goal")]
    max_invocations_per_goal: u32,
    #[serde(default = "default_max_failed_checks")]
    max_failed_checks: u32,
    #[serde(default = "default_max_parallel")]
    max_parallel: u32,
    #[serde(default)]
    final_review: bool,
    #[serde(default)]
    deadlines: Deadlines,
    adapters: BTreeMap<String, AdapterConfig>,
    #[serde(default)]
    services: BTreeMap<String, ServiceConfig>,
    models: BTreeMap<String, ModelBinding>,
    #[serde(default)]
    tool_dirs: Vec<PathBuf>,
    #[serde(default)]
    tool_settings: BTreeMap<String, Value>,
    #[serde(default)]
    projects: Option<PathBuf>,
    #[serde(default)]
    project_folders: BTreeMap<String, PathBuf>,
    #[serde(default)]
    supplies: Option<PathBuf>,
    #[serde(default)]
    tool_sandbox: BTreeMap<String, ToolSandboxConfig>,
    #[serde(default)]
    roles: Vec<RoleConfig>,
    /// The orchestrator (D-46), if the installation has one.
    #[serde(default)]
    orchestrator: Option<OrchestratorFile>,
    #[serde(default = "default_max_goal_depth")]
    max_goal_depth: u32,
    /// The model clients allowed on the client channel (D-56).
    #[serde(default)]
    clients: Vec<ClientConfig>,
    /// The learner (FR-LRN-1), if the installation has one.
    #[serde(default)]
    learner: Option<LearnerFile>,
    /// The chatbot (D-90), if the installation has one.
    #[serde(default)]
    chatbot: Option<ChatbotFile>,
    /// The name and email of every commit the kernel makes or causes (D-74).
    #[serde(default)]
    commit_identity: CommitIdentity,
    /// The packs whose content reaches no hosted model (D-108). Only the
    /// owner marks one, here; a pack's own `pack.json` cannot.
    #[serde(default)]
    sensitive_packs: Vec<String>,
    /// The project of each pack's goals submitted without one (D-113).
    /// Only the owner names it, here; a pack's own `pack.json` cannot.
    /// Values are checked as project names at start.
    #[serde(default)]
    pack_projects: BTreeMap<String, serde_json::Value>,
}

/// The learner as the configuration file gives it (FR-LRN-1): a model or a
/// handler, its instructions, and how many failures of one check on one
/// role's work wake it. Everything else about it is fixed: it is granted no
/// tool, it is given the failures and the texts of the skills that role may
/// load, and its work is a proposed new text for one of them, which waits
/// for the human (D-15).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LearnerFile {
    #[serde(default)]
    model: String,
    #[serde(default)]
    handler: Option<String>,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    instructions_file: Option<PathBuf>,
    #[serde(default = "default_learn_after_failures")]
    after_failures: u32,
}

fn default_learn_after_failures() -> u32 {
    3
}

/// The reserved scope of the learner's events (FR-LRN-1). No pack may take
/// the name.
pub const LEARNER: &str = "learner";

/// One model client, such as a chat, as the installation names it (D-56):
/// the operating-system account it runs under, which is its credential,
/// and its limits. Only the human sets them, here.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// The actor name on every event the client causes.
    pub name: String,
    /// `DOMAIN\user`, `user`, or a SID (`S-1-...`).
    pub account: String,
    /// Daily budgets (D-47), over every goal whose root it submitted. None
    /// means no limit of the client's own; the global ones still hold.
    #[serde(default)]
    pub day: ClientDay,
    /// Goals it may submit in any hour.
    #[serde(default = "default_goals_per_hour")]
    pub goals_per_hour: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientDay {
    #[serde(default)]
    pub spend_micros: Option<u64>,
    #[serde(default)]
    pub model_calls: Option<u64>,
    #[serde(default)]
    pub actions: Option<u64>,
}

fn default_goals_per_hour() -> u64 {
    20
}

/// The orchestrator as the configuration file gives it (D-46): a model or a
/// handler, and its instructions. Everything else about it is fixed: it is
/// woken by goals submitted to no pack and by needs, it is granted no tool,
/// and its work is a list of goals.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrchestratorFile {
    #[serde(default)]
    model: String,
    #[serde(default)]
    handler: Option<String>,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    instructions_file: Option<PathBuf>,
    #[serde(default)]
    clock: bool,
}

/// The reserved scope of the orchestrator's events (D-46). No pack may take
/// the name.
pub const ORCHESTRATOR: &str = "orchestrator";

/// The chatbot as the configuration file gives it (D-90): a model or a
/// handler, its instructions, and its limits. Everything else about it is
/// fixed: it is woken by what the owner says to it and by the end of a goal
/// it submitted (D-100), it is granted no tool, and what it asks for is
/// filtered as a model client's requests are (D-57).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatbotFile {
    #[serde(default)]
    model: String,
    #[serde(default)]
    handler: Option<String>,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    instructions_file: Option<PathBuf>,
    #[serde(default)]
    clock: bool,
    #[serde(default)]
    day: ClientDay,
    #[serde(default = "default_goals_per_hour")]
    goals_per_hour: u64,
    #[serde(default = "default_turns_per_hour")]
    turns_per_hour: u64,
}

fn default_turns_per_hour() -> u64 {
    60
}

/// The reserved scope of the chatbot's events, and the client name it acts
/// under (D-90). No pack and no model client may take it.
pub const CHATBOT: &str = "chatbot";

/// The chatbot's limits (D-90, FR-MCP-4): its daily budgets, over its own
/// turns and every goal it submitted; the goals it may submit in an hour,
/// as a model client's; and the turns it may take in an hour.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatbotLimits {
    pub day: ClientDay,
    pub goals_per_hour: u64,
    pub turns_per_hour: u64,
}

/// The installation's configuration and the packs it runs.
#[derive(Debug, Clone)]
pub struct Config {
    /// Folders holding pack folders (D-38). Relative paths in the file are
    /// relative to it.
    pub pack_dirs: Vec<PathBuf>,
    /// Folders holding skills (`skills.rs`, D-41).
    pub skill_dirs: Vec<PathBuf>,
    /// How many times a role is invoked for one trigger before the goal fails
    /// (FR-ROLE-4). A pack may lower it for itself.
    pub max_attempts: u32,
    /// Model calls one invocation may make.
    pub max_model_calls_per_invocation: u32,
    /// Role invocations one goal may take, counting every step and retry,
    /// before it fails (B-28). A pack may lower it for itself.
    pub max_invocations_per_goal: u32,
    /// Failed checks before the work goes to the human (D-36). A pack may
    /// lower it for itself.
    pub max_failed_checks: u32,
    /// Role invocations that may run at once, in every pack (D-43). More
    /// wait their turn.
    pub max_parallel: u32,
    /// Deadlines, in seconds. Each becomes a timer from the clock (FR-DSP-3).
    /// A pack may shorten them for itself.
    pub deadlines: Deadlines,
    /// Model adapters by name. `command` is a path, or a file name looked up
    /// in the kernel's adapter directory.
    pub adapters: BTreeMap<String, AdapterConfig>,
    /// Background services adapters may need (D-37).
    pub services: BTreeMap<String, ServiceConfig>,
    pub models: BTreeMap<String, ModelBinding>,
    /// Folders holding tool declarations (`tools.rs`): one registry for
    /// every pack (FR-TOOL-1).
    pub tool_dirs: Vec<PathBuf>,
    /// Settings passed to each tool adapter, by adapter name. Never a
    /// credential: adapters hold their own (FR-TOOL-3).
    pub tool_settings: BTreeMap<String, Value>,
    /// The folder projects live in (D-40, D-44): each goal's project is the
    /// folder `<projects>/<project>`, which every tool call carries as
    /// `project_dir`. Absolute. Without it, tools get no project folder.
    pub projects: Option<PathBuf>,
    /// Single projects outside the projects folder, each by its name and
    /// its folder, absolute (D-82). A goal still names a project by one
    /// plain name; a name here is found here first.
    pub project_folders: BTreeMap<String, PathBuf>,
    /// The folder each project's supply folder lives in, `<supplies>/<project>`
    /// (D-83): what a host tool fetched for the project, which a sandboxed tool
    /// reads at `/supply`. Absolute. The kernel makes a project's folder when
    /// first needed and never reads it.
    pub supplies: Option<PathBuf>,
    /// For each adapter that runs in the tool sandbox, by adapter name, the
    /// container image it runs in (D-44). Images belong to the installation,
    /// not to a pack, and are built or pulled by it: the kernel never fetches.
    pub tool_sandbox: BTreeMap<String, ToolSandboxConfig>,
    /// The packs, by name. The orchestrator, if configured, is among them
    /// as the pack `orchestrator` (D-46), with its one role.
    pub packs: BTreeMap<String, Pack>,
    /// How deep a tree of goals may grow (FR-UP-5, D-48): a goal the
    /// orchestrator submits for a need is one deeper than the goal that had
    /// it.
    pub max_goal_depth: u32,
    /// The model clients allowed on the client channel (D-56).
    pub clients: Vec<ClientConfig>,
    /// Failures of one check on one role's work that wake the learner
    /// (FR-LRN-1); 0 when there is no learner.
    pub learn_after_failures: u32,
    /// Who every commit the kernel makes or causes is by (D-74).
    pub commit_identity: CommitIdentity,
    /// The chatbot's limits, when there is a chatbot (D-90). Its role is the
    /// pack `chatbot`'s.
    pub chatbot: Option<ChatbotLimits>,
    /// The packs the owner marked sensitive (D-108).
    pub sensitive_packs: BTreeSet<String>,
    /// The project a pack's goals get when submitted without one (D-113).
    pub pack_projects: BTreeMap<String, String>,
}

/// One pack as the kernel runs it (FR-PACK-1): its roles, criteria and
/// limits, with the installation's caps already tightened by its own.
#[derive(Debug, Clone)]
pub struct Pack {
    pub name: String,
    /// What the pack is for: its capability descriptor (FR-PACK-1).
    pub description: Option<String>,
    /// `<version>+<folder hash>`, or `inline+<hash>` for a pack written in
    /// the configuration file.
    pub version: String,
    /// The folder it was loaded from, if any.
    pub dir: Option<PathBuf>,
    pub roles: Vec<RoleConfig>,
    /// Deterministic check criteria per role (FR-PACK-5): tool calls the
    /// kernel makes on that role's work, in order, before any model checker.
    pub criteria: BTreeMap<String, Vec<Criterion>>,
    /// The pack's default limits: policy keys and values (FR-POL-4). They may
    /// only be stricter than the kernel's defaults; only the human loosens.
    pub limits: BTreeMap<String, Value>,
    /// Pass a goal's finished result to the human for a last review before
    /// it is completed.
    pub final_review: bool,
    /// Classes this pack gives tools, above their declared class
    /// (FR-POL-6): never below it.
    pub tool_classes: BTreeMap<String, u8>,
    pub max_attempts: u32,
    pub max_invocations_per_goal: u32,
    pub max_failed_checks: u32,
    pub deadlines: Deadlines,
}

impl Pack {
    pub fn scope(&self) -> Scope {
        Scope::pack(&self.name).expect("checked at load")
    }

    pub fn role(&self, name: &str) -> Option<&RoleConfig> {
        self.roles.iter().find(|r| r.name == name)
    }

    /// The roles that check `role`'s work.
    pub fn checkers_of(&self, role: &str) -> impl Iterator<Item = &RoleConfig> {
        self.roles
            .iter()
            .filter(move |r| r.checks.as_deref() == Some(role))
    }

    /// Whether a role's work is checked: by criteria, a checker role, or both.
    pub fn checked(&self, role: &str) -> bool {
        self.criteria.get(role).is_some_and(|c| !c.is_empty())
            || self.checkers_of(role).next().is_some()
    }
}

/// How one adapter runs in the tool sandbox (D-44).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSandboxConfig {
    /// A Linux image holding a shell and what the adapter needs (D-44): the
    /// default, for a call with no project or one not listed in `projects`.
    pub image: String,
    /// An image per project (D-114): a call for a listed project runs in
    /// its image. Listing a project creates nothing for it.
    #[serde(default)]
    pub projects: BTreeMap<String, String>,
}

/// One deterministic check (FR-PACK-5): a class 0 tool, called through the
/// action gateway with these arguments plus the work as `work`. It answers
/// `{"passed": bool, "reasons": [...]}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub name: String,
    pub tool: String,
    #[serde(default = "empty_object")]
    pub arguments: Value,
    /// Where this criterion's failures go (K-4). Without it, the role whose
    /// work failed does it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_fail: Option<OnFail>,
}

/// A route for a criterion's failures (K-4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnFail {
    /// A role: the nearest task before the failed one that this role did is
    /// sent back, with the check's reasons, and every task after it runs
    /// again. A role, not a plan item, because the planner names the items
    /// only when the goal runs. With no such task before it, the failed
    /// role does its work again, as without a route.
    pub rework: String,
}

fn empty_object() -> Value {
    Value::Object(Default::default())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Deadlines {
    /// A role invocation, model calls included, must end within this.
    pub invocation_s: u64,
    /// A tool must finish an action within this.
    pub action_s: u64,
    /// An escalation not answered within this is rejected (D-36).
    pub escalation_s: u64,
    /// A need with no outcome within this times out, and its task fails
    /// (FR-UP-3, D-48).
    pub need_s: u64,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            invocation_s: 15 * 60,
            action_s: 10 * 60,
            escalation_s: 4 * 60 * 60,
            need_s: 24 * 60 * 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterConfig {
    pub command: String,
    /// Services this adapter needs running (D-37), by name.
    #[serde(default)]
    pub needs: Vec<String>,
    /// The network destinations it reaches, each `host:port` (P-28, D-77):
    /// recorded and shown, not enforced, as an adapter is trusted code.
    /// `[]`: no network; left out: not declared.
    #[serde(default)]
    pub network: Option<Vec<String>>,
}

impl AdapterConfig {
    /// Whether the adapter is local (D-108): it reaches nothing beyond this
    /// machine and the owner's mesh.
    pub fn local(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(|n| n.iter().all(|d| local_destination(d)))
    }
}

/// Whether one `host:port` is on this machine or the owner's mesh (D-108):
/// `localhost`, `127.0.0.0/8`, `[::1]` or `100.64.0.0/10`. A name is judged
/// as written; nothing is looked up.
fn local_destination(destination: &str) -> bool {
    let host = match destination.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => destination
            .rsplit_once(':')
            .map_or(destination, |(host, _)| host),
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            let [first, second, ..] = a.octets();
            a.is_loopback() || (first == 100 && (64..128).contains(&second))
        }
        Ok(std::net::IpAddr::V6(a)) => a.is_loopback(),
        Err(_) => false,
    }
}

/// A background program an adapter needs, such as a local model server
/// (D-37). Started with the kernel when a role uses it, stopped with it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConfig {
    /// A path, or a program name found on `PATH`.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables to set for it.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables to pass on from the kernel's own environment, beyond the
    /// basic set every service gets.
    #[serde(default)]
    pub pass_env: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBinding {
    pub adapter: String,
    /// Passed to the adapter as is: model id, token limit and the like.
    pub settings: Value,
    pub price: Price,
    /// The model's context limit, in tokens: input and output together
    /// (D-99). The kernel keeps the chatbot's input within it (FR-BOT-3); a
    /// binding the chatbot uses must state it.
    #[serde(default)]
    pub context_tokens: Option<u64>,
}

/// Price in millionths of a US dollar per million tokens.
///
/// Input read from or written to the provider's prompt cache has its own
/// price (B-73). Left out, a cache read costs as much as plain input and a
/// cache write a quarter more, Anthropic's rate for its five-minute cache:
/// never less than the call can have cost.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input_micros_per_mtok: u64,
    pub output_micros_per_mtok: u64,
    #[serde(default)]
    pub cache_read_micros_per_mtok: Option<u64>,
    #[serde(default)]
    pub cache_write_micros_per_mtok: Option<u64>,
}

impl Price {
    pub fn cost_micros(&self, r: &crate::protocol::ModelResponse) -> u64 {
        let read = r.cache_read_tokens.min(r.input_tokens);
        let write = r.cache_write_tokens.min(r.input_tokens - read);
        let plain = r.input_tokens - read - write;
        let rate = |n: u64, per_mtok: u64| u128::from(n) * u128::from(per_mtok);
        let total = rate(plain, self.input_micros_per_mtok)
            + rate(
                read,
                self.cache_read_micros_per_mtok
                    .unwrap_or(self.input_micros_per_mtok),
            )
            + rate(
                write,
                self.cache_write_micros_per_mtok
                    .unwrap_or(self.input_micros_per_mtok.saturating_mul(5) / 4),
            )
            + rate(r.output_tokens, self.output_micros_per_mtok);
        u64::try_from(total.div_ceil(1_000_000)).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod deadline_tests {
    use super::Deadlines;

    /// D-109: an escalation waits 4 hours unless the installation or its pack
    /// says otherwise.
    #[test]
    fn an_escalation_waits_four_hours_by_default() {
        assert_eq!(Deadlines::default().escalation_s, 4 * 60 * 60);
    }
}

/// The configuration's `pack_projects` (D-113), checked: each key a loaded
/// pack, each value a project name, as a goal's `project` must be.
fn pack_projects<T>(
    raw: &BTreeMap<String, serde_json::Value>,
    packs: &BTreeMap<String, T>,
) -> Result<BTreeMap<String, String>, String> {
    let mut checked = BTreeMap::new();
    for (pack, project) in raw {
        if !packs.contains_key(pack) {
            return Err(format!(
                "config: `pack_projects` names pack `{pack}`, which is not loaded"
            ));
        }
        match project.as_str() {
            Some(p) if crate::kernel::valid_project_name(p) => {
                checked.insert(pack.clone(), p.to_owned());
            }
            _ => {
                return Err(format!(
                    "config: `pack_projects` gives pack `{pack}` {project}, which is not a \
                     project name: a project is one plain folder name"
                ));
            }
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod pack_projects_tests {
    use super::pack_projects;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    fn raw(v: Value) -> BTreeMap<String, Value> {
        serde_json::from_value(v).unwrap()
    }

    fn packs() -> BTreeMap<String, ()> {
        BTreeMap::from([("studio".to_owned(), ()), ("notes".to_owned(), ())])
    }

    #[test]
    fn a_loaded_pack_and_a_project_name_are_kept() {
        let got = pack_projects(&raw(json!({ "studio": "rain" })), &packs()).unwrap();
        assert_eq!(got, BTreeMap::from([("studio".into(), "rain".into())]));
        assert!(pack_projects(&raw(json!({})), &packs()).unwrap().is_empty());
    }

    #[test]
    fn a_pack_not_loaded_is_refused_naming_the_key_and_the_pack() {
        let e = pack_projects(&raw(json!({ "garden": "rain" })), &packs()).unwrap_err();
        assert!(e.contains("pack_projects") && e.contains("garden"), "{e}");
    }

    #[test]
    fn a_value_that_is_not_a_project_name_is_refused_naming_the_key_and_the_pack() {
        for bad in [
            json!("rain/assets"),
            json!(".."),
            json!(""),
            json!("con"),
            json!(42),
            json!(null),
        ] {
            let e = pack_projects(&raw(json!({ "studio": bad })), &packs()).unwrap_err();
            assert!(
                e.contains("pack_projects") && e.contains("studio"),
                "{bad}: {e}"
            );
        }
    }
}

#[cfg(test)]
mod sensitive_tests {
    use super::{AdapterConfig, Config};
    use serde_json::json;

    fn adapter(network: Option<&[&str]>) -> AdapterConfig {
        AdapterConfig {
            command: "a".into(),
            needs: Vec::new(),
            network: network.map(|n| n.iter().map(|s| (*s).to_owned()).collect()),
        }
    }

    /// D-108, as the owner settled it in #69: local when every destination
    /// is loopback or on the mesh (`100.64.0.0/10`); `[]` reaches nothing.
    #[test]
    fn an_adapter_is_local_only_when_every_destination_is_loopback_or_the_mesh() {
        for local in [
            &["localhost:11434"][..],
            &["LOCALHOST:1"],
            &["127.0.0.1:8080"],
            &["127.200.3.4:1"],
            &["[::1]:8080"],
            &["100.64.0.0:1", "100.127.255.255:2"],
            &["localhost:1", "100.100.1.2:8080"],
            &[],
        ] {
            assert!(adapter(Some(local)).local(), "{local:?}");
        }
        for hosted in [
            &["api.example.com:443"][..],
            &["192.168.1.5:8080"],
            &["10.0.0.1:80"],
            &["100.63.255.255:1"],
            &["100.128.0.1:1"],
            &["localtest.me:80"],
            &["localhost:8080", "api.example.com:443"],
            &["[2001:db8::1]:443"],
        ] {
            assert!(!adapter(Some(hosted)).local(), "{hosted:?}");
        }
        assert!(!adapter(None).local(), "not declared");
    }

    fn installation(
        sensitive: &[&str],
        role_model: &str,
        pack_role: Option<&str>,
    ) -> Result<Config, String> {
        let mut roles = vec![
            json!({ "name": "writer", "model": role_model, "instructions": "w",
            "subscribes": ["goal.submitted"], "output_schema": { "type": "object" } }),
        ];
        if let Some(h) = pack_role {
            roles.push(json!({ "name": "helper", "handler": h, "subscribes": ["goal.submitted"] }));
        }
        let price = json!({ "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 });
        Config::parse(
            &json!({
                "pack": "p",
                "sensitive_packs": sensitive,
                "adapters": { "near": { "command": "a", "network": ["localhost:1"] },
                              "far": { "command": "a", "network": ["api.example.com:443"] } },
                "models": { "l": { "adapter": "near", "settings": {}, "price": price },
                            "h": { "adapter": "far", "settings": {}, "price": price } },
                "roles": roles
            })
            .to_string(),
        )
    }

    #[test]
    fn a_sensitive_pack_s_model_role_on_a_hosted_adapter_is_refused_naming_both() {
        let e = installation(&["p"], "h", None).unwrap_err();
        assert!(
            e.contains("writer") && e.contains("`h`") && e.contains("far"),
            "{e}"
        );
        assert!(installation(&["p"], "l", None).is_ok());
        assert!(installation(&[], "h", None).is_ok());
    }

    #[test]
    fn the_gateway_refuses_a_sensitive_pack_s_call_on_a_hosted_binding() {
        let c = installation(&["p"], "l", None).unwrap();
        assert!(c.sensitive_refusal("p", "writer", "h").is_some());
        assert!(c.sensitive_refusal("p", "writer", "l").is_none());
        let c = installation(&[], "h", None).unwrap();
        assert!(c.sensitive_refusal("p", "writer", "h").is_none());
    }

    #[test]
    fn sensitive_packs_naming_a_pack_not_loaded_is_refused() {
        let e = installation(&["p", "q"], "l", None).unwrap_err();
        assert!(e.contains("`q`"), "{e}");
    }
}

#[cfg(test)]
mod route_tests {
    use super::Config;
    use serde_json::json;

    /// A pack whose `trier` has one criterion routed to `target`.
    fn with_route(target: &str) -> Result<Config, String> {
        let role = |name: &str| {
            json!({ "name": name, "model": "m", "instructions": name,
                    "output_schema": { "type": "object" } })
        };
        let cfg = json!({
            "pack": "p",
            "adapters": { "a": { "command": "a" } },
            "models": { "m": { "adapter": "a", "settings": {},
                "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 } } },
            "roles": [
                { "name": "planner", "plans": true, "subscribes": ["goal.submitted"],
                  "model": "m", "instructions": "plan" },
                role("designer"), role("trier"),
                { "name": "reviewer", "checks": "designer", "model": "m", "instructions": "r" }
            ],
            "criteria": { "trier": [
                { "name": "try-it", "tool": "t", "on_fail": { "rework": target } }
            ] }
        });
        Config::parse(&cfg.to_string())
    }

    #[test]
    fn a_criterion_routes_its_failures_only_to_another_role_that_does_work() {
        if let Err(e) = with_route("designer") {
            panic!("{e}");
        }
        for target in ["nobody", "trier", "planner", "reviewer"] {
            let e = with_route(target).unwrap_err();
            assert!(e.contains("sends its failures to"), "{target}: {e}");
        }
    }
}

#[cfg(test)]
mod price_tests {
    use super::Price;
    use crate::protocol::ModelResponse;

    fn reply(input: u64, read: u64, write: u64, output: u64) -> ModelResponse {
        ModelResponse {
            text: String::new(),
            stop_reason: String::new(),
            model_version: String::new(),
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: read,
            cache_write_tokens: write,
            model_requests: None,
        }
    }

    const OPUS: Price = Price {
        input_micros_per_mtok: 4_000_000,
        output_micros_per_mtok: 20_000_000,
        cache_read_micros_per_mtok: Some(200_000),
        cache_write_micros_per_mtok: Some(5_000_000),
    };

    #[test]
    fn cached_input_is_priced_at_its_own_rate() {
        // 1M input: 900k read, 50k written, 50k plain; 10k output.
        let r = reply(1_000_000, 900_000, 50_000, 10_000);
        // 0.2 * 0.9 + 5 * 0.05 + 4 * 0.05 + 20 * 0.01 dollars.
        assert_eq!(OPUS.cost_micros(&r), 180_000 + 250_000 + 200_000 + 200_000);
        // Without cache tokens, as before.
        assert_eq!(OPUS.cost_micros(&reply(1_000_000, 0, 0, 0)), 4_000_000);
    }

    #[test]
    fn an_unpriced_cache_never_costs_less_than_plain_input() {
        let p = Price {
            cache_read_micros_per_mtok: None,
            cache_write_micros_per_mtok: None,
            ..OPUS
        };
        assert_eq!(p.cost_micros(&reply(1_000_000, 1_000_000, 0, 0)), 4_000_000);
        assert_eq!(p.cost_micros(&reply(1_000_000, 0, 1_000_000, 0)), 5_000_000);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleConfig {
    pub name: String,
    /// Event types that wake this role.
    #[serde(default)]
    pub subscribes: Vec<String>,
    /// Makes this role a checker of the named role's work (FR-ROLE-7): it is
    /// woken by that role's `work.produced`, and its work is a verdict.
    #[serde(default)]
    pub checks: Option<String>,
    /// Makes this role a planner (D-43): its work is a plan, whose items
    /// become tasks for other roles. Its `output_schema`, if any, is what
    /// each item adds to the kernel's fields.
    #[serde(default)]
    pub plans: bool,
    /// Name of a model binding. Exactly one of `model` and `handler`.
    #[serde(default)]
    pub model: String,
    /// A deterministic program in place of a model (D-39): it receives the
    /// same invocation in the agent sandbox and returns a proposal. A path,
    /// relative to the pack, or a file name in the kernel's adapter folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
    #[serde(default)]
    pub instructions: String,
    /// Instructions kept in a file, relative to the pack (or to this file).
    /// Read into `instructions` when the configuration loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_file: Option<PathBuf>,
    /// JSON Schema every work product must match. A checker's is fixed:
    /// `VERDICT_SCHEMA`.
    #[serde(default)]
    pub output_schema: Value,
    /// Tools this role may propose actions with. Checked against the registry
    /// when the kernel opens.
    #[serde(default)]
    pub tools: Vec<String>,
    /// For a tool in `tools`, a JSON Schema its arguments must also match
    /// (B-80): the grant holds only for those arguments, such as paths under
    /// one folder. An action outside it is rejected as not granted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_arguments: BTreeMap<String, Value>,
    /// Tell the role when its invocation started, in UTC (B-80). The time
    /// is the logged one, so a replay gives the same input; a role without
    /// it gets byte-identical input for the same history (FR-ROLE-2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clock: bool,
    /// Skills this role may load (FR-SKL-1), by name. A skill grants no tool.
    #[serde(default)]
    pub skills: Vec<String>,
    /// The orchestrator's role (D-46): its work is a list of goals, each for
    /// a pack. Never set by a pack.
    #[serde(skip)]
    pub routes: bool,
    /// The learner's role (FR-LRN-1): its work is a proposed new text for
    /// one file of a skill. Never set by a pack.
    #[serde(skip)]
    pub learns: bool,
    /// The chatbot's role (D-90): its work is a reply to the owner and the
    /// requests it makes. Never set by a pack.
    #[serde(skip)]
    pub chats: bool,
}

fn default_max_attempts() -> u32 {
    3
}

fn default_max_model_calls() -> u32 {
    4
}

fn default_max_invocations_per_goal() -> u32 {
    16
}

fn default_max_failed_checks() -> u32 {
    3
}

fn default_max_goal_depth() -> u32 {
    3
}

/// The chatbot's work (D-90): what it says to the owner, and the requests it
/// makes of the kernel, each a client-channel operation. The schema checks
/// only their shape; which are allowed is the kernel's filter (D-57), which
/// refuses and logs the rest.
///
/// A request is one of the operations the chatbot is offered, each closed
/// with its own fields, or any other operation by name, open to its fields,
/// for the filter to refuse (FR-BOT-2). A provider that holds its model to
/// the schema reads an object that lists its keys as closed (#56), so each
/// offered operation lists every field it takes.
pub fn chat_schema() -> Value {
    use serde_json::json;
    let text = json!({ "type": "string", "minLength": 1 });
    let op = |name: &str, required: &[&str], optional: &[&str]| {
        let mut properties = serde_json::Map::new();
        properties.insert("op".into(), json!({ "type": "string", "enum": [name] }));
        for f in required.iter().chain(optional) {
            properties.insert((*f).into(), text.clone());
        }
        let mut req = vec!["op"];
        req.extend(required);
        json!({
            "type": "object",
            "properties": properties,
            "required": req,
            "additionalProperties": false
        })
    };
    let mut requests: Vec<Value> = CHAT_OPERATIONS
        .iter()
        .map(|(name, required, optional)| op(name, required, optional))
        .collect();
    let others: Vec<&str> = crate::protocol::human::HumanRequest::OPERATIONS
        .into_iter()
        .filter(|o| CHAT_OPERATIONS.iter().all(|(name, ..)| name != o))
        .collect();
    requests.push(json!({
        "type": "object",
        "properties": { "op": { "type": "string", "enum": others } },
        "required": ["op"],
        "additionalProperties": true
    }));
    json!({
        "type": "object",
        "properties": {
            "reply": text,
            "requests": {
                "type": "array",
                "maxItems": MAX_CHAT_REQUESTS,
                "items": { "anyOf": requests }
            }
        },
        "required": ["reply"],
        "additionalProperties": false
    })
}

/// The operations the chatbot's instructions offer it, each with the fields
/// it requires and those it may give, all text.
const CHAT_OPERATIONS: [(&str, &[&str], &[&str]); 6] = [
    ("submit_goal", &["description"], &["pack", "project"]),
    ("cancel_goal", &["goal", "reason"], &[]),
    ("answer", &["escalation", "answer"], &[]),
    ("engage_kill_switch", &["reason"], &[]),
    ("status", &[], &[]),
    ("goal_result", &["goal"], &[]),
];

/// Requests the chatbot may make in one reply.
pub const MAX_CHAT_REQUESTS: usize = 8;

/// The orchestrator's work: goals, each for one pack (D-46), in an order
/// if `after` gives one (D-79). Which packs exist, and that `after` names
/// other goals of the list with no cycle, is checked by the kernel.
pub fn routing_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "goals": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "minLength": 1 },
                        "pack": { "type": "string", "minLength": 1 },
                        "description": { "type": "string", "minLength": 1 },
                        "project": { "type": "string", "minLength": 1 },
                        "after": {
                            "type": "array",
                            "items": { "type": "string", "minLength": 1 },
                            "uniqueItems": true
                        }
                    },
                    "required": ["pack", "description"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["goals"],
        "additionalProperties": false
    })
}

/// The learner's work (FR-LRN-1): a change to the `SKILL.md` of one of the
/// skills it was given, as `edits` (each an `old` span of the text and its
/// `new` text) or as the whole new `content`. Which skills those are, and
/// that exactly one form is given, the kernel checks.
pub fn learning_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "skill": { "type": "string", "minLength": 1 },
            "edits": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "properties": {
                        "old": { "type": "string", "minLength": 1 },
                        "new": { "type": "string" }
                    },
                    "required": ["old", "new"],
                    "additionalProperties": false
                }
            },
            "content": { "type": "string", "minLength": 1 },
            "rationale": { "type": "string", "minLength": 1 }
        },
        "required": ["skill", "rationale"],
        "additionalProperties": false
    })
}

fn default_max_parallel() -> u32 {
    4
}

/// What a checker hands in.
pub fn verdict_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "passed": { "type": "boolean" },
            "reasons": { "type": "array", "items": { "type": "string", "minLength": 1 } }
        },
        "required": ["passed", "reasons"],
        "additionalProperties": false
    })
}

/// What a planner hands in (D-43): items, each for one role, some after
/// others. `fields` is the pack's schema for what an item adds.
pub fn plan_schema(fields: &Value) -> Value {
    let mut item = serde_json::json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "minLength": 1 },
            "role": { "type": "string", "minLength": 1 },
            "brief": { "type": "string", "minLength": 1 },
            "after": { "type": "array", "items": { "type": "string", "minLength": 1 } }
        },
        "required": ["id", "role", "brief"],
        // An item may carry more than the kernel's fields and the pack's,
        // for the role that does it. Stated (#56): a provider that holds its
        // model to the schema reads an object that lists its keys and does
        // not state this as closed.
        "additionalProperties": true
    });
    // The pack's fields join the kernel's in one object schema, which model
    // providers' structured output accepts more widely than `allOf`. Anything
    // else in the pack's schema is kept with `allOf`.
    let mergeable = fields.as_object().is_some_and(|f| {
        f.keys()
            .all(|k| ["type", "properties", "required"].contains(&k.as_str()))
    });
    if mergeable {
        for (k, v) in fields["properties"].as_object().into_iter().flatten() {
            if item["properties"].get(k).is_none() {
                item["properties"][k] = v.clone();
            }
        }
        for r in fields["required"].as_array().into_iter().flatten() {
            if let Some(list) = item["required"].as_array_mut()
                && !list.contains(r)
            {
                list.push(r.clone());
            }
        }
    } else if !fields.is_null() {
        item = serde_json::json!({ "allOf": [item, fields] });
    }
    serde_json::json!({
        "type": "object",
        "properties": {
            "items": { "type": "array", "minItems": 1, "items": item }
        },
        "required": ["items"],
        "additionalProperties": false
    })
}

impl RoleConfig {
    /// The schema this role's work must match.
    pub fn work_schema(&self) -> Value {
        if self.routes {
            routing_schema()
        } else if self.chats {
            chat_schema()
        } else if self.learns {
            learning_schema()
        } else if self.checks.is_some() {
            verdict_schema()
        } else if self.plans {
            plan_schema(&self.output_schema)
        } else {
            self.output_schema.clone()
        }
    }
}

impl Config {
    /// Read the configuration file and the packs it names: from `pack_dirs`,
    /// or the one pack it defines itself.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        let mut file: ConfigFile =
            serde_json::from_str(&text).map_err(|e| format!("config: {e}"))?;
        let base = path.parent().unwrap_or(Path::new("."));
        for dir in file
            .tool_dirs
            .iter_mut()
            .chain(file.pack_dirs.iter_mut())
            .chain(file.skill_dirs.iter_mut())
        {
            if dir.is_relative() {
                *dir = base.join(&*dir);
            }
        }
        Self::build(file, base)
    }

    /// A configuration given as text, with its one pack's roles in it.
    /// Instruction files are relative to the working folder.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: ConfigFile = serde_json::from_str(text).map_err(|e| format!("config: {e}"))?;
        Self::build(file, Path::new("."))
    }

    fn build(mut file: ConfigFile, base: &Path) -> Result<Self, String> {
        // As before M6: a pack named with `pack` is written here when this
        // file has roles, or no pack folders to find it in.
        let inline = file.packs.is_empty()
            && file.pack.is_some()
            && (!file.roles.is_empty() || file.pack_dirs.is_empty());
        let mut names = std::mem::take(&mut file.packs);
        if let Some(p) = file.pack.take() {
            names.insert(0, p);
        }
        if !file.roles.is_empty() && !inline {
            return Err(
                "config: roles written in the configuration make one pack, named by `pack`".into(),
            );
        }
        if names.is_empty() {
            return Err("config: name the packs to run, in `packs`".into());
        }
        if !inline
            && (!file.criteria.is_empty()
                || !file.limits.is_empty()
                || !file.tool_classes.is_empty()
                || file.final_review
                || file.description.is_some())
        {
            return Err(
                "config: `criteria`, `limits`, `tool_classes`, `final_review` and \
                        `description` belong to a pack; set them in its pack.json"
                    .into(),
            );
        }
        let mut config = Config {
            pack_dirs: file.pack_dirs,
            skill_dirs: file.skill_dirs,
            max_attempts: file.max_attempts,
            max_model_calls_per_invocation: file.max_model_calls_per_invocation,
            max_invocations_per_goal: file.max_invocations_per_goal,
            max_failed_checks: file.max_failed_checks,
            max_parallel: file.max_parallel,
            deadlines: file.deadlines,
            adapters: file.adapters,
            services: file.services,
            models: file.models,
            tool_dirs: file.tool_dirs,
            tool_settings: file.tool_settings,
            projects: file.projects,
            project_folders: file.project_folders,
            supplies: file.supplies,
            tool_sandbox: file.tool_sandbox,
            packs: BTreeMap::new(),
            max_goal_depth: file.max_goal_depth,
            clients: file.clients,
            learn_after_failures: 0,
            commit_identity: file.commit_identity,
            chatbot: None,
            sensitive_packs: file.sensitive_packs.iter().cloned().collect(),
            pack_projects: BTreeMap::new(),
        };
        config.check()?;
        if names.iter().any(|n| n == ORCHESTRATOR) {
            return Err(format!(
                "config: `{ORCHESTRATOR}` is the orchestrator's name; no pack may take it"
            ));
        }
        if names.iter().any(|n| n == LEARNER) {
            return Err(format!(
                "config: `{LEARNER}` is the learner's name; no pack may take it"
            ));
        }
        if names.iter().any(|n| n == CHATBOT) {
            return Err(format!(
                "config: `{CHATBOT}` is the chatbot's name; no pack may take it"
            ));
        }
        if inline {
            let mut roles = file.roles;
            resolve_role_files(&mut roles, base)?;
            let name = names.pop().unwrap();
            let mut pack = Pack {
                name,
                description: file.description,
                version: String::new(),
                dir: None,
                roles,
                criteria: file.criteria,
                limits: file.limits,
                final_review: file.final_review,
                tool_classes: file.tool_classes,
                max_attempts: config.max_attempts,
                max_invocations_per_goal: config.max_invocations_per_goal,
                max_failed_checks: config.max_failed_checks,
                deadlines: config.deadlines.clone(),
            };
            pack.version = inline_version(&pack);
            config.check_pack(&pack)?;
            config.packs.insert(pack.name.clone(), pack);
        } else {
            for name in names {
                if config.packs.contains_key(&name) {
                    return Err(format!("config: pack `{name}` is named twice"));
                }
                let pack = config.load_pack(&name)?;
                config.packs.insert(name, pack);
            }
        }
        if let Some(missing) = file
            .sensitive_packs
            .iter()
            .find(|n| !config.packs.contains_key(n.as_str()))
        {
            return Err(format!(
                "config: `sensitive_packs` names pack `{missing}`, which is not loaded"
            ));
        }
        config.pack_projects = pack_projects(&file.pack_projects, &config.packs)?;
        if let Some(o) = file.orchestrator {
            let pack = config.orchestrator_pack(o, base)?;
            config.packs.insert(ORCHESTRATOR.into(), pack);
        }
        if let Some(l) = file.learner {
            if l.after_failures == 0 {
                return Err("config: the learner's `after_failures` must be 1 or more".into());
            }
            config.learn_after_failures = l.after_failures;
            let pack = config.learner_pack(l, base)?;
            config.packs.insert(LEARNER.into(), pack);
        }
        if let Some(c) = file.chatbot {
            if c.goals_per_hour == 0 || c.turns_per_hour == 0 {
                return Err(
                    "config: the chatbot's `goals_per_hour` and `turns_per_hour` must be 1 or                      more"
                        .into(),
                );
            }
            config.chatbot = Some(ChatbotLimits {
                day: c.day.clone(),
                goals_per_hour: c.goals_per_hour,
                turns_per_hour: c.turns_per_hour,
            });
            let pack = config.chatbot_pack(c, base)?;
            config.packs.insert(CHATBOT.into(), pack);
        }
        Ok(config)
    }

    /// The chatbot as the kernel runs it (D-90): the reserved pack `chatbot`
    /// with one role, woken by what the owner says and by the end of a goal
    /// it submitted (D-100). Its model's binding states its context limit
    /// (D-99).
    fn chatbot_pack(&self, c: ChatbotFile, base: &Path) -> Result<Pack, String> {
        if c.handler.is_none()
            && let Some(binding) = self.models.get(&c.model)
            && binding.context_tokens.is_none_or(|t| t == 0)
        {
            return Err(format!(
                "config: the chatbot's model `{}` does not state its context limit: give the                  binding `context_tokens` (D-99)",
                c.model
            ));
        }
        let mut roles = vec![RoleConfig {
            name: CHATBOT.into(),
            subscribes: vec!["chat.said".into(), "chat.goal_finished".into()],
            checks: None,
            plans: false,
            model: c.model,
            handler: c.handler,
            instructions: c.instructions,
            instructions_file: c.instructions_file,
            output_schema: Value::Null,
            tools: vec![],
            tool_arguments: BTreeMap::new(),
            clock: c.clock,
            skills: vec![],
            routes: false,
            learns: false,
            chats: true,
        }];
        resolve_role_files(&mut roles, base)
            .map_err(|e| e.replace("role `chatbot`", "the chatbot"))?;
        let mut pack = Pack {
            name: CHATBOT.into(),
            description: Some("Talks with the owner (D-90).".into()),
            version: String::new(),
            dir: None,
            roles,
            criteria: BTreeMap::new(),
            limits: BTreeMap::new(),
            final_review: false,
            tool_classes: BTreeMap::new(),
            max_attempts: self.max_attempts,
            max_invocations_per_goal: self.max_invocations_per_goal,
            max_failed_checks: self.max_failed_checks,
            deadlines: self.deadlines.clone(),
        };
        pack.version = inline_version(&pack);
        self.check_pack(&pack)
            .map_err(|e| e.replace("role `chatbot`", "the chatbot"))?;
        Ok(pack)
    }

    /// The learner as the kernel runs it (FR-LRN-1): the reserved pack
    /// `learner` with one role, under the installation's caps.
    fn learner_pack(&self, l: LearnerFile, base: &Path) -> Result<Pack, String> {
        let mut roles = vec![RoleConfig {
            name: LEARNER.into(),
            subscribes: vec!["goal.submitted".into()],
            checks: None,
            plans: false,
            model: l.model,
            handler: l.handler,
            instructions: l.instructions,
            instructions_file: l.instructions_file,
            output_schema: Value::Null,
            tools: vec![],
            tool_arguments: BTreeMap::new(),
            clock: false,
            skills: vec![],
            routes: false,
            learns: true,
            chats: false,
        }];
        resolve_role_files(&mut roles, base)
            .map_err(|e| e.replace("role `learner`", "the learner"))?;
        let mut pack = Pack {
            name: LEARNER.into(),
            description: Some("Proposes skill updates from repeated failures (FR-LRN-1).".into()),
            version: String::new(),
            dir: None,
            roles,
            criteria: BTreeMap::new(),
            limits: BTreeMap::new(),
            final_review: false,
            tool_classes: BTreeMap::new(),
            max_attempts: self.max_attempts,
            max_invocations_per_goal: self.max_invocations_per_goal,
            max_failed_checks: self.max_failed_checks,
            deadlines: self.deadlines.clone(),
        };
        pack.version = inline_version(&pack);
        self.check_pack(&pack)?;
        Ok(pack)
    }

    pub fn learner(&self) -> Option<&Pack> {
        self.packs.get(LEARNER)
    }

    /// The orchestrator as the kernel runs it: the reserved pack
    /// `orchestrator` with one role, under the installation's caps (D-46).
    fn orchestrator_pack(&self, o: OrchestratorFile, base: &Path) -> Result<Pack, String> {
        let mut roles = vec![RoleConfig {
            name: ORCHESTRATOR.into(),
            subscribes: vec!["goal.submitted".into()],
            checks: None,
            plans: false,
            model: o.model,
            handler: o.handler,
            instructions: o.instructions,
            instructions_file: o.instructions_file,
            output_schema: Value::Null,
            tools: vec![],
            tool_arguments: BTreeMap::new(),
            clock: o.clock,
            skills: vec![],
            routes: true,
            learns: false,
            chats: false,
        }];
        resolve_role_files(&mut roles, base)
            .map_err(|e| e.replace("role `orchestrator`", "the orchestrator"))?;
        let mut pack = Pack {
            name: ORCHESTRATOR.into(),
            description: Some("Routes goals and needs to packs (D-46).".into()),
            version: String::new(),
            dir: None,
            roles,
            criteria: BTreeMap::new(),
            limits: BTreeMap::new(),
            final_review: false,
            tool_classes: BTreeMap::new(),
            max_attempts: self.max_attempts,
            max_invocations_per_goal: self.max_invocations_per_goal,
            max_failed_checks: self.max_failed_checks,
            deadlines: self.deadlines.clone(),
        };
        pack.version = inline_version(&pack);
        self.check_pack(&pack)?;
        Ok(pack)
    }

    /// The packs goals can be submitted to: every loaded pack but the
    /// orchestrator and the learner.
    pub fn user_packs(&self) -> impl Iterator<Item = &Pack> {
        self.packs
            .values()
            .filter(|p| p.name != ORCHESTRATOR && p.name != LEARNER && p.name != CHATBOT)
    }

    pub fn orchestrator(&self) -> Option<&Pack> {
        self.packs.get(ORCHESTRATOR)
    }

    /// Read the pack `name` from `pack_dirs` and check it against this
    /// installation, as at start: also for a pack loaded or replaced while
    /// the kernel runs (FR-PACK-2).
    pub fn load_pack(&self, name: &str) -> Result<Pack, String> {
        if name == ORCHESTRATOR {
            return Err(format!(
                "`{ORCHESTRATOR}` is the orchestrator's name; no pack may take it"
            ));
        }
        if name == LEARNER {
            return Err(format!(
                "`{LEARNER}` is the learner's name; no pack may take it"
            ));
        }
        if name == CHATBOT {
            return Err(format!(
                "`{CHATBOT}` is the chatbot's name; no pack may take it"
            ));
        }
        let (dir, file, hash) = crate::pack::find(&self.pack_dirs, name)?;
        let named = |e: String| format!("pack `{name}`: {}", e.trim_start_matches("config: "));
        let mut roles = file.roles;
        resolve_role_files(&mut roles, &dir).map_err(named)?;
        let deadlines = Deadlines {
            invocation_s: tighten(
                "deadlines.invocation_s",
                file.deadlines.invocation_s,
                self.deadlines.invocation_s,
            )
            .map_err(named)?,
            action_s: tighten(
                "deadlines.action_s",
                file.deadlines.action_s,
                self.deadlines.action_s,
            )
            .map_err(named)?,
            escalation_s: tighten(
                "deadlines.escalation_s",
                file.deadlines.escalation_s,
                self.deadlines.escalation_s,
            )
            .map_err(named)?,
            need_s: tighten(
                "deadlines.need_s",
                file.deadlines.need_s,
                self.deadlines.need_s,
            )
            .map_err(named)?,
        };
        let cap = |key: &str, own: Option<u32>, installation: u32| {
            tighten(key, own.map(u64::from), u64::from(installation)).map(|v| v as u32)
        };
        let pack = Pack {
            name: file.name,
            description: Some(file.description),
            version: format!("{}+{hash}", file.version),
            dir: Some(dir),
            roles,
            criteria: file.criteria,
            limits: file.limits,
            final_review: file.final_review,
            tool_classes: file.tool_classes,
            max_attempts: cap("max_attempts", file.max_attempts, self.max_attempts)
                .map_err(named)?,
            max_invocations_per_goal: cap(
                "max_invocations_per_goal",
                file.max_invocations_per_goal,
                self.max_invocations_per_goal,
            )
            .map_err(named)?,
            max_failed_checks: cap(
                "max_failed_checks",
                file.max_failed_checks,
                self.max_failed_checks,
            )
            .map_err(named)?,
            deadlines,
        };
        self.check_pack(&pack).map_err(named)?;
        Ok(pack)
    }

    /// The pack an event belongs to, if it is loaded.
    pub fn pack(&self, scope: &Scope) -> Option<&Pack> {
        match scope {
            Scope::Pack(name) => self.packs.get(name),
            Scope::Kernel => None,
        }
    }

    /// The services to start: those needed by the adapter of a model some
    /// role uses.
    pub fn needed_services(&self) -> BTreeMap<String, ServiceConfig> {
        let mut out = BTreeMap::new();
        for pack in self.packs.values() {
            out.extend(self.services_of(pack));
        }
        out
    }

    /// The services the roles of one pack need.
    pub fn services_of(&self, pack: &Pack) -> BTreeMap<String, ServiceConfig> {
        let mut out = BTreeMap::new();
        for role in pack.roles.iter().filter(|r| r.handler.is_none()) {
            let adapter = &self.adapters[&self.models[&role.model].adapter];
            for s in &adapter.needs {
                out.insert(s.clone(), self.services[s].clone());
            }
        }
        out
    }

    /// The model a binding runs: its adapter and model id.
    pub fn model_identity(&self, binding: &str) -> (String, String) {
        let b = &self.models[binding];
        (
            b.adapter.clone(),
            b.settings["model"].as_str().unwrap_or(binding).to_owned(),
        )
    }

    /// What holds for the installation, whatever packs it runs.
    fn check(&self) -> Result<(), String> {
        if self.max_attempts == 0
            || self.max_model_calls_per_invocation == 0
            || self.max_invocations_per_goal == 0
            || self.max_failed_checks == 0
            || self.max_parallel == 0
            || self.max_goal_depth == 0
        {
            return Err("config: max_attempts, max_model_calls_per_invocation, \
                        max_invocations_per_goal, max_failed_checks, max_parallel and \
                        max_goal_depth must be at least 1"
                .into());
        }
        self.commit_identity.check()?;
        let mut names = std::collections::BTreeSet::new();
        let mut accounts = std::collections::BTreeSet::new();
        for c in &self.clients {
            if c.name.is_empty()
                || !c
                    .name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
            {
                return Err(format!(
                    "config: client `{}`: a client's name is letters, digits, `-` and `_`",
                    c.name
                ));
            }
            if !names.insert(c.name.as_str()) {
                return Err(format!("config: client `{}` is named twice", c.name));
            }
            // The chatbot acts as a client of this name (D-90): another
            // could pass for it.
            if c.name == CHATBOT {
                return Err(format!(
                    "config: `{CHATBOT}` is the chatbot's name; no model client may take it"
                ));
            }
            if c.account.trim().is_empty() {
                return Err(format!("config: client `{}` names no account", c.name));
            }
            // The account is the credential: two clients on one account
            // could not be told apart (D-56).
            if !accounts.insert(c.account.to_lowercase()) {
                return Err(format!(
                    "config: client `{}` shares its account with another client; each \
                     client needs an account of its own",
                    c.name
                ));
            }
            if c.goals_per_hour == 0 {
                return Err(format!(
                    "config: client `{}`: goals_per_hour must be at least 1",
                    c.name
                ));
            }
        }
        for (name, adapter) in &self.adapters {
            for d in adapter.network.iter().flatten() {
                crate::tools::check_destination(d)
                    .map_err(|e| format!("config: adapter `{name}`: {e}"))?;
            }
            for s in &adapter.needs {
                if !self.services.contains_key(s) {
                    return Err(format!(
                        "config: adapter `{name}` needs service `{s}`, which is not declared"
                    ));
                }
            }
        }
        for (name, binding) in &self.models {
            if !self.adapters.contains_key(&binding.adapter) {
                return Err(format!(
                    "config: model `{name}` names unknown adapter `{}`",
                    binding.adapter
                ));
            }
        }
        Ok(())
    }

    /// Whether the model binding `model` runs on a local adapter (D-108).
    pub fn model_local(&self, model: &str) -> bool {
        self.models
            .get(model)
            .and_then(|b| self.adapters.get(&b.adapter))
            .is_some_and(AdapterConfig::local)
    }

    /// Why a sensitive pack's role may not call `model` (D-108).
    pub fn sensitive_refusal(&self, pack: &str, role: &str, model: &str) -> Option<String> {
        if !self.sensitive_packs.contains(pack) {
            return None;
        }
        let adapter = &self.models.get(model)?.adapter;
        if self.adapters.get(adapter).is_some_and(AdapterConfig::local) {
            return None;
        }
        Some(format!(
            "role `{role}` of sensitive pack `{pack}` (D-108) is bound to `{model}`, whose \
             adapter `{adapter}` is hosted: bind it to a local model"
        ))
    }

    /// What holds for one pack: its roles, criteria and limits.
    fn check_pack(&self, pack: &Pack) -> Result<(), String> {
        Scope::pack(&pack.name).map_err(|e| format!("config: {e}"))?;
        let catalogue = Catalogue::kernel().map_err(|e| e.to_string())?;
        let known: BTreeSet<&str> = catalogue.types().map(|(t, _)| t).collect();
        let mut names = BTreeSet::new();
        for role in &pack.roles {
            let r = &role.name;
            if !names.insert(r.as_str()) {
                return Err(format!("config: role `{r}` is defined twice"));
            }
            match (&role.handler, role.model.is_empty()) {
                (None, true) | (Some(_), false) => {
                    return Err(format!(
                        "config: role `{r}` needs exactly one of `model` and `handler`"
                    ));
                }
                (None, false) if !self.models.contains_key(&role.model) => {
                    return Err(format!(
                        "config: role `{r}` names unknown model `{}`",
                        role.model
                    ));
                }
                (None, false) => {
                    if let Some(e) = self.sensitive_refusal(&pack.name, r, &role.model) {
                        return Err(format!("config: {e}"));
                    }
                }
                _ => {}
            }
            match &role.checks {
                Some(checked) => {
                    if checked == r || !pack.roles.iter().any(|x| &x.name == checked) {
                        return Err(format!(
                            "config: role `{r}` checks `{checked}`, which is not another role"
                        ));
                    }
                    if pack.checkers_of(checked).count() > 1 {
                        return Err(format!(
                            "config: `{checked}` has more than one checker role; further checks \
                             of its work go in `criteria`"
                        ));
                    }
                    if !role.output_schema.is_null() {
                        return Err(format!(
                            "config: role `{r}` is a checker; its output is a verdict, so it \
                             takes no output_schema"
                        ));
                    }
                }
                // A role with no subscriptions is woken only by tasks.
                None if role.subscribes.is_empty() && !pack.roles.iter().any(|x| x.plans) => {
                    return Err(format!("config: role `{r}` subscribes to no events"));
                }
                None => {}
            }
            if role.plans && (role.checks.is_some() || role.subscribes.is_empty()) {
                return Err(format!(
                    "config: planner `{r}` must subscribe to an event and check nothing"
                ));
            }
            for (tool, schema) in &role.tool_arguments {
                if !role.tools.contains(tool) {
                    return Err(format!(
                        "config: role `{r}` has tool_arguments for `{tool}`, which it is not \
                         granted"
                    ));
                }
                jsonschema::options()
                    .with_draft(jsonschema::Draft::Draft202012)
                    .build(schema)
                    .map_err(|e| {
                        format!(
                            "config: role `{r}`: tool_arguments for `{tool}` is not a valid \
                             JSON Schema: {e}"
                        )
                    })?;
            }
            for t in &role.subscribes {
                if !known.contains(t.as_str()) {
                    return Err(format!(
                        "config: role `{r}` subscribes to unknown event type `{t}`"
                    ));
                }
            }
            jsonschema::options()
                .with_draft(jsonschema::Draft::Draft202012)
                .build(&role.work_schema())
                .map_err(|e| {
                    format!("config: role `{r}` output_schema is not a valid JSON Schema: {e}")
                })?;
        }
        for (role, list) in &pack.criteria {
            match pack.role(role) {
                Some(x) if !x.plans && x.checks.is_none() => {}
                _ => {
                    return Err(format!(
                        "config: criteria for `{role}`, which is not a role that does work"
                    ));
                }
            }
            let mut seen = BTreeSet::new();
            for c in list {
                if c.name.is_empty() || !seen.insert(c.name.as_str()) || !c.arguments.is_object() {
                    return Err(format!(
                        "config: each criterion of `{role}` needs its own name and an \
                         arguments object"
                    ));
                }
                if let Some(route) = &c.on_fail {
                    let target = &route.rework;
                    let works = pack
                        .role(target)
                        .is_some_and(|x| !x.plans && x.checks.is_none());
                    if !works || target == role {
                        return Err(format!(
                            "config: criterion `{}` of `{role}` sends its failures to \
                             `{target}`, which must be another role that does work",
                            c.name
                        ));
                    }
                }
            }
        }
        for (key, value) in &pack.limits {
            if crate::policy::only_global(key) {
                return Err(format!(
                    "config: limits: `{key}` is set for the whole installation, not by a pack"
                ));
            }
            crate::policy::check_value(key, value).map_err(|e| format!("config: limits: {e}"))?;
            crate::policy::check_tightens(key, value)
                .map_err(|e| format!("config: limits: {e}"))?;
        }
        for (tool, class) in &pack.tool_classes {
            if *class > 3 {
                return Err(format!(
                    "config: tool_classes: `{tool}` is given class {class}; classes run from 0 \
                     to 3"
                ));
            }
        }
        Ok(())
    }
}

/// A pack's own value for one of the installation's caps: never above it
/// (FR-POL-6), never zero.
fn tighten(key: &str, own: Option<u64>, installation: u64) -> Result<u64, String> {
    match own {
        None => Ok(installation),
        Some(0) => Err(format!("`{key}` must be at least 1")),
        Some(v) if v > installation => Err(format!(
            "`{key}` is {v}, above the installation's {installation}: a pack may only tighten it"
        )),
        Some(v) => Ok(v),
    }
}

/// The version of a pack written in the configuration: a hash of what it
/// defines.
fn inline_version(pack: &Pack) -> String {
    let mut doc = serde_json::json!({
        "roles": pack.roles,
        "criteria": pack.criteria,
        "limits": pack.limits,
        "final_review": pack.final_review,
    });
    if !pack.tool_classes.is_empty() {
        doc["tool_classes"] = serde_json::json!(pack.tool_classes);
    }
    let digest = sha2::Sha256::digest(doc.to_string().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("inline+{hex}")
}

/// Read each role's `instructions_file`, relative to `base`, into its
/// instructions, and place a handler given by a relative path there too.
pub fn resolve_role_files(roles: &mut [RoleConfig], base: &Path) -> Result<(), String> {
    for role in roles {
        if let Some(file) = role.instructions_file.take() {
            if !role.instructions.is_empty() {
                return Err(format!(
                    "config: role `{}` has both `instructions` and `instructions_file`",
                    role.name
                ));
            }
            let path = base.join(&file);
            role.instructions = std::fs::read_to_string(&path)
                .map_err(|e| format!("config: role `{}`: {}: {e}", role.name, path.display()))?;
        }
        if let Some(h) = &role.handler
            && Path::new(h).components().count() > 1
            && Path::new(h).is_relative()
        {
            role.handler = Some(base.join(h).to_string_lossy().into_owned());
        }
    }
    Ok(())
}

/// Where each project's folder is (D-40, D-44, D-82): a project the
/// configuration names by path, else `<projects>/<name>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectFolders {
    /// The projects folder, absolute.
    pub folder: Option<PathBuf>,
    /// Single projects named by path, absolute.
    pub named: BTreeMap<String, PathBuf>,
}

impl ProjectFolders {
    /// The folder of the project `name`, if the installation gives it one.
    pub fn dir(&self, name: &str) -> Option<PathBuf> {
        self.named
            .get(name)
            .cloned()
            .or_else(|| self.folder.as_ref().map(|f| f.join(name)))
    }

    /// Whether `name` is a project the configuration names by path.
    pub fn is_named(&self, name: &str) -> bool {
        self.named.contains_key(name)
    }
}

impl Config {
    /// Where each project's folder is (D-82).
    pub fn project_folders(&self) -> ProjectFolders {
        ProjectFolders {
            folder: self.projects.clone(),
            named: self.project_folders.clone(),
        }
    }
}

#[cfg(test)]
mod schema_tests {
    //! The kernel's schemas as a model provider reads them (#56). A provider
    //! that holds a model to a schema reads it as a grammar: llama.cpp (which
    //! Ollama uses) takes an object that lists its keys and does not state
    //! `additionalProperties` as closed, and the Anthropic adapter closes
    //! every object that lists its keys. The kernel reads the same schema as
    //! standard JSON Schema, where such an object is open.
    use super::*;
    use crate::protocol::human::HumanRequest;
    use serde_json::json;

    /// `schema` read as a grammar reads it: an object that lists its keys is
    /// closed unless it states otherwise, or, if `listed_closes`, whatever it
    /// states.
    fn as_a_grammar_reads_it(schema: &Value, listed_closes: bool) -> Value {
        match schema {
            Value::Object(m) => {
                let mut out: serde_json::Map<String, Value> = m
                    .iter()
                    .map(|(k, v)| (k.clone(), as_a_grammar_reads_it(v, listed_closes)))
                    .collect();
                let listed = m
                    .get("properties")
                    .and_then(Value::as_object)
                    .is_some_and(|p| !p.is_empty());
                if listed && (listed_closes || !m.contains_key("additionalProperties")) {
                    out.insert("additionalProperties".into(), json!(false));
                }
                Value::Object(out)
            }
            Value::Array(xs) => Value::Array(
                xs.iter()
                    .map(|x| as_a_grammar_reads_it(x, listed_closes))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn validator(schema: &Value) -> jsonschema::Validator {
        jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(schema)
            .unwrap_or_else(|e| panic!("{e}: {schema}"))
    }

    /// Every object schema in `schema` that does not state
    /// `additionalProperties`, by its path.
    fn unstated(schema: &Value, at: &str, out: &mut Vec<String>) {
        match schema {
            Value::Object(m) => {
                let is_object =
                    m.contains_key("properties") || m.get("type") == Some(&json!("object"));
                if is_object && !m.contains_key("additionalProperties") {
                    out.push(at.to_owned());
                }
                for (k, v) in m {
                    unstated(v, &format!("{at}/{k}"), out);
                }
            }
            Value::Array(xs) => {
                for (i, x) in xs.iter().enumerate() {
                    unstated(x, &format!("{at}/{i}"), out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn every_object_in_the_kernels_schemas_says_whether_it_takes_other_keys() {
        // Pack fields that state it themselves, so that only the kernel's
        // own objects are judged.
        let fields = json!({ "type": "object",
            "properties": { "path": { "type": "string" } }, "additionalProperties": false });
        let schemas = [
            ("chat", chat_schema()),
            ("routing", routing_schema()),
            ("learning", learning_schema()),
            ("verdict", verdict_schema()),
            ("plan, no fields", plan_schema(&Value::Null)),
            ("plan, an object", plan_schema(&json!({ "type": "object" }))),
            (
                "plan, a required key it does not list",
                plan_schema(&json!({ "type": "object", "required": ["summary"] })),
            ),
            (
                "plan, merged",
                plan_schema(
                    &json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
                ),
            ),
            (
                "plan, kept apart",
                plan_schema(&json!({ "allOf": [fields] })),
            ),
        ];
        let mut missing = Vec::new();
        for (name, s) in &schemas {
            unstated(s, name, &mut missing);
        }
        assert!(
            missing.is_empty(),
            "objects that leave it to the reader: {missing:?}"
        );
    }

    #[test]
    fn a_plan_item_carries_more_than_the_kernels_fields_under_a_grammar() {
        // What the kernel takes, a grammar must let a model write: an item
        // with a key the pack requires without listing it, and one with a
        // key for the role that does it.
        for fields in [
            Value::Null,
            json!({ "type": "object" }),
            json!({ "type": "object", "required": ["summary"] }),
            json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
        ] {
            let s = plan_schema(&fields);
            let item = json!({ "items": [
                { "id": "a", "role": "r", "brief": "b", "summary": "s", "size": "A4" }
            ] });
            assert!(
                validator(&s).is_valid(&item),
                "the kernel's reading: {fields}"
            );
            assert!(
                validator(&as_a_grammar_reads_it(&s, false)).is_valid(&item),
                "a grammar's: {fields}"
            );
        }
    }

    /// One reply of the chatbot's, with one request.
    fn with(request: &Value) -> Value {
        json!({ "reply": "Here it comes.", "requests": [request] })
    }

    #[test]
    fn each_operation_the_chatbot_is_offered_carries_its_fields_under_a_grammar() {
        let goal = "0192e8a4-6c2b-7d3e-9f10-1a2b3c4d5e6f";
        let offered = [
            json!({ "op": "submit_goal", "description": "Write a haiku", "pack": "notes", "project": "site" }),
            json!({ "op": "submit_goal", "description": "Write a haiku" }),
            json!({ "op": "cancel_goal", "goal": goal, "reason": "changed my mind" }),
            json!({ "op": "answer", "escalation": goal, "answer": "blue" }),
            json!({ "op": "engage_kill_switch", "reason": "stop" }),
            json!({ "op": "status" }),
            json!({ "op": "goal_result", "goal": goal }),
        ];
        // What a model could hand in under the bug: an operation without the
        // fields it needs.
        let bare = [
            json!({ "op": "submit_goal" }),
            json!({ "op": "cancel_goal", "goal": goal }),
            json!({ "op": "answer", "escalation": goal }),
            json!({ "op": "engage_kill_switch" }),
            json!({ "op": "goal_result" }),
        ];
        for listed_closes in [false, true] {
            let read = validator(&as_a_grammar_reads_it(&chat_schema(), listed_closes));
            for r in &offered {
                assert!(read.is_valid(&with(r)), "{listed_closes}: {r}");
                // And the kernel takes it for the operation it names.
                serde_json::from_value::<HumanRequest>(r.clone())
                    .unwrap_or_else(|e| panic!("{r}: {e}"));
            }
            for r in &bare {
                assert!(!read.is_valid(&with(r)), "{listed_closes}: {r}");
            }
        }
    }

    #[test]
    fn any_other_operation_reaches_the_kernel_to_be_refused() {
        // D-57 keeps these from the chatbot; the kernel must still be asked,
        // so that it refuses and logs them (FR-BOT-2).
        let forbidden = [
            json!({ "op": "set_policy", "key": "threshold", "value": 3, "pack": "notes" }),
            json!({ "op": "load_pack", "name": "notes" }),
            json!({ "op": "undo", "action": "a" }),
            json!({ "op": "release_kill_switch", "reason": "go on" }),
            json!({ "op": "say", "text": "hello" }),
        ];
        let standard = validator(&chat_schema());
        for r in &forbidden {
            assert!(standard.is_valid(&with(r)), "{r}");
        }
        // Held to a schema that closes every listed object, a model can
        // still name each of them.
        let closed = validator(&as_a_grammar_reads_it(&chat_schema(), true));
        for op in [
            "set_policy",
            "load_pack",
            "undo",
            "release_kill_switch",
            "say",
            "packs",
        ] {
            assert!(closed.is_valid(&with(&json!({ "op": op }))), "{op}");
        }
        // A name the kernel does not know is not an operation.
        assert!(!standard.is_valid(&with(&json!({ "op": "approve_everything" }))));
    }
}
