//! Kernel configuration: roles, model bindings and model adapters, defined by
//! configuration alone (FR-ROLE-1, FR-MOD-4). One JSON file.
//!
//! The file names the pack the kernel runs. The pack's own part (its roles,
//! check criteria, default limits) comes from a pack folder found in
//! `pack_dirs` (`pack.rs`, D-38), or is written in this file directly, as the
//! tests do. Model bindings, adapters, services and the folders of tools and
//! skills belong to the installation, not to a pack, and stay here.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::log::{Catalogue, Scope};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub pack: String,
    /// What the pack is for: its capability descriptor (FR-PACK-1).
    #[serde(default)]
    pub description: Option<String>,
    /// Folders holding pack folders (D-38). Used when `roles` is not given
    /// here. Relative paths are relative to the configuration file.
    #[serde(default)]
    pub pack_dirs: Vec<PathBuf>,
    /// Folders holding skills (`skills.rs`, D-41).
    #[serde(default)]
    pub skill_dirs: Vec<PathBuf>,
    /// Deterministic check criteria per role (FR-PACK-5): tool calls the
    /// kernel makes on that role's work, in order, before any model checker.
    #[serde(default)]
    pub criteria: BTreeMap<String, Vec<Criterion>>,
    /// The pack's default limits: policy keys and values (FR-POL-4). They may
    /// only be stricter than the kernel's defaults; only the human loosens.
    #[serde(default)]
    pub limits: BTreeMap<String, Value>,
    /// The folder the pack was loaded from, and its version. Set by the loader.
    #[serde(skip)]
    pub pack_dir: Option<PathBuf>,
    #[serde(skip)]
    pub pack_version: Option<String>,
    /// How many times a role is invoked for one trigger before the goal fails
    /// (FR-ROLE-4).
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    /// Model calls one invocation may make.
    #[serde(default = "default_max_model_calls")]
    pub max_model_calls_per_invocation: u32,
    /// Role invocations one goal may take, counting every step and retry,
    /// before it fails. Provisional until budgets exist (M4, B-28).
    #[serde(default = "default_max_invocations_per_goal")]
    pub max_invocations_per_goal: u32,
    /// Failed checks before the work goes to the human (D-36).
    #[serde(default = "default_max_failed_checks")]
    pub max_failed_checks: u32,
    /// Role invocations that may run at once (D-43). More wait their turn.
    #[serde(default = "default_max_parallel")]
    pub max_parallel: u32,
    /// Pass a goal's finished result to the human for a last review before
    /// it is completed.
    #[serde(default)]
    pub final_review: bool,
    /// Deadlines, in seconds. Each becomes a timer from the clock (FR-DSP-3).
    #[serde(default)]
    pub deadlines: Deadlines,
    /// Model adapters by name. `command` is a path, or a file name looked up
    /// in the kernel's adapter directory.
    pub adapters: BTreeMap<String, AdapterConfig>,
    /// Background services adapters may need (D-37).
    #[serde(default)]
    pub services: BTreeMap<String, ServiceConfig>,
    pub models: BTreeMap<String, ModelBinding>,
    /// Folders holding tool declarations (`tools.rs`). Relative paths are
    /// relative to the configuration file.
    #[serde(default)]
    pub tool_dirs: Vec<PathBuf>,
    /// Settings passed to each tool adapter, by adapter name. Never a
    /// credential: adapters hold their own (FR-TOOL-3).
    #[serde(default)]
    pub tool_settings: BTreeMap<String, Value>,
    /// The folder projects live in (D-40, D-44): each goal's project is the
    /// folder `<projects>/<project>`, which every tool call carries as
    /// `project_dir`. Absolute. Without it, tools get no project folder.
    #[serde(default)]
    pub projects: Option<PathBuf>,
    /// For each adapter that runs in the tool sandbox, by adapter name, the
    /// container image it runs in (D-44). Images belong to the installation,
    /// not to a pack, and are built or pulled by it: the kernel never fetches.
    #[serde(default)]
    pub tool_sandbox: BTreeMap<String, ToolSandboxConfig>,
    #[serde(default)]
    pub roles: Vec<RoleConfig>,
}

