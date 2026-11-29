//! D-76 (P-34): every git on a project runs nothing the repository's own
//! configuration names. The kernel's git (the host's half of a sandboxed
//! tool's sync) and the workspace tool's get the guard as git's
//! `GIT_CONFIG_*` variables, and name the work tree and git folder.
//!
//! Each test plants, in a fresh repository, a hook under every name and the
//! settings that start a program, each writing its own marker file. Plain
//! git is shown to run them first, so a plant that does nothing cannot pass
//! for a guard that works. Filter drivers are the known limit
//! (`docs/ARCHITECTURE.md`, section 13), and a test says they still run.

use by_your_leave::container::{CommitIdentity, HostVersioning, ProjectGit, VersioningGuard};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HOOKS: [&str; 22] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "post-index-change",
];

/// What an adapter gets from the kernel's environment (`gateway.rs`,
/// `ADAPTER_ENV`), and no terminal prompt for the credential trigger.
fn adapter_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = ["SystemRoot", "TEMP", "TMP", "LOCALAPPDATA", "PATH"]
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
        .collect();
    env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    env
}

fn guarded_env(guard: &VersioningGuard) -> Vec<(String, String)> {
    let mut env = adapter_env();
    env.extend(
        HostVersioning {
            committer: CommitIdentity::default(),
            guard: guard.clone(),
        }
        .env(),
    );
    env
}

/// Plain git, for setting up; it must succeed.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// git with exactly `env`, whatever it returns.
fn git_with(dir: &Path, env: &[(String, String)], args: &[&str], input: Option<&str>) {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    if let (Some(mut stdin), Some(text)) = (child.stdin.take(), input) {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().unwrap();
}

fn repo(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "start"]);
    dir
}

