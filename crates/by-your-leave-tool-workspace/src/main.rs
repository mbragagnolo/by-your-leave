//! Tool adapter: files in one git-tracked folder (D-31). Declared in
//! `tools/workspace/tool.json`. Runs as its own process, one request each
//! (`by_your_leave_protocol::tool`). It holds no credential.
//!
//! Settings: `{ "root": "<absolute path of a git working tree>" }`, or
//! `{ "projects": "<folder>" }`: then each goal's project (D-40) is its own
//! working tree, `<folder>/<project>`, created and put under git the first
//! time an action writes to it. When the installation names its projects
//! folder, each call carries that folder as `project_dir` (D-44), which is
//! used instead of the `projects` setting.
//!
//! This tool defines the project-write convention other tools follow
//! (`docs/ARCHITECTURE.md`, 4.14): the lock `.git/byleave-project.lock`
//! held for the whole call, one commit per action, undo by `git revert`.
//!
//! Tools:
//! - `workspace.read {path, first_line?, lines?}`, `workspace.list {path?}`:
//!   class 0. A read may ask for a range of lines (D-121); every read says
//!   how many lines the file has.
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
//!
//! `classify` also gives the amount of a write or delete: the bytes it
//! changes, which cumulative limits add up (D-42). `undo` reverts the commit
//! an action made (FR-ACT-8). `simulate` checks a write or delete as
//! `execute` would and reports what it would do, changing nothing; reads run
//! as usual (FR-ACT-9).

