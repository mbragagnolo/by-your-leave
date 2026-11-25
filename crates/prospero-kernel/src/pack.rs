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
//!   "final_review": true }
//! ```
//!
//! Roles name model bindings, tools and skills; the installation defines
//! those (`config.rs`). Instruction files and handler programs are relative
//! to the pack folder. The kernel knows nothing of what a pack is about
//! (invariant 12): everything it does with one comes from these fields.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::config::{Config, Criterion, RoleConfig, resolve_role_files};

/// Version of the pack file format.
pub const PACK_FORMAT: u64 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackFile {
    format: u64,
    name: String,
    version: String,
    description: String,
    roles: Vec<RoleConfig>,
    #[serde(default)]
    criteria: BTreeMap<String, Vec<Criterion>>,
    #[serde(default)]
    limits: BTreeMap<String, Value>,
    #[serde(default)]
    final_review: bool,
}

/// Find the pack `config.pack` names in `config.pack_dirs` and take its part
/// of the configuration from it.
pub fn load_into(config: &mut Config) -> Result<(), String> {
    let mut found: Vec<(PathBuf, PackFile)> = Vec::new();
    for dir in &config.pack_dirs {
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
            if pack.name == config.pack {
                found.push((folder, pack));
            }
        }
    }
    let (dir, pack) = match found.len() {
        1 => found.pop().unwrap(),
        0 => {
            return Err(format!(
                "config: no pack named `{}` in the pack folders",
                config.pack
            ));
        }
        _ => return Err(format!("config: pack `{}` is found twice", config.pack)),
    };
    if pack.version.is_empty() || pack.description.trim().is_empty() {
        return Err(format!(
            "pack `{}`: `version` and `description` must not be empty",
            pack.name
        ));
    }
    let hash = crate::skills::folder_hash(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut roles = pack.roles;
    resolve_role_files(&mut roles, &dir)?;
    config.roles = roles;
    config.criteria = pack.criteria;
    config.limits = pack.limits;
    config.final_review = pack.final_review;
    config.description = Some(pack.description);
    config.pack_version = Some(format!("{}+{hash}", pack.version));
    config.pack_dir = Some(dir);
    Ok(())
}