/// A program file that writes `marker` and exits with `code`.
fn script(path: &Path, marker: &str, code: u8) {
    std::fs::write(
        path,
        format!("#!/bin/sh\necho ran > '{marker}'\nexit {code}\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Markers are named for what wrote them.
struct Markers(PathBuf);

impl Markers {
    fn new(root: &Path) -> Self {
        let dir = root.join("markers");
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn at(&self, name: &str) -> String {
        self.0.join(name).display().to_string().replace('\\', "/")
    }
    fn written(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// Every hook, and every setting the guard overrides that starts a program.
fn plant(dir: &Path, m: &Markers, scripts: &Path) {
    let hooks = dir.join(".git").join("hooks");
    // Hooks that succeed, so that git goes on to what comes after them.
    for name in HOOKS {
        script(&hooks.join(name), &m.at(name), 0);
    }
    let shell = |name: &str| format!("echo ran > '{}'; exit 1", m.at(name));
    git(dir, &["config", "core.fsmonitor", &shell("fsmonitor")]);
    git(dir, &["config", "core.editor", &shell("editor")]);
    git(dir, &["config", "core.pager", &shell("pager")]);
    git(dir, &["config", "core.sshCommand", &shell("ssh")]);
    git(dir, &["config", "diff.external", &shell("diff-external")]);
    let gpg = scripts.join("gpg.sh");
    script(&gpg, &m.at("gpg"), 1);
    git(dir, &["config", "commit.gpgSign", "true"]);
    git(
        dir,
        &[
            "config",
            "gpg.program",
            &gpg.display().to_string().replace('\\', "/"),
        ],
    );
    // The empty helper first clears the system's own, which would prompt.
    git(dir, &["config", "--add", "credential.helper", ""]);
    let helper = format!("!echo ran > '{}'; true", m.at("credential"));
    git(dir, &["config", "--add", "credential.helper", &helper]);
}

/// Commands that start each planted program, run with `env`.
fn trigger(dir: &Path, env: &[(String, String)]) {
    std::fs::write(dir.join("t.txt"), "one\n").unwrap();
    git_with(dir, env, &["add", "t.txt"], None);
    git_with(dir, env, &["status"], None);
    git_with(dir, env, &["commit", "-q", "-m", "t"], None);
    git_with(dir, env, &["commit", "--allow-empty"], None);
    std::fs::write(dir.join("t.txt"), "two\n").unwrap();
    git_with(dir, env, &["diff"], None);
    let ask = "protocol=https\nhost=example.invalid\n\n";
    git_with(dir, env, &["credential", "fill"], Some(ask));
    git_with(dir, env, &["ls-remote", "ssh://example.invalid/x"], None);
}

fn guard_in(root: &Path) -> VersioningGuard {
    VersioningGuard::prepare(&root.join("data")).unwrap()
}

#[test]
fn plain_git_runs_what_a_repository_plants_and_the_guarded_git_runs_none_of_it() {
    let root = tempfile::tempdir().unwrap();
    let guard = guard_in(root.path());

    let m = Markers::new(&root.path().join("plain"));
    let dir = repo(root.path(), "plain-repo");
    plant(&dir, &m, &m.0);
    trigger(&dir, &adapter_env());
    let ran = m.written();
    for expected in [
        "pre-commit",
        "prepare-commit-msg",
        "post-index-change",
        "fsmonitor",
        "gpg",
        "editor",
        "diff-external",
        "credential",
        "ssh",
    ] {
        assert!(
            ran.iter().any(|r| r == expected),
            "the plant `{expected}` did not run under plain git, so it proves nothing; \
             what ran: {ran:?}"
        );
    }

    let m = Markers::new(&root.path().join("guarded"));
    let dir = repo(root.path(), "guarded-repo");
    plant(&dir, &m, &m.0);
    trigger(&dir, &guarded_env(&guard));
    let ran: Vec<String> = m.written().into_iter().filter(|n| n != "gpg.sh").collect();
    assert!(ran.is_empty(), "the guarded git ran: {ran:?}");
}

/// No terminal here, so no git starts a pager whatever its settings: the
/// guard's own value is checked instead.
#[test]
fn the_guard_names_every_setting_it_overrides() {
    let root = tempfile::tempdir().unwrap();
    let guard = guard_in(root.path());
    let keys: Vec<&str> = guard.settings().iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        [
            "core.hooksPath",
            "core.fsmonitor",
            "core.sshCommand",
            "core.pager",
            "core.editor",
            "commit.gpgSign",
            "diff.external",
            "credential.helper",
        ]
    );
    let env = guard.env();
    assert_eq!(env[0], ("GIT_CONFIG_COUNT".into(), "8".into()));
    assert!(env.contains(&("GIT_CONFIG_KEY_3".into(), "core.pager".into())));
    assert!(env.contains(&("GIT_CONFIG_VALUE_3".into(), "cat".into())));
}

#[test]
fn a_hooks_folder_that_is_not_empty_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    VersioningGuard::prepare(&data).unwrap();
    std::fs::write(data.join("git-no-hooks").join("pre-commit"), "#!/bin/sh\n").unwrap();
    let e = VersioningGuard::prepare(&data).unwrap_err();
    assert!(e.contains("must be empty"), "{e}");
}

fn workspace_tool() -> PathBuf {
    static BUILT: std::sync::Once = std::sync::Once::new();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .unwrap()
        .join(if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        });
    BUILT.call_once(|| {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["build", "-q", "-p", "by-your-leave-tool-workspace"]);
        if dir.ends_with("release") {
            cmd.arg("--release");
        }
        assert!(cmd.status().unwrap().success(), "could not build the tool");
    });
    dir.join(format!(
        "byleave-tool-workspace{}",
        std::env::consts::EXE_SUFFIX
    ))
}

/// One request to the workspace tool, started as the gateway starts it.
fn tool(env: &[(String, String)], call: Value) -> Value {
    let mut child = Command::new(workspace_tool())
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{call}").unwrap();
    let out = child.wait_with_output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn request(op: &str, tool: &str, root: &Path, args: Value, result: Option<Value>) -> Value {
    json!({
        "protocol": by_your_leave::protocol::PROTOCOL_VERSION,
        "op": op,
        "tool": tool,
        "arguments": args,
        "settings": { "root": root },
        "approved_class": 1,
        "action": null,
        "result": result,
    })
}

#[test]
fn the_workspace_tool_and_the_sync_run_nothing_a_repository_plants() {
    let root = tempfile::tempdir().unwrap();
    let guard = guard_in(root.path());
    let env = guarded_env(&guard);
    let m = Markers::new(root.path());
    let project = repo(root.path(), "project");
    // The tool's clone in the sandbox, made before the plant, as git never
    // copies hooks or settings into a clone.
    let clone = root.path().join("clone");
    git(
        root.path(),
        &["clone", "-q", &project.display().to_string(), "clone"],
    );
    plant(&project, &m, &m.0);
    // And the work tree moved elsewhere: a write as the kernel's account to
    // wherever the repository says.
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let moved = elsewhere.display().to_string().replace('\\', "/");
    git(&project, &["config", "core.worktree", &moved]);
    // Compared by real path: a temporary folder may be named by its short
    // name (`RUNNER~1`), and git prints the long one.
    let toplevel = git(&project, &["rev-parse", "--show-toplevel"]);
    assert_eq!(
        std::fs::canonicalize(toplevel).unwrap(),
        std::fs::canonicalize(&elsewhere).unwrap(),
        "the plant moves plain git's work tree"
    );

    let a = json!({ "path": "a.txt", "content": "a\n" });
    let b = json!({ "path": "b.txt", "content": "b\n" });
    let replies = [
        tool(
            &env,
            request("classify", "workspace.write", &project, a.clone(), None),
        ),
        tool(
            &env,
            request("simulate", "workspace.write", &project, a.clone(), None),
        ),
        tool(
            &env,
            request("execute", "workspace.write", &project, a.clone(), None),
        ),
    ];
    for r in &replies {
        assert_ne!(r["status"], "error", "{r}");
    }
    let undo = tool(
        &env,
        request(
            "undo",
            "workspace.write",
            &project,
            a,
            Some(replies[2]["result"].clone()),
        ),
    );
    assert_ne!(undo["status"], "error", "{undo}");
    for (op, t) in [
        ("execute", "workspace.write"),
        ("execute", "workspace.delete"),
    ] {
        let r = tool(&env, request(op, t, &project, b.clone(), None));
        assert_ne!(r["status"], "error", "{op} {t}: {r}");
    }

    // The host's half of a sync: a commit made in the clone, brought back
    // through a bundle, by fast-forward.
    let base = git(&project, &["rev-parse", "HEAD"]);
    git(&clone, &["pull", "-q", "--ff-only"]);
    std::fs::write(clone.join("c.txt"), "c\n").unwrap();
    git(&clone, &["add", "c.txt"]);
    git(&clone, &["commit", "-q", "-m", "boxed"]);
    git(&clone, &["branch", "-f", "byleave-out"]);
    let head = git(&clone, &["rev-parse", "HEAD"]);
    let bundle = root.path().join("out.bundle");
    let range = format!("^{base}");
    git(
        &clone,
        &[
            "bundle",
            "create",
            &bundle.display().to_string(),
            &range,
            "byleave-out",
        ],
    );
    ProjectGit::find(guard.clone())
        .unwrap()
        .take_bundle(&project, &base, &bundle, &head, None)
        .unwrap();

    assert_eq!(
        git(&project, &["--work-tree", ".", "rev-parse", "HEAD"]),
        head
    );
    assert!(
        project.join("c.txt").exists(),
        "the sync's file is in the project"
    );
    assert_eq!(
        std::fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "nothing was written where the repository moved the work tree"
    );
    let ran: Vec<String> = m.written().into_iter().filter(|n| n != "gpg.sh").collect();
    assert!(
        ran.is_empty(),
        "the tool's or the kernel's git ran: {ran:?}"
    );
}

/// The known limit (`docs/ARCHITECTURE.md`, section 13): a filter driver
/// that `.gitattributes` names and the repository's settings define still
/// runs. When this test fails, the limit is gone: take it out of the
/// documents.
#[test]
fn known_limit_a_filter_driver_still_runs() {
    let root = tempfile::tempdir().unwrap();
    let guard = guard_in(root.path());
    let m = Markers::new(root.path());
    let project = repo(root.path(), "project");
    std::fs::write(project.join(".gitattributes"), "*.txt filter=probe\n").unwrap();
    let clean = format!("echo ran > '{}'; cat", m.at("filter"));
    git(&project, &["config", "filter.probe.clean", &clean]);
    let a = json!({ "path": "a.txt", "content": "a\n" });
    let r = tool(
        &guarded_env(&guard),
        request("execute", "workspace.write", &project, a, None),
    );
    assert_ne!(r["status"], "error", "{r}");
    assert_eq!(m.written(), ["filter"], "the filter driver no longer runs");
}

/// Only these start git: the workspace tool's `git_command` and the
/// kernel's `ProjectGit`. Anything else that started it would run without
/// the guard.
#[test]
fn git_is_started_in_one_place_in_each_program() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut spawns = Vec::new();
    let mut found = Vec::new();
    for krate in std::fs::read_dir(crates).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            scan(&src, &mut |file, text| {
                let code = text
                    .split("#[cfg(test)]")
                    .next()
                    .unwrap()
                    .split("#[cfg(all(test")
                    .next()
                    .unwrap();
                let name = file.strip_prefix(crates).unwrap().display().to_string();
                for _ in code.matches("Command::new(\"git\")") {
                    spawns.push(name.replace('\\', "/"));
                }
                for _ in code.matches("find_on_path(\"git\")") {
                    found.push(name.replace('\\', "/"));
                }
            });
        }
    }
    assert_eq!(spawns, ["by-your-leave-tool-workspace/src/main.rs"]);
    assert_eq!(found, ["by-your-leave/src/container.rs"]);
}

fn scan(dir: &Path, f: &mut dyn FnMut(&Path, &str)) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            scan(&p, f);
        } else if p.extension().is_some_and(|x| x == "rs") {
            f(&p, &std::fs::read_to_string(&p).unwrap());
        }
    }
}
