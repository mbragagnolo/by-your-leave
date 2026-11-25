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
    /// (FR-ROLE-4). Provisional default until Q-6 is answered (M4).
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    /// Model calls one invocation may make.
    #[serde(default = "default_max_model_calls")]
    pub max_model_calls_per_invocation: u32,
    /// Role invocations one goal may take, counting every step and retry,
    /// before it fails. Provisional until budgets exist (M4, B-28).
    #[serde(default = "default_max_invocations_per_goal")]
    pub max_invocations_per_goal: u32,
    /// Model adapters by name. `command` is a path, or a file name looked up
    /// in the kernel's adapter directory.
    pub adapters: BTreeMap<String, AdapterConfig>,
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
#[serde(deny_unknown_fields)]
pub struct AdapterConfig {
    pub command: String,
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
    pub subscribes: Vec<String>,
    /// Name of a model binding.
    pub model: String,
    pub instructions: String,
    /// JSON Schema every proposal must match.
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

    fn check(&self) -> Result<(), String> {
        Scope::pack(&self.pack).map_err(|e| format!("config: {e}"))?;
        if self.max_attempts == 0
            || self.max_model_calls_per_invocation == 0
            || self.max_invocations_per_goal == 0
        {
            return Err("config: max_attempts, max_model_calls_per_invocation and \
                        max_invocations_per_goal must be at least 1"
                .into());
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
            if role.subscribes.is_empty() {
                return Err(format!("config: role `{r}` subscribes to no events"));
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
                .build(&role.output_schema)
                .map_err(|e| {
                    format!("config: role `{r}` output_schema is not a valid JSON Schema: {e}")
                })?;
        }
        Ok(())
    }
}
