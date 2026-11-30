//! The tool registry (FR-TOOL-2, D-9, D-33). Tools are declared in files, in
//! folders named in configuration, never in kernel code (invariant 12). Each
//! folder holds a `tool.json` for one adapter, which may offer several tools:
//!
//! ```json
//! { "format": 1, "adapter": "example", "version": "1.0.0",
//!   "command": "example-adapter",
//!   "tools": [ { "name": "example.read", "description": "...",
//!                "input_schema": { ... }, "class": 0, "class_from_arguments": false,
//!                "undo": null, "undo_window_s": null,
//!                "cost_estimate_micros": 0, "simulator": false } ] }
//! ```
//!
//! `undo`: what undoing an action does, in a few words, or null if the
//! adapter cannot. With it, the adapter takes the `undo` operation, which the
//! human may ask for within `undo_window_s` of the action (FR-ACT-8).
//! `simulator`: the adapter takes the `simulate` operation (FR-ACT-9).
//! `args`, optional: arguments the adapter's command is started with, such
//! as the script an interpreter runs (FR-TOOL-4).
//! `sandbox`, optional: `true` runs the adapter in the tool sandbox (D-44),
//! for an adapter that runs code a role wrote: a Linux container, in the
//! image the installation names for it (`tool_sandbox`), with no network. It
//! sees its own folder at `/tool` (read-only, its working folder) and the
//! goal's project at `/project`, and nothing else. `command` and `args` are
//! then run inside the image, as written. Absent or `false`, the adapter runs
//! as the user, as before.
//!
//! `network`, optional: the network destinations the adapter reaches, each
//! as `host:port` (P-28, D-77). An adapter is fully trusted code: it runs
//! outside every sandbox, as the user, and the kernel records and shows the
//! declaration without enforcing it. `[]` declares no network; left out, the
//! adapter's network is "not declared". A sandboxed adapter has no network
//! (D-44), so it may declare only `[]`.
//!
//! Every field must be present (null where it does not apply), except `class`:
//! a tool without one is undeclared and always class 3 (FR-ACT-4). With
//! `class_from_arguments`, the adapter is asked to classify each action, and
//! its answer can only raise the declared class.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Version of the declaration format (D-33).
pub const DECLARATION_FORMAT: u64 = 1;

