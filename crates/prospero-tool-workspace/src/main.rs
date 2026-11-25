//! Tool adapter: files in one git-tracked folder (D-31). Declared in
//! `tools/workspace/tool.json`. Runs as its own process, one request each
//! (`prospero_protocol::tool`). It holds no credential.
//!
//! Settings: `{ "root": "<absolute path of a git working tree>" }`.
//!
//! Tools:
//! - `workspace.read {path}`, `workspace.list {path?}`: class 0.
//! - `workspace.write {path, content}`, `workspace.delete {path}`: class 1
//!   when git can bring the previous state back, which is checked for each
//!   action (`classify`): a new file, or a tracked file with no uncommitted
//!   changes. Every change is committed, so reverting the commit undoes it.
//!   Anything else is class 3: an untracked or modified file would be lost
//!   for good, and a path outside the folder, or inside `.git`, is outside
//!   what this tool can undo.
//!
//! On `execute` the class is checked again; if it has risen since approval,
//! the action is refused.

use prospero_protocol::tool::{ToolCall, ToolReply};
use prospero_protocol::{MAX_LINE_BYTES, check_protocol};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const MAX_READ_BYTES: u64 = 1024 * 1024;

fn main() {
    let mut line = String::new();
    let _ = io::stdin()
        .lock()
        .take(MAX_LINE_BYTES as u64)
        .read_line(&mut line);
    let reply = match serde_json::from_str::<ToolCall>(&line) {
        Ok(call) => match check_protocol(call.protocol) {
            Ok(()) => handle(&call),
            Err(message) => ToolReply::Error { message },
        },
        Err(e) => ToolReply::Error {
            message: format!("bad request: {e}"),
        },
    };
    let _ = writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string(&reply).unwrap()
    );
}

fn handle(call: &ToolCall) -> ToolReply {
    let result = (|| {
        let ws = Workspace::open(&call.settings)?;
        match call.op.as_str() {
            "classify" => {
                let (class, basis) = ws.classify(&call.tool, &call.arguments)?;
                Ok(ToolReply::Classified { class, basis })
            }
            "execute" => {
                let (class, basis) = ws.classify(&call.tool, &call.arguments)?;
                let approved = call.approved_class.ok_or("no approved class given")?;
                if class > approved {
                    return Err(format!(
                        "refused: the action is now class {class}, above the class {approved} \
                         it was approved at ({basis})"
                    ));
                }
                let result = ws.execute(&call.tool, &call.arguments, call.action.as_deref())?;
                Ok(ToolReply::Executed { result })
            }
            other => Err(format!("unknown operation `{other}`")),
        }
    })();
    result.unwrap_or_else(|message| ToolReply::Error { message })
}

struct Workspace {
    root: PathBuf,
}

/// The real path, without the `\\?\` prefix Windows adds to a canonical drive
/// path, which git does not accept everywhere.
fn canonical(p: &Path) -> io::Result<PathBuf> {
    let c = std::fs::canonicalize(p)?;
    let s = c.to_string_lossy();
    Ok(match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => c,
    })
}

/// Where a requested path lands.
enum Target {
    Inside { rel: String, abs: PathBuf },
    Outside(String),
}