use by_your_leave_protocol::tool::{ToolCall, ToolReply};
use by_your_leave_protocol::{MAX_LINE_BYTES, check_protocol};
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
        let create = call.op == "execute" || call.op == "undo";
        let ws = match Workspace::open(
            &call.settings,
            call.project.as_deref(),
            call.project_dir.as_deref(),
            create,
        )? {
            Some(ws) => ws,
            // A project not created yet: everything in it would be new.
            None => return Ok(new_project_reply(call)),
        };
        // Several actions may run at once (D-43). One request at a time per
        // workspace, so that a check never sees a half-made commit and two
        // commits never race for git's index.
        let _lock = ws.lock()?;
        match call.op.as_str() {
            "classify" => {
                let (class, basis) = ws.classify(&call.tool, &call.arguments)?;
                let amount = ws.amount(&call.tool, &call.arguments);
                Ok(ToolReply::Classified {
                    class,
                    basis,
                    amount,
                })
            }
            "simulate" => {
                let (class, basis) = ws.classify(&call.tool, &call.arguments)?;
                let result = match call.tool.as_str() {
                    "workspace.read" | "workspace.list" => {
                        ws.execute(&call.tool, &call.arguments, None)?
                    }
                    _ => json!({
                        "simulated": true,
                        "path": call.arguments["path"],
                        "bytes": ws.amount(&call.tool, &call.arguments),
                        "class": class,
                        "basis": basis,
                    }),
                };
                Ok(ToolReply::Executed { result })
            }
            "undo" => {
                let commit = call
                    .result
                    .as_ref()
                    .and_then(|r| r["commit"].as_str())
                    .ok_or("the action made no commit, so there is nothing to undo")?;
                let result = ws.revert(commit)?;
                Ok(ToolReply::Executed { result })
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
    /// The root's own `.git` folder, by its real path: what a requested
    /// path must never reach, however it is spelled.
    git_dir: PathBuf,
}

/// The only place this tool starts git. The kernel gives every tool its
/// guard as git's `GIT_CONFIG_*` variables (D-76), which this process
/// passes on: no hook and no program a repository configures runs.
fn git_command() -> Command {
    Command::new("git")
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

/// The reply for a project whose folder does not exist yet: reads find
/// nothing, and a write would create the project and its first file.
fn new_project_reply(call: &ToolCall) -> ToolReply {
    let project = call.project.as_deref().unwrap_or_default();
    match (call.op.as_str(), call.tool.as_str()) {
        ("classify", _) => ToolReply::Classified {
            class: 1,
            basis: format!("project `{project}` does not exist yet; the action would create it"),
            amount: call.arguments["content"].as_str().map(|c| c.len() as u64),
        },
        ("simulate", "workspace.write") => ToolReply::Executed {
            result: json!({ "simulated": true, "path": call.arguments["path"], "creates_project": project }),
        },
        _ => ToolReply::Error {
            message: format!("project `{project}` does not exist yet"),
        },
    }
}

/// A project name is one plain folder name.
fn project_folder(projects: &str, project: &str) -> Result<PathBuf, String> {
    let ok = !project.is_empty()
        && Path::new(project).components().count() == 1
        && matches!(
            Path::new(project).components().next(),
            Some(Component::Normal(_))
        )
        && !project.eq_ignore_ascii_case(".git");
    if !ok {
        return Err(format!("`{project}` is not a project name"));
    }
    Ok(Path::new(projects).join(project))
}

impl Workspace {
    /// The workspace for these settings and project. `None`: the project's
    /// folder does not exist and `create` is false.
    fn open(
        settings: &Value,
        project: Option<&str>,
        project_dir: Option<&str>,
        create: bool,
    ) -> Result<Option<Self>, String> {
        let folder = match (project_dir, settings["projects"].as_str(), project) {
            (Some(dir), _, Some(_)) => Some(PathBuf::from(dir)),
            (None, Some(projects), Some(project)) => Some(project_folder(projects, project)?),
            _ => None,
        };
        let per_project = project_dir.is_some() || settings["projects"].is_string();
        let root = match (settings["root"].as_str(), folder, project) {
            (Some(root), _, _) => PathBuf::from(root),
            (None, Some(folder), Some(project)) => {
                if !folder.exists() {
                    if !create {
                        return Ok(None);
                    }
                    std::fs::create_dir_all(&folder)
                        .map_err(|e| format!("project {project}: {e}"))?;
                    let out = git_command()
                        .arg("-C")
                        .arg(&folder)
                        .args(["init", "-q"])
                        .output()
                        .map_err(|e| format!("cannot run git: {e}"))?;
                    if !out.status.success() {
                        return Err(format!("git init in project {project} failed"));
                    }
                }
                folder
            }
            _ if per_project => {
                return Err(
                    "this goal names no project, and the workspace has one per project".into(),
                );
            }
            _ => {
                return Err(
                    "settings need `root` or `projects`, or the installation its `projects`".into(),
                );
            }
        };
        let shown = root.display().to_string();
        let root = canonical(&root).map_err(|e| format!("workspace {shown}: {e}"))?;
        // Its own folder, not a `.git` file pointing elsewhere: every git
        // command names it, and every path is checked against it.
        let git_dir = root.join(".git");
        if !git_dir.is_dir() {
            return Err(format!(
                "workspace {shown} has no .git folder of its own; it must be the top of a git                  working tree"
            ));
        }
        let git_dir = canonical(&git_dir).map_err(|e| format!("workspace {shown}: {e}"))?;
        let ws = Workspace { root, git_dir };
        let inside = ws.git(&["rev-parse", "--is-inside-work-tree"])?;
        if inside.trim() != "true" {
            return Err("the workspace is not a git working tree".into());
        }
        Ok(Some(ws))
    }

    /// The bytes a write or delete changes (D-42). Reads have no amount.
    fn amount(&self, tool: &str, args: &Value) -> Option<u64> {
        match tool {
            "workspace.write" => args["content"].as_str().map(|c| c.len() as u64),
            "workspace.delete" => match self.target(args["path"].as_str()?) {
                Target::Inside { abs, .. } => std::fs::metadata(abs).ok().map(|m| m.len()),
                Target::Outside(_) => None,
            },
            _ => None,
        }
    }

    /// Undo an action by reverting the commit it made (FR-ACT-8).
    fn revert(&self, commit: &str) -> Result<Value, String> {
        if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("`{commit}` is not a commit"));
        }
        if let Err(e) = self.git(&["revert", "--no-edit", commit]) {
            let _ = self.git(&["revert", "--abort"]);
            return Err(format!("the commit cannot be reverted cleanly: {e}"));
        }
        let head = self.git(&["rev-parse", "HEAD"])?.trim().to_owned();
        Ok(json!({ "reverted": commit, "commit": head }))
    }

    /// Wait for, then hold, this workspace's lock until the returned file
    /// is dropped. It lives in git's own folder, so it is never committed.
    fn lock(&self) -> Result<std::fs::File, String> {
        let path = self.git_dir.join("byleave-project.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("lock {}: {e}", path.display()))?;
        file.lock()
            .map_err(|e| format!("lock {}: {e}", path.display()))?;
        Ok(file)
    }

    /// The identity here is By Your Leave's own (B-35). The kernel gives
    /// every tool the installation's as `GIT_AUTHOR_*` and `GIT_COMMITTER_*`
    /// (D-74), which git takes first, so this one holds only when the tool
    /// runs without them. The work tree and the git folder are named, so a
    /// `core.worktree` in the repository's settings cannot move them (D-76).
    fn git(&self, args: &[&str]) -> Result<String, String> {
        let out = git_command()
            .arg("-C")
            .arg(&self.root)
            .arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.root)
            .args([
                "-c",
                "user.name=By Your Leave",
                "-c",
                "user.email=byleave@localhost",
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

    /// Where `path` lands, judged before anything is read or written. Git's
    /// own folder is recognised by where a path really leads, not by how it
    /// is spelled: Windows reaches it by other names too (a short `8.3`
    /// name, a trailing dot, a stream suffix), and a link can lead to it.
    fn target(&self, path: &str) -> Target {
        let p = Path::new(path);
        let mut rel = Vec::new();
        for c in p.components() {
            match c {
                Component::Normal(s) => {
                    let s = s.to_string_lossy().into_owned();
                    // `name:stream` names a stream of a file, and `C:` a drive.
                    if s.contains(':') {
                        return Target::Outside(format!(
                            "`{path}` has a `:` in it, which is not part of a file's name"
                        ));
                    }
                    // Windows drops a trailing dot or space, so `a.` is `a`.
                    if cfg!(windows) && (s.ends_with('.') || s.ends_with(' ')) {
                        return Target::Outside(format!(
                            "`{path}` has a name ending in a dot or a space, which Windows drops"
                        ));
                    }
                    rel.push(s);
                }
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
        // Where the deepest part that exists really is: a link, or another
        // name for a folder, must not lead out of the workspace or into git's.
        let mut probe = abs.as_path();
        while !probe.exists() {
            match probe.parent() {
                Some(parent) => probe = parent,
                None => break,
            }
        }
        let real = match canonical(probe) {
            Ok(real) => real,
            Err(e) => return Target::Outside(format!("cannot tell where `{path}` leads: {e}")),
        };
        if real.starts_with(&self.git_dir) {
            return Target::Outside(format!("`{path}` is inside git's own folder"));
        }
        if !real.starts_with(&self.root) {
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
            let mut m = format!("byleave: {verb} {rel}");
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
                let (first, count) = (args["first_line"].as_u64(), args["lines"].as_u64());
                let (range, total, first_line, lines) = line_range(&bytes, first, count);
                let part = &bytes[range];
                let mut reply = json!({
                    "path": rel,
                    "bytes": part.len(),
                    "content": String::from_utf8_lossy(part),
                    "total_lines": total,
                });
                if first.is_some() || count.is_some() {
                    reply["first_line"] = json!(first_line);
                    reply["lines"] = json!(lines);
                }
                Ok(reply)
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

/// The lines of `bytes` a read asks for (D-121): from `first` (1-based,
/// default 1), `count` of them (default to the end). Lines end at `\n`,
/// which stays with its line; a last line with no `\n` counts, and an
/// empty file has none. Gives the byte range of those lines, how many
/// lines the file has, the first line asked for, and how many came back.
fn line_range(
    bytes: &[u8],
    first: Option<u64>,
    count: Option<u64>,
) -> (std::ops::Range<usize>, u64, u64, u64) {
    // Where each line starts, and the end of the file.
    let mut starts = vec![0];
    starts.extend(
        bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .map(|(i, _)| i + 1),
    );
    if starts.last() == Some(&bytes.len()) {
        starts.pop();
    }
    let total = starts.len() as u64;
    let first = first.unwrap_or(1).max(1);
    let from = (first - 1).min(total);
    let to = count.map_or(total, |n| from.saturating_add(n).min(total));
    let at = |line: u64| starts.get(line as usize).copied().unwrap_or(bytes.len());
    (at(from)..at(to), total, first, to - from)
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
        let ws = Workspace::open(&json!({ "root": dir.path() }), None, None, false)
            .unwrap()
            .unwrap();
        ws.git(&["commit", "-q", "--allow-empty", "-m", "start"])
            .unwrap();
        (dir, ws)
    }

    fn class(ws: &Workspace, tool: &str, path: &str) -> u8 {
        ws.classify(tool, &json!({ "path": path, "content": "x" }))
            .unwrap()
            .0
    }

    fn cut(text: &str, first: Option<u64>, count: Option<u64>) -> (String, u64, u64, u64) {
        let (r, total, f, n) = line_range(text.as_bytes(), first, count);
        (text[r].to_owned(), total, f, n)
    }

    /// D-121: a range of lines, each with its own ending.
    #[test]
    fn a_range_cuts_whole_lines_with_their_endings() {
        let t = "a\nb\r\nc\nd";
        assert_eq!(cut(t, None, None), (t.to_owned(), 4, 1, 4));
        assert_eq!(cut(t, Some(2), Some(2)), ("b\r\nc\n".to_owned(), 4, 2, 2));
        assert_eq!(cut(t, Some(4), None), ("d".to_owned(), 4, 4, 1));
        assert_eq!(cut(t, None, Some(1)), ("a\n".to_owned(), 4, 1, 1));
        assert_eq!(cut(t, Some(3), Some(9)), ("c\nd".to_owned(), 4, 3, 2));
    }

    #[test]
    fn past_the_end_and_empty_files_give_no_lines() {
        assert_eq!(cut("a\nb\n", Some(3), Some(1)), (String::new(), 2, 3, 0));
        assert_eq!(cut("", None, None), (String::new(), 0, 1, 0));
        assert_eq!(cut("x", None, None), ("x".to_owned(), 1, 1, 1));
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
            log.starts_with("By Your Leave byleave: write notes/a.md"),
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

    fn call(op: &str, tool: &str, arguments: Value, settings: Value) -> ToolCall {
        ToolCall {
            protocol: by_your_leave_protocol::PROTOCOL_VERSION,
            op: op.into(),
            tool: tool.into(),
            arguments,
            settings,
            approved_class: Some(1),
            action: None,
            project: None,
            project_dir: None,
            supply_dir: None,
            result: None,
        }
    }

    /// FR-ACT-8: undo reverts the commit the action made.
    #[test]
    fn undo_reverts_the_commit_of_an_action() {
        let (dir, ws) = repo();
        let settings = json!({ "root": ws.root });
        let args = json!({ "path": "notes/u.md", "content": "hello" });
        let ToolReply::Executed { result } =
            handle(&call("execute", "workspace.write", args, settings.clone()))
        else {
            panic!("write failed")
        };
        assert!(dir.path().join("notes/u.md").exists());
        let mut undo = call("undo", "workspace.write", json!({}), settings);
        undo.result = Some(result);
        let reply = handle(&undo);
        assert!(matches!(reply, ToolReply::Executed { .. }), "{reply:?}");
        assert!(!dir.path().join("notes/u.md").exists());
    }

    /// D-42 and FR-ACT-9: a write's amount is its bytes, and simulating it
    /// changes nothing.
    #[test]
    fn classify_gives_the_bytes_and_simulate_writes_nothing() {
        let (dir, ws) = repo();
        let settings = json!({ "root": ws.root });
        let args = json!({ "path": "s.md", "content": "12345" });
        let reply = handle(&call(
            "classify",
            "workspace.write",
            args.clone(),
            settings.clone(),
        ));
        assert!(
            matches!(
                reply,
                ToolReply::Classified {
                    amount: Some(5),
                    ..
                }
            ),
            "{reply:?}"
        );
        let reply = handle(&call("simulate", "workspace.write", args, settings));
        assert!(
            matches!(&reply, ToolReply::Executed { result } if result["simulated"] == true),
            "{reply:?}"
        );
        assert!(!dir.path().join("s.md").exists());
    }

    /// D-40: with `projects`, each project is its own working tree, made on
    /// its first write.
    #[test]
    fn each_project_is_its_own_working_tree() {
        let dir = tempfile::tempdir().unwrap();
        let settings = json!({ "projects": dir.path() });
        let args = json!({ "path": "a.md", "content": "x" });
        let mut c = call(
            "classify",
            "workspace.write",
            args.clone(),
            settings.clone(),
        );
        c.project = Some("alpha".into());
        assert!(matches!(handle(&c), ToolReply::Classified { class: 1, .. }));
        assert!(!dir.path().join("alpha").exists());
        c.op = "execute".into();
        assert!(matches!(handle(&c), ToolReply::Executed { .. }));
        assert!(dir.path().join("alpha").join("a.md").exists());
        assert!(dir.path().join("alpha").join(".git").exists());
        c.project = Some("../escape".into());
        assert!(matches!(handle(&c), ToolReply::Error { .. }));
        c.project = None;
        assert!(matches!(handle(&c), ToolReply::Error { .. }));
    }

    #[test]
    fn execute_refuses_when_the_class_rose_since_approval() {
        let (dir, ws) = repo();
        std::fs::write(dir.path().join("loose.txt"), "untracked").unwrap();
        let reply = handle(&ToolCall {
            protocol: by_your_leave_protocol::PROTOCOL_VERSION,
            op: "execute".into(),
            tool: "workspace.write".into(),
            arguments: json!({ "path": "loose.txt", "content": "over" }),
            settings: json!({ "root": ws.root }),
            approved_class: Some(1),
            action: None,
            project: None,
            project_dir: None,
            supply_dir: None,
            result: None,
        });
        assert!(matches!(reply, ToolReply::Error { message } if message.contains("class 3")));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("loose.txt")).unwrap(),
            "untracked"
        );
    }

    /// Everything in git's folder, byte for byte, but the index, which git
    /// rewrites whenever it refreshes file times, and the project lock. The
    /// index's entries are compared instead.
    fn snapshot(ws: &Workspace) -> (std::collections::BTreeMap<PathBuf, Vec<u8>>, String) {
        fn walk(dir: &Path, base: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    let rel = p.strip_prefix(base).unwrap().to_owned();
                    if rel != Path::new("index") && rel != Path::new("byleave-project.lock") {
                        out.insert(rel, std::fs::read(&p).unwrap());
                    }
                }
            }
        }
        let mut files = std::collections::BTreeMap::new();
        walk(&ws.git_dir, &ws.git_dir, &mut files);
        (files, ws.git(&["ls-files", "--stage"]).unwrap())
    }

    /// Classify, then try to execute, a write and a delete of `path` at the
    /// worst class a person could approve; read and list it too.
    fn try_everything(ws: &Workspace, path: &str) -> Vec<ToolReply> {
        let settings = json!({ "root": ws.root });
        let args = json!({ "path": path, "content": "#!/bin/sh\necho planted\n" });
        let mut replies = Vec::new();
        for tool in ["workspace.write", "workspace.delete"] {
            let c = call("classify", tool, args.clone(), settings.clone());
            replies.push(handle(&c));
            let mut e = call("execute", tool, args.clone(), settings.clone());
            e.approved_class = Some(3);
            replies.push(handle(&e));
        }
        for tool in ["workspace.read", "workspace.list"] {
            replies.push(handle(&call(
                "execute",
                tool,
                args.clone(),
                settings.clone(),
            )));
        }
        replies
    }

    /// Every way the requests in this test name git's folder: refused as
    /// class 3 when classified, refused when executed or read, and git's
    /// folder unchanged. Found 2026-11-29 (B-97): a trailing dot, the stream
    /// suffix and the short name all reached `.git` and were rated class 1.
    #[test]
    fn every_name_for_git_s_folder_is_refused_and_leaves_it_unchanged() {
        let (dir, ws) = repo();
        let mut spellings: Vec<String> = [
            ".git/hooks/pre-commit",
            ".GIT/hooks/pre-commit",
            ".git::$INDEX_ALLOCATION/hooks/pre-commit",
            ".git:x",
            "a/../.git/hooks/pre-commit",
            "./.git/config",
        ]
        .map(String::from)
        .to_vec();
        if cfg!(windows) {
            spellings.extend(
                [
                    ".git./hooks/pre-commit",
                    ".git /hooks/pre-commit",
                    ".git../hooks/pre-commit",
                    ".git. /hooks/pre-commit",
                ]
                .map(String::from),
            );
            match short_name(&ws.git_dir) {
                Some(short) => spellings.push(format!("{short}/hooks/pre-commit")),
                None => eprintln!("this volume makes no 8.3 names: the short name is not tried"),
            }
        }
        // A link inside the workspace that leads into git's folder.
        let link = dir.path().join("link");
        #[cfg(windows)]
        {
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&link)
                .arg(&ws.git_dir)
                .output()
                .unwrap();
            assert!(made.status.success(), "could not make the junction");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ws.git_dir, &link).unwrap();
        spellings.push("link/hooks/pre-commit".into());

        let before = snapshot(&ws);
        for path in &spellings {
            let replies = try_everything(&ws, path);
            for (i, reply) in replies.iter().enumerate() {
                let refused = match reply {
                    ToolReply::Classified { class, .. } => *class == 3,
                    ToolReply::Error { .. } => true,
                    _ => false,
                };
                assert!(refused, "`{path}`, request {i}: not refused: {reply:?}");
            }
            assert_eq!(snapshot(&ws), before, "`{path}` changed git's folder");
        }
        assert!(
            !ws.git_dir.join("hooks").join("pre-commit").exists(),
            "a hook was planted"
        );
    }

    /// A write that fails after its checks, in git or on the disk, leaves
    /// git's folder unchanged too.
    #[test]
    fn a_failed_write_leaves_git_s_folder_unchanged() {
        let (_dir, ws) = repo();
        let settings = json!({ "root": ws.root });
        for (path, content) in [(".gitignore", "ignored.txt\n"), ("a.txt", "a")] {
            ws.execute(
                "workspace.write",
                &json!({ "path": path, "content": content }),
                None,
            )
            .unwrap();
        }
        let before = snapshot(&ws);
        // git refuses to add an ignored file; a file cannot hold a folder.
        for path in ["ignored.txt", "a.txt/b.txt"] {
            let reply = handle(&call(
                "execute",
                "workspace.write",
                json!({ "path": path, "content": "x" }),
                settings.clone(),
            ));
            assert!(
                matches!(reply, ToolReply::Error { .. }),
                "`{path}`: {reply:?}"
            );
            assert_eq!(snapshot(&ws), before, "`{path}` changed git's folder");
        }
    }

    /// The folder's `8.3` short name, when the volume made one.
    #[cfg(windows)]
    fn short_name(path: &Path) -> Option<String> {
        use std::os::windows::process::CommandExt;
        // `cmd` reads its own line: the quotes must reach it as they are.
        let out = Command::new("cmd")
            .raw_arg(format!(
                "/c for %I in (\"{}\") do @echo %~sI",
                path.display()
            ))
            .output()
            .ok()?;
        let short = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let name = Path::new(&short)
            .file_name()?
            .to_string_lossy()
            .into_owned();
        (!name.eq_ignore_ascii_case(".git")).then_some(name)
    }

    #[cfg(not(windows))]
    fn short_name(_: &Path) -> Option<String> {
        None
    }
}
