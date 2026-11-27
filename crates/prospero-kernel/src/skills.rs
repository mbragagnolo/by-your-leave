//! The skill library (FR-SKL-1, D-41). A skill is knowledge: instructions and
//! reference material for doing a kind of work well. It is a folder in one of
//! the configured `skill_dirs`, in the `SKILL.md` format:
//!
//! ```text
//! my-skill/
//!   SKILL.md        front matter (`name`, `description`), then the instructions
//!   reference/...   optional files the instructions refer to
//!   scripts/...     optional programs; they run only as registered tools
//!   tool.json       optional: declares those scripts as tools (FR-TOOL-4)
//! ```
//!
//! A skill's version is the hash of everything in its folder, so any change
//! is a new version. A skill grants no tool (FR-SKL-3): a script in it is
//! declared in its `tool.json`, registered like any tool, and usable only by
//! roles the pack grants it to.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// The largest skill file a role may load.
pub const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// First 16 hex digits of the hash of the folder's contents.
    pub version: String,
    /// The instructions: `SKILL.md` after its front matter.
    pub body: String,
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub skills: BTreeMap<String, Skill>,
}

impl Library {
    /// Every folder holding a `SKILL.md` in `dirs`, the folder itself or one
    /// level below.
    pub fn load(dirs: &[PathBuf]) -> Result<Self, String> {
        let mut lib = Library::default();
        for dir in dirs {
            let mut folders = Vec::new();
            if dir.join("SKILL.md").is_file() {
                folders.push(dir.clone());
            }
            let entries = std::fs::read_dir(dir)
                .map_err(|e| format!("skill folder {}: {e}", dir.display()))?;
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("SKILL.md").is_file())
                .collect();
            subdirs.sort();
            folders.extend(subdirs);
            for folder in folders {
                let skill = read_skill(&folder)?;
                if lib.skills.contains_key(&skill.name) {
                    return Err(format!("skill `{}` is defined twice", skill.name));
                }
                lib.skills.insert(skill.name.clone(), skill);
            }
        }
        Ok(lib)
    }

    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    /// What a role asked for: `name` for the instructions, or `name/path` for
    /// one file of the skill. Returns the skill, the file (if any) and the text.
    pub fn read(&self, request: &str) -> Result<(&Skill, Option<String>, String), String> {
        let (name, file) = match request.split_once('/') {
            Some((n, f)) => (n, Some(f)),
            None => (request, None),
        };
        let skill = self
            .get(name)
            .ok_or_else(|| format!("there is no skill `{name}`"))?;
        let Some(file) = file else {
            return Ok((skill, None, skill.body.clone()));
        };
        let rel = Path::new(file);
        if file.is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(format!("`{file}` is not a file inside skill `{name}`"));
        }
        let path = skill.dir.join(rel);
        let meta =
            std::fs::metadata(&path).map_err(|_| format!("skill `{name}` has no file `{file}`"))?;
        if !meta.is_file() || meta.len() > MAX_SKILL_FILE_BYTES {
            return Err(format!(
                "`{file}` in skill `{name}` is not a file of at most {MAX_SKILL_FILE_BYTES} bytes"
            ));
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|_| format!("`{file}` in skill `{name}` is not text"))?;
        Ok((skill, Some(file.replace('\\', "/")), text))
    }
}

impl Library {
    /// The whole text of one file of a skill, `SKILL.md` with its front
    /// matter included.
    pub fn raw(&self, name: &str, file: &str) -> Result<String, String> {
        if file == "SKILL.md" {
            let skill = self
                .get(name)
                .ok_or_else(|| format!("there is no skill `{name}`"))?;
            let path = skill.dir.join("SKILL.md");
            return std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()));
        }
        self.read(&format!("{name}/{file}"))
            .map(|(_, _, text)| text)
    }
}

/// A `SKILL.md`: its name, description and instructions.
pub fn parse_skill_md(text: &str) -> Result<(String, String, String), String> {
    let (front, body) = split_front_matter(text).ok_or("no front matter")?;
    let field = |key: &str| -> Result<String, String> {
        front
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim() == key).then(|| unquote(v.trim()))
            })
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("front matter needs `{key}`"))
    };
    Ok((
        field("name")?,
        field("description")?,
        body.trim_start_matches(['\r', '\n']).to_owned(),
    ))
}

/// Whether `file` names a file inside a skill's folder: a relative path
/// with no `..`, root or drive.
pub fn plain_file(file: &str) -> bool {
    !file.is_empty()
        && Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn read_skill(dir: &Path) -> Result<Skill, String> {
    let path = dir.join("SKILL.md");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (name, description, body) =
        parse_skill_md(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Skill {
        name,
        description,
        version: folder_hash(dir).map_err(|e| format!("{}: {e}", dir.display()))?,
        body,
        dir: dir.to_owned(),
    })
}

/// `---` front matter `---` body.
fn split_front_matter(text: &str) -> Option<(&str, &str)> {
    let rest = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))?;
    let end = rest.find("\n---")?;
    let front = &rest[..end];
    let after = &rest[end + 4..];
    Some((front, after))
}

/// A front-matter value: plain, or in double quotes with `\"` and `\\`.
fn unquote(v: &str) -> String {
    match v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => v.to_owned(),
    }
}

/// The first 16 hex digits of a hash over every file in `dir`: each file's
/// path relative to `dir` (with `/`), then its bytes, in path order.
pub fn folder_hash(dir: &Path) -> std::io::Result<String> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    files.sort();
    let mut h = Sha256::new();
    for (rel, path) in files {
        let bytes = std::fs::read(&path)?;
        h.update((rel.len() as u64).to_le_bytes());
        h.update(rel.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    Ok(h.finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn a_skill_loads_with_its_files_and_a_version_that_follows_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        let s = dir.path().join("style");
        write(
            &s,
            "SKILL.md",
            "---\nname: style\ndescription: \"How to \\\"write\\\" notes\"\n---\n\n# Style\nBe brief.\n",
        );
        write(&s, "reference/words.md", "Use short words.");
        let lib = Library::load(&[dir.path().to_owned()]).unwrap();
        let skill = lib.get("style").unwrap();
        assert_eq!(skill.description, "How to \"write\" notes");
        assert_eq!(skill.body, "# Style\nBe brief.\n");
        let (_, file, text) = lib.read("style/reference/words.md").unwrap();
        assert_eq!(file.as_deref(), Some("reference/words.md"));
        assert_eq!(text, "Use short words.");
        for bad in [
            "style/../style/SKILL.md",
            "style/",
            "style/missing.md",
            "other",
        ] {
            assert!(lib.read(bad).is_err(), "{bad}");
        }

        let v1 = skill.version.clone();
        write(&s, "reference/words.md", "Use shorter words.");
        let lib = Library::load(&[dir.path().to_owned()]).unwrap();
        assert_ne!(lib.get("style").unwrap().version, v1);
    }

    #[test]
    fn a_skill_without_front_matter_or_a_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("a"), "SKILL.md", "# no front matter\n");
        assert!(Library::load(&[dir.path().to_owned()]).is_err());
        let dir = tempfile::tempdir().unwrap();
        write(
            &dir.path().join("a"),
            "SKILL.md",
            "---\ndescription: d\n---\nx",
        );
        assert!(Library::load(&[dir.path().to_owned()]).is_err());
    }
}