impl Workspace {
    fn open(settings: &Value) -> Result<Self, String> {
        let root = settings["root"]
            .as_str()
            .ok_or("settings need `root`, the workspace folder")?;
        let root = canonical(Path::new(root)).map_err(|e| format!("workspace {root}: {e}"))?;
        let ws = Workspace { root };
        let inside = ws.git(&["rev-parse", "--is-inside-work-tree"])?;
        if inside.trim() != "true" {
            return Err("the workspace is not a git working tree".into());
        }
        Ok(ws)
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args([
                "-c",
                "user.name=Prospero",
                "-c",
                "user.email=prospero@localhost",
                "-c",
                "core.quotepath=off",
            ])
            .args(args)
            .output()
            .map_err(|e| format!("cannot run git: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "git {}: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    fn target(&self, path: &str) -> Target {
        let p = Path::new(path);
        let mut rel = Vec::new();
        for c in p.components() {
            match c {
                Component::Normal(s) => rel.push(s.to_string_lossy().into_owned()),
                Component::CurDir => {}
                _ => {
                    return Target::Outside(format!("`{path}` is not a path inside the workspace"));
                }
            }
        }
        if rel.is_empty() {
            return Target::Outside(format!("`{path}` names the workspace itself"));
        }
        if rel.iter().any(|s| s.eq_ignore_ascii_case(".git")) {
            return Target::Outside(format!("`{path}` is inside git's own folder"));
        }
        let abs = self.root.join(rel.iter().collect::<PathBuf>());
        // A link inside the workspace must not lead out of it.
        let mut probe = abs.as_path();
        while !probe.exists() {
            match probe.parent() {
                Some(parent) => probe = parent,
                None => break,
            }
        }
        if let Ok(real) = canonical(probe)
            && !real.starts_with(&self.root)
        {
            return Target::Outside(format!("`{path}` leads outside the workspace"));
        }
        Target::Inside {
            rel: rel.join("/"),
            abs,
        }
    }

    fn tracked_and_clean(&self, rel: &str) -> Result<(bool, bool), String> {
        let tracked = self
            .git(&["ls-files", "--error-unmatch", "--", rel])
            .is_ok();
        let status = self.git(&["status", "--porcelain", "--", rel])?;
        Ok((tracked, status.trim().is_empty()))
    }

    fn classify(&self, tool: &str, args: &Value) -> Result<(u8, String), String> {
        let path = || {
            args["path"]
                .as_str()
                .ok_or_else(|| "`path` is required".to_owned())
        };
        match tool {
            "workspace.read" | "workspace.list" => Ok((0, "reads only".into())),
            "workspace.write" | "workspace.delete" => {
                let (rel, abs) = match self.target(path()?) {
                    Target::Outside(why) => {
                        return Ok((3, format!("{why}: nothing could bring it back")));
                    }
                    Target::Inside { rel, abs } => (rel, abs),
                };
                if abs.is_dir() {
                    return Ok((3, format!("`{rel}` is a folder")));
                }
                if !abs.exists() {
                    return Ok(if tool == "workspace.write" {
                        (
                            1,
                            format!(
                                "creates `{rel}` and commits it: reverting the commit undoes it"
                            ),
                        )
                    } else {
                        (1, format!("`{rel}` does not exist"))
                    });
                }
                let (tracked, clean) = self.tracked_and_clean(&rel)?;
                Ok(match (tracked, clean) {
                    (true, true) => (
                        1,
                        format!(
                            "`{rel}` is tracked by git with no uncommitted changes: the change \
                             is committed and reverting the commit undoes it"
                        ),
                    ),
                    (true, false) => (
                        3,
                        format!("`{rel}` has uncommitted changes, which would be lost for good"),
                    ),
                    (false, _) => (
                        3,
                        format!(
                            "git does not track `{rel}`: its current content would be lost for good"
                        ),
                    ),
                })
            }
            other => Err(format!("this adapter has no tool `{other}`")),
        }
    }

    fn execute(&self, tool: &str, args: &Value, action: Option<&str>) -> Result<Value, String> {
        let inside = |path: &str| match self.target(path) {
            Target::Inside { rel, abs } => Ok((rel, abs)),
            Target::Outside(why) => Err(why),
        };
        let message = |verb: &str, rel: &str| {
            let mut m = format!("prospero: {verb} {rel}");
            if let Some(a) = action {
                m.push_str(&format!("\n\nAction {a}"));
            }
            m
        };
        match tool {
            "workspace.read" => {
                let (rel, abs) = inside(args["path"].as_str().unwrap_or_default())?;
                let meta = std::fs::metadata(&abs).map_err(|e| format!("{rel}: {e}"))?;
                if meta.len() > MAX_READ_BYTES {
                    return Err(format!(
                        "{rel} is {} bytes; the limit is {MAX_READ_BYTES}",
                        meta.len()
                    ));
                }
                let bytes = std::fs::read(&abs).map_err(|e| format!("{rel}: {e}"))?;
                Ok(json!({
                    "path": rel,
                    "bytes": bytes.len(),
                    "content": String::from_utf8_lossy(&bytes),
                }))
            }
            "workspace.list" => {
                let path = args["path"].as_str().unwrap_or(".");
                let (rel, abs) = if path == "." || path.is_empty() {
                    (".".to_owned(), self.root.clone())
                } else {
                    inside(path)?
                };
                let mut entries = Vec::new();
                for e in std::fs::read_dir(&abs).map_err(|e| format!("{rel}: {e}"))? {
                    let e = e.map_err(|e| e.to_string())?;
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.eq_ignore_ascii_case(".git") {
                        continue;
                    }
                    let kind = if e.path().is_dir() { "folder" } else { "file" };
                    entries.push(json!({ "name": name, "kind": kind }));
                }
                entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                Ok(json!({ "path": rel, "entries": entries }))
            }
            "workspace.write" => {
                let (rel, abs) = inside(args["path"].as_str().unwrap_or_default())?;
                let content = args["content"].as_str().ok_or("`content` is required")?;
                if let Some(parent) = abs.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("{rel}: {e}"))?;
                }
                std::fs::write(&abs, content).map_err(|e| format!("{rel}: {e}"))?;
                self.git(&["add", "--", &rel])?;
                let commit = self.commit(&message("write", &rel), &rel)?;
                Ok(json!({ "path": rel, "bytes": content.len(), "commit": commit }))
            }
            "workspace.delete" => {
                let (rel, _) = inside(args["path"].as_str().unwrap_or_default())?;
                self.git(&["rm", "-q", "--", &rel])?;
                let commit = self.commit(&message("delete", &rel), &rel)?;
                Ok(json!({ "path": rel, "deleted": true, "commit": commit }))
            }
            other => Err(format!("this adapter has no tool `{other}`")),
        }
    }

    /// Commit just `rel`. `None` when the content was already what it is now.
    fn commit(&self, message: &str, rel: &str) -> Result<Option<String>, String> {
        let staged = self.git(&["diff", "--cached", "--name-only", "--", rel])?;
        if staged.trim().is_empty() {
            return Ok(None);
        }
        self.git(&["commit", "-q", "-m", message, "--", rel])?;
        Ok(Some(self.git(&["rev-parse", "HEAD"])?.trim().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .arg(dir.path())
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let ws = Workspace::open(&json!({ "root": dir.path() })).unwrap();
        ws.git(&["commit", "-q", "--allow-empty", "-m", "start"])
            .unwrap();
        (dir, ws)
    }

    fn class(ws: &Workspace, tool: &str, path: &str) -> u8 {
        ws.classify(tool, &json!({ "path": path, "content": "x" }))
            .unwrap()
            .0
    }

    /// FR-ACT-5: the class follows the worst plausible outcome of the arguments.
    #[test]
    fn the_class_follows_what_git_can_bring_back() {
        let (dir, ws) = repo();
        assert_eq!(class(&ws, "workspace.read", "a.txt"), 0);
        assert_eq!(class(&ws, "workspace.write", "new/a.txt"), 1);

        ws.execute(
            "workspace.write",
            &json!({ "path": "a.txt", "content": "one" }),
            None,
        )
        .unwrap();
        assert_eq!(class(&ws, "workspace.write", "a.txt"), 1);
        assert_eq!(class(&ws, "workspace.delete", "a.txt"), 1);

        std::fs::write(dir.path().join("a.txt"), "edited by hand").unwrap();
        assert_eq!(
            class(&ws, "workspace.write", "a.txt"),
            3,
            "uncommitted changes"
        );

        std::fs::write(dir.path().join("loose.txt"), "untracked").unwrap();
        assert_eq!(class(&ws, "workspace.write", "loose.txt"), 3, "untracked");
        assert_eq!(class(&ws, "workspace.delete", "loose.txt"), 3, "untracked");

        assert_eq!(class(&ws, "workspace.write", "../escape.txt"), 3);
        assert_eq!(class(&ws, "workspace.write", ".git/config"), 3);
        let outside = tempfile::tempdir().unwrap();
        assert_eq!(
            class(
                &ws,
                "workspace.write",
                &outside.path().display().to_string()
            ),
            3
        );
    }

    #[test]
    fn a_write_is_committed_and_a_rewrite_of_the_same_content_is_not() {
        let (_dir, ws) = repo();
        let r = ws
            .execute(
                "workspace.write",
                &json!({ "path": "notes/a.md", "content": "hello" }),
                Some("action-1"),
            )
            .unwrap();
        let commit = r["commit"].as_str().unwrap();
        let log = ws.git(&["log", "-1", "--format=%an %B", commit]).unwrap();
        assert!(
            log.starts_with("Prospero prospero: write notes/a.md"),
            "{log}"
        );
        assert!(log.contains("Action action-1"));

        let again = ws
            .execute(
                "workspace.write",
                &json!({ "path": "notes/a.md", "content": "hello" }),
                None,
            )
            .unwrap();
        assert!(again["commit"].is_null());

        let read = ws
            .execute("workspace.read", &json!({ "path": "notes/a.md" }), None)
            .unwrap();
        assert_eq!(read["content"], "hello");
        let list = ws.execute("workspace.list", &json!({}), None).unwrap();
        assert_eq!(
            list["entries"],
            json!([{ "name": "notes", "kind": "folder" }])
        );

        ws.execute("workspace.delete", &json!({ "path": "notes/a.md" }), None)
            .unwrap();
        assert!(ws.git(&["ls-files"]).unwrap().trim().is_empty());
    }

    #[test]
    fn execute_refuses_when_the_class_rose_since_approval() {
        let (dir, ws) = repo();
        std::fs::write(dir.path().join("loose.txt"), "untracked").unwrap();
        let reply = handle(&ToolCall {
            protocol: prospero_protocol::PROTOCOL_VERSION,
            op: "execute".into(),
            tool: "workspace.write".into(),
            arguments: json!({ "path": "loose.txt", "content": "over" }),
            settings: json!({ "root": ws.root }),
            approved_class: Some(1),
            action: None,
        });
        assert!(matches!(reply, ToolReply::Error { message } if message.contains("class 3")));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("loose.txt")).unwrap(),
            "untracked"
        );
    }
}