/// Required on every tool. `class` is deliberately not among them.
const TOOL_FIELDS: [&str; 8] = [
    "name",
    "description",
    "input_schema",
    "class_from_arguments",
    "undo",
    "undo_window_s",
    "cost_estimate_micros",
    "simulator",
];

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDecl {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// The declared class. `None`: undeclared, always class 3.
    pub class: Option<u8>,
    pub class_from_arguments: bool,
    pub undo: Option<String>,
    pub undo_window_s: Option<u64>,
    pub cost_estimate_micros: Option<u64>,
    pub simulator: bool,
    pub adapter: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdapterDecl {
    pub name: String,
    pub version: String,
    pub command: PathBuf,
    /// Arguments the command is started with.
    pub args: Vec<String>,
    /// The folder of the declaration, where the command runs.
    pub dir: PathBuf,
    /// Runs in the tool sandbox (D-44).
    pub sandbox: bool,
    /// The command as declared: what a sandboxed adapter runs in its image.
    pub raw_command: String,
    /// The network destinations it declares (D-77); `None`: not declared.
    pub network: Option<Vec<String>>,
    /// It gets its project's supply folder on each call that names a
    /// project (D-83).
    pub supply: bool,
}

/// Read a `network` declaration (D-77): absent or null is "not declared",
/// otherwise a list of `host:port` destinations.
pub fn parse_network(v: &Value) -> Result<Option<Vec<String>>, String> {
    let list = match v {
        Value::Null => return Ok(None),
        Value::Array(a) => a,
        _ => return Err("`network` must be a list of `host:port` destinations".into()),
    };
    let mut out = Vec::new();
    for d in list {
        let d = d
            .as_str()
            .ok_or("`network` must be a list of `host:port` destinations")?;
        check_destination(d)?;
        out.push(d.to_owned());
    }
    Ok(Some(out))
}

/// One declared destination: a host name, an IPv4 address or a bracketed
/// IPv6 address, then `:` and a port from 1 to 65535. No scheme, no path.
pub fn check_destination(d: &str) -> Result<(), String> {
    let bad = || {
        format!("`network`: `{d}` is not a `host:port` destination, such as `api.example.com:443`")
    };
    let (host, port) = d.rsplit_once(':').ok_or_else(bad)?;
    let port_ok = port.parse::<u16>().is_ok_and(|p| p > 0) && !port.starts_with('+');
    let host_ok = if let Some(inner) = host.strip_prefix('[') {
        inner
            .strip_suffix(']')
            .is_some_and(|ip| ip.parse::<std::net::Ipv6Addr>().is_ok())
    } else {
        !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            && !host.starts_with(['.', '-'])
            && !host.ends_with(['.', '-'])
    };
    if host_ok && port_ok {
        Ok(())
    } else {
        Err(bad())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub tools: BTreeMap<String, ToolDecl>,
    pub adapters: BTreeMap<String, AdapterDecl>,
}

impl Registry {
    /// Read every `tool.json` in `dirs`: in the folder itself or one level
    /// below. `adapter_dir` is where a bare command name is looked up.
    pub fn load(dirs: &[PathBuf], adapter_dir: &Path) -> Result<Self, String> {
        let mut reg = Registry::default();
        for dir in dirs {
            let mut files = Vec::new();
            if dir.join("tool.json").is_file() {
                files.push(dir.join("tool.json"));
            }
            let entries = std::fs::read_dir(dir)
                .map_err(|e| format!("tool folder {}: {e}", dir.display()))?;
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.join("tool.json").is_file())
                .collect();
            subdirs.sort();
            files.extend(subdirs.into_iter().map(|p| p.join("tool.json")));
            for file in files {
                reg.add_file(&file, adapter_dir)?;
            }
        }
        Ok(reg)
    }

    fn add_file(&mut self, file: &Path, adapter_dir: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let doc: Value =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        let base = file.parent().unwrap_or(Path::new("."));
        self.add(&doc, base, adapter_dir)
            .map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Register one declaration document. Fails on any missing field
    /// (FR-TOOL-2), except a tool's class.
    pub fn add(&mut self, doc: &Value, base: &Path, adapter_dir: &Path) -> Result<(), String> {
        match doc["format"].as_u64() {
            Some(DECLARATION_FORMAT) => {}
            Some(f) => return Err(format!("declaration format {f} is not supported")),
            None => return Err("missing field `format`".into()),
        }
        let text = |k: &str| {
            doc[k]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or(format!("missing field `{k}`"))
        };
        let adapter = text("adapter")?;
        let version = text("version")?;
        let command = text("command")?;
        let args = match &doc["args"] {
            Value::Null => Vec::new(),
            Value::Array(a) => a
                .iter()
                .map(|x| x.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or("`args` must be a list of strings")?,
            _ => return Err("`args` must be a list of strings".into()),
        };
        let sandbox = match &doc["sandbox"] {
            Value::Null => false,
            Value::Bool(b) => *b,
            _ => return Err("`sandbox` must be true or false".into()),
        };
        let supply = match &doc["supply"] {
            Value::Null => false,
            Value::Bool(b) => *b,
            _ => return Err("`supply` must be true or false".into()),
        };
        let network = parse_network(&doc["network"])?;
        if sandbox && network.as_ref().is_some_and(|n| !n.is_empty()) {
            return Err(
                "`network`: a sandboxed adapter has no network (D-44); declare `[]` or leave it out"
                    .into(),
            );
        }
        if self.adapters.contains_key(&adapter) {
            return Err(format!("adapter `{adapter}` is declared twice"));
        }
        let tools = doc["tools"]
            .as_array()
            .filter(|t| !t.is_empty())
            .ok_or("missing field `tools`")?;
        let mut decls = Vec::new();
        for t in tools {
            decls.push(parse_tool(t, &adapter)?);
        }
        for d in decls {
            if self.tools.contains_key(&d.name) {
                return Err(format!("tool `{}` is declared twice", d.name));
            }
            self.tools.insert(d.name.clone(), d);
        }
        self.adapters.insert(
            adapter.clone(),
            AdapterDecl {
                name: adapter,
                version,
                command: resolve_command(base, adapter_dir, &command),
                args,
                dir: base.to_owned(),
                sandbox,
                raw_command: command,
                network,
                supply,
            },
        );
        Ok(())
    }

    pub fn get(&self, tool: &str) -> Option<&ToolDecl> {
        self.tools.get(tool)
    }

    pub fn adapter_of(&self, tool: &str) -> Option<&AdapterDecl> {
        self.get(tool).and_then(|t| self.adapters.get(&t.adapter))
    }
}

fn parse_tool(t: &Value, adapter: &str) -> Result<ToolDecl, String> {
    let obj = t.as_object().ok_or("each tool must be an object")?;
    let name = t["name"].as_str().unwrap_or("?").to_owned();
    for f in TOOL_FIELDS {
        if !obj.contains_key(f) {
            return Err(format!("tool `{name}`: missing field `{f}`"));
        }
    }
    let bad = |f: &str, what: &str| format!("tool `{name}`: `{f}` must be {what}");
    if name.is_empty() || name == "?" {
        return Err("a tool needs a `name`".into());
    }
    let class = match &t["class"] {
        Value::Null => None,
        v => Some(
            v.as_u64()
                .filter(|c| *c <= 3)
                .ok_or(bad("class", "an integer from 0 to 3"))? as u8,
        ),
    };
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&t["input_schema"])
        .map_err(|e| format!("tool `{name}`: input_schema is not a valid JSON Schema: {e}"))?;
    let opt_u64 = |f: &str| match &t[f] {
        Value::Null => Ok(None),
        v => v.as_u64().map(Some).ok_or(bad(f, "a whole number or null")),
    };
    Ok(ToolDecl {
        description: t["description"]
            .as_str()
            .ok_or(bad("description", "text"))?
            .to_owned(),
        input_schema: t["input_schema"].clone(),
        class,
        class_from_arguments: t["class_from_arguments"]
            .as_bool()
            .ok_or(bad("class_from_arguments", "true or false"))?,
        undo: match &t["undo"] {
            Value::Null => None,
            v => Some(
                v.as_str()
                    .ok_or(bad("undo", "a description of what undoing does, or null"))?
                    .to_owned(),
            ),
        },
        undo_window_s: opt_u64("undo_window_s")?,
        cost_estimate_micros: opt_u64("cost_estimate_micros")?,
        simulator: t["simulator"]
            .as_bool()
            .ok_or(bad("simulator", "true or false"))?,
        adapter: adapter.to_owned(),
        name,
    })
}

/// An absolute path as is; a relative path against the declaration's folder;
/// a bare name in the kernel's adapter folder.
pub fn resolve_command(base: &Path, adapter_dir: &Path, command: &str) -> PathBuf {
    let p = Path::new(command);
    let with_exe = |p: PathBuf| {
        if p.extension().is_none() && !std::env::consts::EXE_SUFFIX.is_empty() {
            p.with_extension(std::env::consts::EXE_EXTENSION)
        } else {
            p
        }
    };
    if p.is_absolute() {
        p.to_path_buf()
    } else if p.components().count() > 1 {
        with_exe(base.join(p))
    } else if with_exe(adapter_dir.join(p)).is_file() {
        with_exe(adapter_dir.join(p))
    } else {
        // Not one of By Your Leave's: a program on `PATH`, such as an interpreter.
        p.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decl() -> Value {
        json!({
            "format": 1, "adapter": "a", "version": "1", "command": "a-tool",
            "tools": [{
                "name": "a.do", "description": "does", "input_schema": { "type": "object" },
                "class": 1, "class_from_arguments": false, "undo": null,
                "undo_window_s": null, "cost_estimate_micros": 0, "simulator": false
            }]
        })
    }

    /// FR-TOOL-2: registration fails if a field is missing, except the class.
    #[test]
    fn registration_fails_on_any_missing_field_except_class() {
        let mut reg = Registry::default();
        reg.add(&decl(), Path::new("."), Path::new(".")).unwrap();
        assert_eq!(reg.get("a.do").unwrap().class, Some(1));

        for field in [
            "name",
            "description",
            "input_schema",
            "class_from_arguments",
            "undo",
            "undo_window_s",
            "cost_estimate_micros",
            "simulator",
        ] {
            let mut d = decl();
            d["tools"][0].as_object_mut().unwrap().remove(field);
            let err = Registry::default()
                .add(&d, Path::new("."), Path::new("."))
                .unwrap_err();
            assert!(err.contains(field), "{field}: {err}");
        }
        for field in ["format", "adapter", "version", "command", "tools"] {
            let mut d = decl();
            d.as_object_mut().unwrap().remove(field);
            assert!(
                Registry::default()
                    .add(&d, Path::new("."), Path::new("."))
                    .is_err(),
                "{field}"
            );
        }

        // Without a class the tool registers, undeclared (FR-ACT-4).
        let mut d = decl();
        d["tools"][0].as_object_mut().unwrap().remove("class");
        let mut reg = Registry::default();
        reg.add(&d, Path::new("."), Path::new(".")).unwrap();
        assert_eq!(reg.get("a.do").unwrap().class, None);
    }

    #[test]
    fn a_class_above_3_or_a_bad_schema_is_refused() {
        let mut d = decl();
        d["tools"][0]["class"] = json!(4);
        assert!(
            Registry::default()
                .add(&d, Path::new("."), Path::new("."))
                .is_err()
        );
        let mut d = decl();
        d["tools"][0]["input_schema"] = json!({ "type": 12 });
        assert!(
            Registry::default()
                .add(&d, Path::new("."), Path::new("."))
                .is_err()
        );
    }
}
