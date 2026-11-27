//! Domain packs as plain files (FR-PACK-1, D-38). A pack is a folder in one
//! of the configured `pack_dirs`, holding a `pack.json`:
//!
//! ```json
//! { "format": 1, "name": "notes", "version": "0.1.0",
//!   "description": "What goals this pack takes",
//!   "roles": [ { "name": "writer", "model": "writer-model",
//!                "instructions_file": "roles/writer.md", ... } ],
//!   "criteria": { "writer": [ { "name": "length", "tool": "notes.length",
//!                               "arguments": { "max_words": 200 } } ] },
//!   "limits": { "threshold": 2, "cumulative.notes.write": 20000 },
//!   "tool_classes": { "notes.publish": 2 },
//!   "max_invocations_per_goal": 8,
//!   "deadlines": { "invocation_s": 300 },
//!   "final_review": true }
//! ```
//!
//! Roles name model bindings, tools and skills; the installation defines
//! those (`config.rs`). Instruction files and handler programs are relative
//! to the pack folder. A pack may only make things stricter for itself
//! (FR-POL-6): its `limits` only tighten the kernel's defaults, its
//! `tool_classes` only raise a tool's declared class, and its caps
//! (`max_attempts`, `max_invocations_per_goal`, `max_failed_checks`,
//! `deadlines`) only lower the installation's. The kernel knows nothing of
//! what a pack is about (invariant 12): everything it does with one comes
//! from these fields.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::{Criterion, RoleConfig};

/// Version of the pack file format.
pub const PACK_FORMAT: u64 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    pub format: u64,
    pub name: String,
    pub version: String,
    pub description: String,
    pub roles: Vec<RoleConfig>,
    #[serde(default)]
    pub criteria: BTreeMap<String, Vec<Criterion>>,
    #[serde(default)]
    pub limits: BTreeMap<String, Value>,
    #[serde(default)]
    pub final_review: bool,
    #[serde(default)]
    pub tool_classes: BTreeMap<String, u8>,
    #[serde(default)]
    pub max_attempts: Option<u32>,
    #[serde(default)]
    pub max_invocations_per_goal: Option<u32>,
    #[serde(default)]
    pub max_failed_checks: Option<u32>,
    #[serde(default)]
    pub deadlines: PackDeadlines,
}

/// Deadlines a pack shortens for itself; the rest are the installation's.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackDeadlines {
    pub invocation_s: Option<u64>,
    pub action_s: Option<u64>,
    pub escalation_s: Option<u64>,
    pub need_s: Option<u64>,
}

/// Find the pack `name` in `dirs`: its folder, its file and a hash of the
/// folder's contents.
pub fn find(dirs: &[PathBuf], name: &str) -> Result<(PathBuf, PackFile, String), String> {
    let mut found: Vec<(PathBuf, PackFile)> = Vec::new();
    for dir in dirs {
        let mut folders = Vec::new();
        if dir.join("pack.json").is_file() {
            folders.push(dir.clone());
        }
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("pack folder {}: {e}", dir.display()))?;
        let mut subdirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("pack.json").is_file())
            .collect();
        subdirs.sort();
        folders.extend(subdirs);
        for folder in folders {
            let path = folder.join("pack.json");
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let pack: PackFile =
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            if pack.format != PACK_FORMAT {
                return Err(format!(
                    "{}: pack format {} is not supported",
                    path.display(),
                    pack.format
                ));
            }
            if pack.name == name {
                found.push((folder, pack));
            }
        }
    }
    let (dir, pack) = match found.len() {
        1 => found.pop().unwrap(),
        0 => {
            return Err(format!(
                "config: no pack named `{name}` in the pack folders"
            ));
        }
        _ => return Err(format!("config: pack `{name}` is found twice")),
    };
    if pack.version.is_empty() || pack.description.trim().is_empty() {
        return Err(format!(
            "pack `{}`: `version` and `description` must not be empty",
            pack.name
        ));
    }
    let hash = crate::skills::folder_hash(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok((dir, pack, hash))
}