/// How one adapter runs in the tool sandbox (D-44).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSandboxConfig {
    /// A Linux image holding a shell and what the adapter needs (D-44).
    pub image: String,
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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Deadlines {
    /// A role invocation, model calls included, must end within this.
    pub invocation_s: u64,
    /// A tool must finish an action within this.
    pub action_s: u64,
    /// An escalation not answered within this is rejected (D-36).
    pub escalation_s: u64,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            invocation_s: 15 * 60,
            action_s: 10 * 60,
            escalation_s: 24 * 60 * 60,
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
    /// Skills this role may load (FR-SKL-1), by name. A skill grants no tool.
    #[serde(default)]
    pub skills: Vec<String>,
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
        "required": ["id", "role", "brief"]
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
        if self.checks.is_some() {
            verdict_schema()
        } else if self.plans {
            plan_schema(&self.output_schema)
        } else {
            self.output_schema.clone()
        }
    }
}

impl Config {
    /// Read the configuration file and, unless it defines the roles itself,
    /// the pack it names from `pack_dirs`.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        let mut config: Config = serde_json::from_str(&text).map_err(|e| format!("config: {e}"))?;
        let base = path.parent().unwrap_or(Path::new("."));
        for dir in config
            .tool_dirs
            .iter_mut()
            .chain(config.pack_dirs.iter_mut())
            .chain(config.skill_dirs.iter_mut())
        {
            if dir.is_relative() {
                *dir = base.join(&*dir);
            }
        }
        if config.roles.is_empty() && !config.pack_dirs.is_empty() {
            crate::pack::load_into(&mut config)?;
        } else {
            resolve_role_files(&mut config.roles, base)?;
        }
        config.check()?;
        Ok(config)
    }

    /// A configuration given as text, with its roles in it. Instruction
    /// files are relative to the working folder.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config: Config = serde_json::from_str(text).map_err(|e| format!("config: {e}"))?;
        resolve_role_files(&mut config.roles, Path::new("."))?;
        config.check()?;
        Ok(config)
    }

    /// The pack's version: the loader's for a pack folder; for roles written
    /// in the configuration, a hash of what they define.
    pub fn pack_version(&self) -> String {
        if let Some(v) = &self.pack_version {
            return v.clone();
        }
        let doc = serde_json::json!({
            "roles": self.roles,
            "criteria": self.criteria,
            "limits": self.limits,
            "final_review": self.final_review,
        });
        let digest = sha2::Sha256::digest(doc.to_string().as_bytes());
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("inline+{hex}")
    }

    pub fn scope(&self) -> Scope {
        Scope::pack(&self.pack).expect("checked at load")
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

    /// The services to start: those needed by the adapter of a model some
    /// role uses.
    pub fn needed_services(&self) -> BTreeMap<String, ServiceConfig> {
        let mut out = BTreeMap::new();
        for role in self.roles.iter().filter(|r| r.handler.is_none()) {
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

    fn check(&self) -> Result<(), String> {
        Scope::pack(&self.pack).map_err(|e| format!("config: {e}"))?;
        if self.max_attempts == 0
            || self.max_model_calls_per_invocation == 0
            || self.max_invocations_per_goal == 0
            || self.max_failed_checks == 0
            || self.max_parallel == 0
        {
            return Err("config: max_attempts, max_model_calls_per_invocation, \
                        max_invocations_per_goal, max_failed_checks and max_parallel must be \
                        at least 1"
                .into());
        }
        for (name, adapter) in &self.adapters {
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
        let catalogue = Catalogue::kernel().map_err(|e| e.to_string())?;
        let known: BTreeSet<&str> = catalogue.types().map(|(t, _)| t).collect();
        let mut names = BTreeSet::new();
        for role in &self.roles {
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
                _ => {}
            }
            match &role.checks {
                Some(checked) => {
                    if checked == r || !self.roles.iter().any(|x| &x.name == checked) {
                        return Err(format!(
                            "config: role `{r}` checks `{checked}`, which is not another role"
                        ));
                    }
                    if self.checkers_of(checked).count() > 1 {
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
                None if role.subscribes.is_empty() && !self.roles.iter().any(|x| x.plans) => {
                    return Err(format!("config: role `{r}` subscribes to no events"));
                }
                None => {}
            }
            if role.plans && (role.checks.is_some() || role.subscribes.is_empty()) {
                return Err(format!(
                    "config: planner `{r}` must subscribe to an event and check nothing"
                ));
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
        for (role, list) in &self.criteria {
            match self.role(role) {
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
                    let works = self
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
        for (key, value) in &self.limits {
            crate::policy::check_value(key, value).map_err(|e| format!("config: limits: {e}"))?;
            crate::policy::check_tightens(key, value)
                .map_err(|e| format!("config: limits: {e}"))?;
        }
        Ok(())
    }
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
