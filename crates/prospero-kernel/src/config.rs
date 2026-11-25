//! Kernel configuration: roles, model bindings and model adapters, defined by
//! configuration alone (FR-ROLE-1, FR-MOD-4). One JSON file.
//!
//! The pack format arrives in M5. Until then this file names the pack its
//! roles run under, so every event still carries a pack (FR-PACK-3).

use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::log::{Catalogue, Scope};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub pack: String,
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
    pub roles: Vec<RoleConfig>,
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
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input_micros_per_mtok: u64,
    pub output_micros_per_mtok: u64,
}

impl Price {
    pub fn cost_micros(&self, input_tokens: u64, output_tokens: u64) -> u64 {
        let total = u128::from(input_tokens) * u128::from(self.input_micros_per_mtok)
            + u128::from(output_tokens) * u128::from(self.output_micros_per_mtok);
        u64::try_from(total.div_ceil(1_000_000)).unwrap_or(u64::MAX)
    }
}

#[derive(Debug, Clone, Deserialize)]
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
    /// Name of a model binding.
    pub model: String,
    pub instructions: String,
    /// JSON Schema every work product must match. A checker's is fixed:
    /// `VERDICT_SCHEMA`.
    #[serde(default)]
    pub output_schema: Value,
    /// Tools this role may propose actions with. Checked against the registry
    /// when the kernel opens.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Skill references. None exist before M5.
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

impl RoleConfig {
    /// The schema this role's work must match.
    pub fn work_schema(&self) -> Value {
        if self.checks.is_some() {
            verdict_schema()
        } else {
            self.output_schema.clone()
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read config {}: {e}", path.display()))?;
        let mut config = Self::parse(&text)?;
        let base = path.parent().unwrap_or(Path::new("."));
        for dir in &mut config.tool_dirs {
            if dir.is_relative() {
                *dir = base.join(&*dir);
            }
        }
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Config = serde_json::from_str(text).map_err(|e| format!("config: {e}"))?;
        config.check()?;
        Ok(config)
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
        for role in &self.roles {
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
        {
            return Err("config: max_attempts, max_model_calls_per_invocation, \
                        max_invocations_per_goal and max_failed_checks must be at least 1"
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
            if !self.models.contains_key(&role.model) {
                return Err(format!(
                    "config: role `{r}` names unknown model `{}`",
                    role.model
                ));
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
                            "config: `{checked}` has more than one checker; one per role until \
                             check criteria arrive (M5)"
                        ));
                    }
                    if !role.output_schema.is_null() {
                        return Err(format!(
                            "config: role `{r}` is a checker; its output is a verdict, so it \
                             takes no output_schema"
                        ));
                    }
                }
                None if role.subscribes.is_empty() => {
                    return Err(format!("config: role `{r}` subscribes to no events"));
                }
                None => {}
            }
            for t in &role.subscribes {
                if !known.contains(t.as_str()) {
                    return Err(format!(
                        "config: role `{r}` subscribes to unknown event type `{t}`"
                    ));
                }
            }
            if !role.skills.is_empty() {
                return Err(format!(
                    "config: role `{r}` references skills, which arrive in M5"
                ));
            }
            jsonschema::options()
                .with_draft(jsonschema::Draft::Draft202012)
                .build(&role.work_schema())
                .map_err(|e| {
                    format!("config: role `{r}` output_schema is not a valid JSON Schema: {e}")
                })?;
        }
        Ok(())
    }
}
