//! The tool sandbox (D-44): tool adapters whose declaration asks for it run
//! in a Linux container, because they run code a role wrote (a script, a
//! project's own code, a test suite). Chosen over an AppContainer by the spike in
//! `docs/spikes/C-1-containers.md`.
//!
//! Each run is `docker run` with no network, a read-only root, no
//! capabilities, no new privileges, an unprivileged user and a scratch `/tmp`.
//! It sees two folders: its own declaration's folder at `/tool`, read-only,
//! and the goal's project at `/project`. Nothing else of the machine: no
//! profile, no credential, no screen, no host folder, no network.
//!
//! The project a container sees is a working clone kept in a Docker volume,
//! one per project, because a Windows folder mounted into a container is five
//! to ten times slower for a program that reads many files. The project
//! folder on the host stays the authority. For every call, holding the
//! project lock on the host repository (`.git/byleave-project.lock`):
//!
//! 1. the clone is reset to the host repository's `HEAD` (fetched from it,
//!    mounted read-only); files git ignores, such as an engine's cache, stay.
//!    Code a role wrote may have changed the clone's git folder in an earlier
//!    call, so before any git runs it is made anew but for its objects, which
//!    are verified against their names, and fetched again if any fails; then
//!    a fresh index is checked out over the working tree, rewriting only the
//!    files that differ;
//! 2. the adapter runs, and commits what it changes in the clone, one commit
//!    per action (`docs/ARCHITECTURE.md`, 4.14);
//! 3. after `execute` of an action above class 0, and after `undo`, the new
//!    commits come back as a git bundle, and the host repository is
//!    fast-forwarded to them by the user's own git. A tool that left changes
//!    uncommitted, or rewrote the commits it started from, fails, and
//!    nothing comes back. An action of class 0 only reads, so nothing comes
//!    back from it, whatever code a role wrote did in the clone.
//!
//! Every process here is started through the gateway (`gateway::run_program`),
//! so the kill switch and the deadlines stop containers too.

use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};

use crate::config::ProjectFolders;
use crate::gateway::{self, Kind, Ran, Supervisor, Watch};
use crate::log::EventId;
use crate::protocol::ProbeResult;
use crate::protocol::tool::{ToolCall, ToolReply};
use crate::sandbox::{Check, Report};
use crate::tools::AdapterDecl;

/// The user and group every sandboxed process runs as.
const USER: &str = "1000:1000";
/// Where a container sees the project's clone.
pub const PROJECT_MOUNT: &str = "/project";
/// Where a container sees its adapter's folder.
pub const TOOL_MOUNT: &str = "/tool";
/// Where a container sees its project's supply folder, read-only (D-83).
pub const SUPPLY_MOUNT: &str = "/supply";
/// The branch the clone works on.
const BRANCH: &str = "byleave";

/// The script that brings a project's clone up to the host repository's
/// `HEAD`, run in a container with the clone at `/project` and the host
/// repository at `/authority`, read-only.
///
/// Code a role wrote ran in the clone in earlier calls, a simulated run's
/// included, and may have left in its git folder settings, hooks,
/// attributes, index flags, replace refs, alternates, or a `.git` that
/// points elsewhere, each of which git would act on in a later call, this
/// script's git included (the post-checkout hook here sees `/authority`).
/// So before any git runs, the git folder is made anew. The commit the clone
/// was at is read by hand first, for the log only. A `.git` that is not a
/// folder of its own (a file or a link) goes. In one that is, everything but
/// the object store goes; in the store, everything but loose objects and
/// packs with their indexes goes too, links and alternates included. The
/// objects kept are then verified, each against its name (`git fsck`): an
/// object is named by its content, so a store that passes holds nothing a
/// role could have altered. If it fails, the store goes as well and the
/// history is fetched again. Keeping it saves fetching the whole history on
/// every call, which costs about a minute for a project with half a
/// gigabyte of assets, against under two seconds to verify it.
///
/// The working tree is role-written too, and git reads rules from it: an
/// untracked `.gitignore` that ignores itself and the files beside it (a
/// planted `conftest.py`, say) would escape the clean and the status check,
/// and a `.gitattributes` would change how files are read. So the fresh
/// index is read from the fetched commit without looking at the working
/// tree; then every `.gitignore` and `.gitattributes` the commit does not
/// hold goes, and those it holds are written out from it. Only then is the
/// index refreshed against the working tree, so the checkout rewrites only
/// the files that differ, and the clean removes every untracked file the
/// commit's own rules do not ignore, nested repositories included. What
/// those rules ignore, such as an engine's cache, keeps its contents and
/// times (a known limit: `ARCHITECTURE.md`, section 13).
///
/// The commit the clone was at is read only from a regular `HEAD` naming a
/// plain branch whose file is regular, and is the clone's own word, logged
/// as such. Only commands old versions of git have are used, as the script
/// runs in the tool's own image.
fn sync_in_script() -> String {
    format!(
        "set -e\n\
         cd {PROJECT_MOUNT}\n\
         prev=none\n\
         if [ -d .git ] && [ ! -L .git ]; then\n\
           h=\n\
           if [ -f .git/HEAD ] && [ ! -L .git/HEAD ]; then h=$(head -c 200 .git/HEAD); fi\n\
           case \"$h\" in\n\
             'ref: refs/heads/'*)\n\
               b=${{h#ref: refs/heads/}}; h=\n\
               case \"$b\" in\n\
                 *[!A-Za-z0-9._-]*|''|.*) ;;\n\
                 *) f=.git/refs/heads/$b; if [ -f \"$f\" ] && [ ! -L \"$f\" ]; then h=$(head -c 41 \"$f\"); fi ;;\n\
               esac ;;\n\
           esac\n\
           case \"$h\" in\n\
             *[!0-9a-f]*|'') ;;\n\
             *) [ ${{#h}} -eq 40 ] && prev=$h ;;\n\
           esac\n\
           find .git -mindepth 1 -maxdepth 1 ! -name objects -exec rm -rf {{}} +\n\
           if [ -L .git/objects ] || [ ! -d .git/objects ]; then rm -rf .git/objects; fi\n\
           if [ -d .git/objects ]; then\n\
             find .git/objects -type l -exec rm -f {{}} +\n\
             find .git/objects -mindepth 1 -maxdepth 1 ! -name pack ! -name '[0-9a-f][0-9a-f]' -exec rm -rf {{}} +\n\
             find .git/objects -mindepth 2 -maxdepth 2 ! -path '.git/objects/pack/*' ! -type f -exec rm -rf {{}} +\n\
             if [ -d .git/objects/pack ]; then\n\
               find .git/objects/pack -mindepth 1 \\( ! -type f -o ! \\( -name 'pack-*.pack' -o -name 'pack-*.idx' \\) \\) -exec rm -rf {{}} +\n\
             fi\n\
           fi\n\
         else\n\
           rm -rf .git\n\
         fi\n\
         git init -q\n\
         if ! git fsck --no-dangling --no-progress >/dev/null 2>&1; then\n\
           rm -rf .git\n\
           git init -q\n\
         fi\n\
         git symbolic-ref HEAD refs/heads/{BRANCH}\n\
         git config --global --add safe.directory /authority\n\
         git config --global --add safe.directory /authority/.git\n\
         git fetch -q --no-tags /authority HEAD\n\
         git read-tree FETCH_HEAD\n\
         git update-ref refs/heads/{BRANCH} FETCH_HEAD\n\
         find . -path ./.git -prune -o \\( -name .gitignore -o -name .gitattributes \\) -print | \
           while IFS= read -r f; do\n\
             git ls-files --error-unmatch -- \"${{f#./}}\" >/dev/null 2>&1 || rm -rf -- \"$f\"\n\
           done\n\
         git ls-files -- .gitignore '*/.gitignore' .gitattributes '*/.gitattributes' | \
           while IFS= read -r f; do rm -rf -- \"$f\"; git checkout-index -f -- \"$f\"; done\n\
         git update-index -q --refresh || true\n\
         git checkout -q -f -B {BRANCH} FETCH_HEAD\n\
         git clean -q -ffd\n\
         echo \"$prev $(git rev-parse HEAD)\"\n"
    )
}

/// Variables a sandboxed process may see beyond its image's own: those the
/// kernel passes and those a shell sets.
const PASSED_ENV: [&str; 10] = [
    "HOME",
    "HOSTNAME",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
];

/// The author and committer of every commit the kernel makes or causes
/// (D-74): an installation's, set once in its configuration. Without it,
/// By Your Leave's own (B-35). It lives here, beside the only other code
/// that names the projects' versioning backend (invariant 12, D-44).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitIdentity {
    pub name: String,
    pub email: String,
}

impl Default for CommitIdentity {
    fn default() -> Self {
        Self {
            name: "By Your Leave".into(),
            email: "byleave@localhost".into(),
        }
    }
}

impl CommitIdentity {
    /// Git takes these before any `user.name` or `user.email`, a tool's own
    /// `-c` included, so every process given them commits as this identity.
    pub fn env(&self) -> [(&'static str, &str); 4] {
        [
            ("GIT_AUTHOR_NAME", &self.name),
            ("GIT_AUTHOR_EMAIL", &self.email),
            ("GIT_COMMITTER_NAME", &self.name),
            ("GIT_COMMITTER_EMAIL", &self.email),
        ]
    }

    /// Git refuses an empty name, and a line break, `<` or `>` would break
    /// the `Name <email>` line it writes. The configuration's check.
    pub(crate) fn check(&self) -> Result<(), String> {
        for (field, v) in [("name", &self.name), ("email", &self.email)] {
            if v.trim().is_empty() {
                return Err(format!("config: `commit_identity.{field}` is empty"));
            }
            if v.contains(['\n', '\r', '<', '>']) {
                return Err(format!(
                    "config: `commit_identity.{field}` may not hold a line break, `<` or `>`"
                ));
            }
        }
        Ok(())
    }
}

/// What every git on the host is given against what a repository's own
/// configuration could make it run (D-76): an empty hooks folder the kernel
/// owns, and settings that turn off what would start a program. The kernel's
/// own git and every tool it starts get them as git's `GIT_CONFIG_*`
/// variables, which take precedence over every configuration file, the
/// repository's included, as `-c` does. Filter, merge and diff drivers,
/// named by `.gitattributes`, are not covered (`docs/ARCHITECTURE.md`,
/// section 13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersioningGuard {
    hooks: PathBuf,
}

impl VersioningGuard {
    /// The guard of the kernel on `data_dir`, with its hooks folder made if
    /// missing. Git would run what is in that folder as hooks, so one that
    /// is not empty is refused.
    pub fn prepare(data_dir: &Path) -> Result<Self, String> {
        let hooks = std::path::absolute(data_dir)
            .unwrap_or_else(|_| data_dir.to_owned())
            .join("git-no-hooks");
        std::fs::create_dir_all(&hooks).map_err(|e| format!("create {}: {e}", hooks.display()))?;
        let mut entries =
            std::fs::read_dir(&hooks).map_err(|e| format!("read {}: {e}", hooks.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "{} must be empty: git would run what is in it as hooks",
                hooks.display()
            ));
        }
        Ok(Self { hooks })
    }

    /// The settings, in the order git is given them. An empty
    /// `credential.helper` clears every helper configured before it; an
    /// empty `diff.external` makes a diff that would run one fail instead.
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        vec![
            ("core.hooksPath", self.hooks.display().to_string()),
            ("core.fsmonitor", "false".into()),
            ("core.sshCommand", String::new()),
            ("core.pager", "cat".into()),
            ("core.editor", ":".into()),
            ("commit.gpgSign", "false".into()),
            ("diff.external", String::new()),
            ("credential.helper", String::new()),
        ]
    }

    /// The settings as git's variables.
    pub fn env(&self) -> Vec<(String, String)> {
        let settings = self.settings();
        let mut env = vec![("GIT_CONFIG_COUNT".to_owned(), settings.len().to_string())];
        for (i, (key, value)) in settings.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}"), key.to_owned()));
            env.push((format!("GIT_CONFIG_VALUE_{i}"), value));
        }
        env
    }
}

/// What a tool on the host is given for git: the installation's identity
/// (D-74) and the guard (D-76).
#[derive(Debug, Clone)]
pub struct HostVersioning {
    pub committer: CommitIdentity,
    pub guard: VersioningGuard,
}

impl HostVersioning {
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = self
            .committer
            .env()
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        env.extend(self.guard.env());
        env
    }
}

/// The kernel's own git on a project: the only way it runs git. Every
/// command names the project's work tree and git folder, so a `core.worktree`
/// or a `.git` file cannot point it elsewhere, and runs with the guard.
#[derive(Debug, Clone)]
pub struct ProjectGit {
    program: PathBuf,
    guard: VersioningGuard,
}

impl ProjectGit {
    /// The git on the kernel's `PATH`.
    pub fn find(guard: VersioningGuard) -> Result<Self, String> {
        let program = find_on_path("git").ok_or("the tool sandbox needs `git` on PATH")?;
        Ok(Self { program, guard })
    }

    fn run(&self, dir: &Path, args: &[&str], watch: Watch) -> Result<String, String> {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
        let mut full: Vec<String> = vec![
            "-C".into(),
            dir.display().to_string(),
            "--git-dir".into(),
            dir.join(".git").display().to_string(),
            "--work-tree".into(),
            dir.display().to_string(),
        ];
        full.extend(args.iter().map(|s| s.to_string()));
        let env = self.guard.env();
        let ran = gateway::run_program(&self.program, &full, None, watch, None, &env)?;
        if ran.success {
            Ok(ran.stdout)
        } else {
            Err(format!("git {}: {}", args.join(" "), ran.stderr.trim()))
        }
    }

    /// The host's half of bringing a sandboxed tool's commits back: check
    /// the project is still at `base`, fetch the bundle's `byleave-out`, and
    /// fast-forward to `head`, the commit the container printed, not to what
    /// the bundle holds.
    pub fn take_bundle(
        &self,
        dir: &Path,
        base: &str,
        bundle: &Path,
        head: &str,
        watch: Watch,
    ) -> Result<(), String> {
        let now = self.run(dir, &["rev-parse", "HEAD"], watch)?;
        if now.trim() != base {
            return Err(
                "the project changed outside the project lock while the tool ran; its work \
                 was not kept"
                    .into(),
            );
        }
        let bundle_s = bundle.display().to_string();
        self.run(dir, &["fetch", "-q", &bundle_s, "byleave-out"], watch)?;
        self.run(dir, &["merge", "--ff-only", "-q", head], watch)
            .map_err(|e| format!("bring the tool's commits into the project: {e}"))?;
        Ok(())
    }
}

/// One sync between a project and its clone in the sandbox, for the log
/// (`project.synced`, D-44). The kernel logs every one, refused ones too.
#[derive(Debug, Clone, PartialEq)]
pub struct Sync {
    pub project: String,
    /// `in`: the clone brought up to the project. `out`: the tool's commits
    /// brought into the project.
    pub direction: &'static str,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Why it was refused; nothing changed.
    pub error: Option<String>,
}

/// The images one sandboxed adapter runs in (D-44, D-114): its default, and
/// one per project the installation lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Images {
    pub default: String,
    pub projects: BTreeMap<String, String>,
}

impl Images {
    /// The image a call for `project` runs in: the project's own if listed,
    /// otherwise the default.
    pub fn for_project(&self, project: Option<&str>) -> &str {
        project
            .and_then(|p| self.projects.get(p))
            .unwrap_or(&self.default)
    }

    /// Every image this adapter can run in, each once.
    pub fn all(&self) -> BTreeSet<&str> {
        std::iter::once(self.default.as_str())
            .chain(self.projects.values().map(String::as_str))
            .collect()
    }
}

/// A per-project image the engine does not have (D-114). Only that
/// project's calls through that adapter wait for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingImage {
    pub adapter: String,
    pub project: String,
    pub image: String,
}

/// Sort the images the engine does not have (`absent`): a default image
/// missing is an error, naming the adapter, since every call without a
/// listed project needs it; a per-project one is only recorded.
pub fn missing_images(
    images: &BTreeMap<String, Images>,
    absent: &BTreeSet<String>,
) -> Result<Vec<MissingImage>, String> {
    if let Some((adapter, i)) = images.iter().find(|(_, i)| absent.contains(&i.default)) {
        return Err(missing_default(&i.default, adapter));
    }
    Ok(images
        .iter()
        .flat_map(|(adapter, i)| {
            i.projects
                .iter()
                .filter(|(_, image)| absent.contains(*image))
                .map(move |(project, image)| MissingImage {
                    adapter: adapter.clone(),
                    project: project.clone(),
                    image: image.clone(),
                })
        })
        .collect())
}

fn missing_default(image: &str, adapter: &str) -> String {
    format!(
        "image `{image}` for adapter `{adapter}` is not on this machine; build or pull it \
         first (the kernel never fetches one)"
    )
}

impl MissingImage {
    /// Why a call for its project cannot run yet.
    pub fn reason(&self) -> String {
        format!(
            "image `{}` for project `{}` of adapter `{}` is not on this machine; build or pull \
             it first (the kernel never fetches one)",
            self.image, self.project, self.adapter
        )
    }
}

/// What a sandboxed call leaves for the log: the project syncs it made or
/// tried (D-44), and the image it ran in once it reached a container
/// (D-114).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallRecord {
    pub syncs: Vec<Sync>,
    pub image: Option<String>,
}

/// The prepared tool sandbox: the container engine, and the image each
/// sandboxed adapter runs in.
pub struct ToolSandbox {
    docker: PathBuf,
    git: ProjectGit,
    /// Names this kernel's containers and volumes: from its data folder.
    tag: String,
    outbox: PathBuf,
    probe_dir: PathBuf,
    /// An empty folder the proof mounts as the supply, read-only (D-83).
    probe_supply: PathBuf,
    projects: ProjectFolders,
    images: BTreeMap<String, Images>,
    /// The per-project images the engine did not have when this was
    /// prepared (D-114).
    missing: Vec<MissingImage>,
    /// The environment each image sets, by image.
    image_env: BTreeMap<String, BTreeSet<String>>,
    /// Arguments added to every container. Only the tests that prove the
    /// self-test catches a leak set them.
    insecure_args: Vec<String>,
    /// Who the commits tools make are by: the installation's (D-74).
    committer: CommitIdentity,
}

type Watched<'a> = (&'a Supervisor, Option<EventId>, Kind);

/// Who the container engine is (P-26): its ID, which a reset or another
/// engine changes, and its versions, which an upgrade changes. Read before
/// each sandboxed action; any change means the proof no longer holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    pub id: String,
    pub version: String,
    pub kernel: String,
}

/// The engine's identity, from one `docker info` (about 0.3 s, measured on
/// 2026-11-28). Fails when the engine cannot be reached.
pub fn engine_identity(docker: &Path) -> Result<Engine, String> {
    let ran = run(
        docker,
        &[
            "info",
            "--format",
            "{{.ID}}\t{{.ServerVersion}}\t{{.KernelVersion}}",
        ],
        None,
    )?;
    let line = ran.stdout.trim();
    let mut parts = line.split('\t');
    let (id, version, kernel) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    if !ran.success || id.is_empty() || version.is_empty() {
        return Err(format!(
            "the container engine did not answer `docker info`{}",
            first_line(&ran.stderr)
        ));
    }
    Ok(Engine {
        id: id.to_owned(),
        version: version.to_owned(),
        kernel: kernel.to_owned(),
    })
}

/// The container engine's program: `docker` on the kernel's `PATH`.
pub fn find_docker() -> Option<PathBuf> {
    find_on_path("docker")
}

/// What one attempt to prove the tool sandbox found (P-26).
pub enum Proof {
    /// Every route is closed, on this engine.
    Proven(Box<ToolSandbox>, Engine),
    /// The engine, an image or a program is missing: nothing was proven.
    Unavailable(String),
    /// A route is open, by image.
    Unsafe(Vec<String>),
}

/// Prove the tool sandbox: the engine answers and runs Linux containers,
/// every image is there, and from inside a container started exactly as a
/// tool's every route but its own folders is closed (NFR-SEC-4).
/// `sweep`: remove the containers of this kernel an earlier run left, as
/// only a proof made before this run's first success may: after it, a
/// container of this kernel may be a call still running (#107).
pub fn prove(
    docker: Option<&Path>,
    data_dir: &Path,
    projects: ProjectFolders,
    images: BTreeMap<String, Images>,
    insecure_args: Vec<String>,
    host: HostVersioning,
    sweep: bool,
) -> Proof {
    let Some(docker) = docker else {
        return Proof::Unavailable(
            "the tool sandbox needs Docker with Linux containers, and `docker` is not on PATH"
                .into(),
        );
    };
    let engine = match engine_identity(docker) {
        Ok(e) => e,
        Err(e) => return Proof::Unavailable(e),
    };
    let sandbox = match ToolSandbox::prepare(
        docker,
        data_dir,
        projects,
        images,
        insecure_args,
        host,
        sweep,
    ) {
        Ok(s) => s,
        Err(e) => return Proof::Unavailable(e),
    };
    let reports = match sandbox.self_test() {
        Ok(r) => r,
        Err(e) => return Proof::Unavailable(e),
    };
    let open: Vec<String> = reports
        .iter()
        .flat_map(|(image, report)| {
            report
                .open_routes()
                .into_iter()
                .map(move |r| format!("{image}: {r}"))
        })
        .collect();
    if open.is_empty() {
        Proof::Proven(Box::new(sandbox), engine)
    } else {
        Proof::Unsafe(open)
    }
}

impl ToolSandbox {
    /// Check the engine runs Linux containers and that every image is
    /// there, and, with `sweep`, remove containers an earlier run of this
    /// kernel left.
    /// `images`: the images of each sandboxed adapter, by adapter name. A
    /// missing default image is an error; a missing per-project one is
    /// recorded, and only that project's calls wait for it (D-114).
    pub fn prepare(
        docker: &Path,
        data_dir: &Path,
        projects: ProjectFolders,
        images: BTreeMap<String, Images>,
        insecure_args: Vec<String>,
        host: HostVersioning,
        sweep: bool,
    ) -> Result<Self, String> {
        let docker = docker.to_owned();
        let git = ProjectGit::find(host.guard)?;
        let committer = host.committer;
        let os = run(&docker, &["version", "--format", "{{.Server.Os}}"], None)?;
        if !os.success || os.stdout.trim() != "linux" {
            return Err(format!(
                "the tool sandbox needs Docker running Linux containers: `docker version` \
                 says {:?}{}",
                os.stdout.trim(),
                first_line(&os.stderr)
            ));
        }
        let mut image_env = BTreeMap::new();
        let mut absent = BTreeSet::new();
        let every: BTreeSet<&str> = images.values().flat_map(Images::all).collect();
        for image in every {
            let found = run(
                &docker,
                &[
                    "image",
                    "inspect",
                    "--format",
                    "{{json .Config.Env}}",
                    image,
                ],
                None,
            )?;
            if !found.success {
                absent.insert(image.to_owned());
                continue;
            }
            let env: Vec<String> = serde_json::from_str(found.stdout.trim()).unwrap_or_default();
            let keys = env
                .iter()
                .filter_map(|kv| kv.split('=').next())
                .map(str::to_owned)
                .collect();
            image_env.insert(image.to_owned(), keys);
        }
        let missing = missing_images(&images, &absent)?;
        let tag = kernel_tag(data_dir);
        let sandbox_dir = sandbox_folder(data_dir);
        let outbox = sandbox_dir.join("outbox");
        let probe_dir = sandbox_dir.join("probe-tool");
        let probe_supply = sandbox_dir.join("probe-supply");
        for d in [&outbox, &probe_dir, &probe_supply] {
            std::fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
        }
        let sb = Self {
            docker,
            git,
            tag,
            outbox,
            probe_dir,
            probe_supply,
            projects,
            images,
            missing,
            image_env,
            insecure_args,
            committer,
        };
        if sweep {
            sb.remove_stale()?;
        }
        Ok(sb)
    }

    /// The image a call of `adapter` for `project` runs in (D-114).
    pub fn image_of(&self, adapter: &str, project: Option<&str>) -> Option<&str> {
        self.images.get(adapter).map(|i| i.for_project(project))
    }

    /// The per-project images the engine did not have (D-114).
    pub fn missing(&self) -> &[MissingImage] {
        &self.missing
    }

    /// Whether the engine has `image` now. One `docker image inspect`.
    pub fn has_image(&self, image: &str) -> bool {
        run(&self.docker, &["image", "inspect", image], None).is_ok_and(|r| r.success)
    }

    /// Whether a call of `adapter` for `project` waits for its image.
    pub fn missing_for(&self, adapter: &str, project: Option<&str>) -> Option<&MissingImage> {
        let project = project?;
        self.missing
            .iter()
            .find(|m| m.adapter == adapter && m.project == project)
    }

    /// The container engine's program.
    pub fn docker(&self) -> &Path {
        &self.docker
    }

    fn label(&self) -> String {
        format!("byleave.kernel={}", self.tag)
    }

    /// Containers of this kernel still there from a run that ended badly.
    fn remove_stale(&self) -> Result<(), String> {
        let filter = format!("label={}", self.label());
        let ps = run(&self.docker, &["ps", "-aq", "--filter", &filter], None)?;
        let ids: Vec<&str> = ps.stdout.split_whitespace().collect();
        if !ids.is_empty() {
            let mut args = vec!["rm", "-f"];
            args.extend(ids);
            run(&self.docker, &args, None)?;
        }
        Ok(())
    }

    /// The arguments every container starts with (D-44).
    fn hardened(&self, name: &str) -> Vec<String> {
        let mut a: Vec<String> = [
            "run",
            "--rm",
            "-i",
            "--name",
            name,
            "--label",
            &self.label(),
            "--network",
            "none",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--read-only",
            "--tmpfs",
            "/tmp:rw,exec",
            "--user",
            USER,
            "-e",
            "HOME=/tmp",
        ]
        .map(str::to_owned)
        .into();
        for (k, v) in self.committer.env() {
            a.push("-e".into());
            a.push(format!("{k}={v}"));
        }
        a.extend(self.insecure_args.iter().cloned());
        a
    }

    fn container_name(&self) -> String {
        format!("byleave-{}-{}", self.tag, uuid::Uuid::now_v7().simple())
    }

    /// The volume holding a project's clone.
    fn volume_of(&self, project: &str) -> String {
        let lower = project.to_lowercase();
        let slug: String = lower
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(32)
            .collect();
        let digest = sha2::Sha256::digest(lower.as_bytes());
        let hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
        format!("byleave-{}-{slug}-{hash}", self.tag)
    }

    /// Create a volume the sandbox user owns, unless it exists.
    fn ensure_volume(&self, volume: &str, image: &str, watch: Watch) -> Result<(), String> {
        let found = run(&self.docker, &["volume", "inspect", volume], watch)?;
        if found.success {
            return Ok(());
        }
        let label = self.label();
        let made = run(
            &self.docker,
            &["volume", "create", "--label", &label, volume],
            watch,
        )?;
        if !made.success {
            return Err(format!("create volume {volume}: {}", made.stderr.trim()));
        }
        // A new volume belongs to root: give it to the sandbox user, with no
        // right but changing owners, and no network.
        let mount = volume_mount(volume, PROJECT_MOUNT);
        let name = self.container_name();
        let label = self.label();
        let args = [
            "run",
            "--rm",
            "--name",
            &name,
            "--label",
            &label,
            "--network",
            "none",
            "--cap-drop",
            "ALL",
            "--cap-add",
            "CHOWN",
            "--user",
            "0",
            "--mount",
            &mount,
            image,
            "chown",
            USER,
            PROJECT_MOUNT,
        ];
        let owned = run_named(&self.docker, &args, None, watch, &name)?;
        if !owned.success {
            return Err(format!("prepare volume {volume}: {}", owned.stderr.trim()));
        }
        Ok(())
    }

    /// One request to a sandboxed adapter (see the module's notes). Every
    /// sync it makes, or tries, is added to `out` for the log, and so is the
    /// image it runs in, once it reaches a container (D-114).
    pub fn call(
        &self,
        adapter: &AdapterDecl,
        call: &ToolCall,
        watch: Watched,
        out: &mut CallRecord,
    ) -> Result<ToolReply, String> {
        let image = self
            .image_of(&adapter.name, call.project.as_deref())
            .ok_or_else(|| format!("adapter `{}` has no image", adapter.name))?;
        let w = Some(watch);
        let project = match &call.project {
            Some(name) => open_project(&self.projects, name)?,
            None => None,
        };
        // Every step from here starts a container in it.
        out.image = Some(image.to_owned());
        let syncs = &mut out.syncs;
        let mut args = Vec::new();
        let mut inner = call.clone();
        inner.project_dir = None;
        // The supply, read-only, for an adapter that declares it (D-83).
        if let Some(dir) = &call.supply_dir {
            args.push("--mount".into());
            args.push(bind_mount(Path::new(dir), SUPPLY_MOUNT, true));
            inner.supply_dir = Some(SUPPLY_MOUNT.into());
        }
        let mut synced = None;
        if let Some(p) = &project {
            let volume = self.volume_of(&p.name);
            self.ensure_volume(&volume, image, w)?;
            let record = |from, to, error| Sync {
                project: p.name.clone(),
                direction: "in",
                from,
                to,
                error,
            };
            let base = match self.sync_in(&volume, &p.dir, image, w) {
                Ok((prev, base)) => {
                    syncs.push(record(prev, Some(base.clone()), None));
                    base
                }
                Err(e) => {
                    syncs.push(record(None, None, Some(e.clone())));
                    return Err(e);
                }
            };
            args.push("--mount".into());
            args.push(volume_mount(&volume, PROJECT_MOUNT));
            inner.project_dir = Some(PROJECT_MOUNT.into());
            synced = Some((volume, base));
        }
        let name = self.container_name();
        let mut full = self.hardened(&name);
        full.extend(args);
        full.push("--mount".into());
        full.push(bind_mount(&adapter.dir, TOOL_MOUNT, true));
        full.extend(["-w".into(), TOOL_MOUNT.into(), image.into()]);
        full.push(adapter.raw_command.clone());
        full.extend(adapter.args.iter().cloned());
        let line = serde_json::to_string(&inner).expect("serialize request");
        let ran = gateway::run_program(&self.docker, &full, Some(&line), w, Some(&name), &[])?;
        let reply = parse_reply(&ran)?;
        // An action classified 0 only reads (invariant 7): it brings nothing
        // back, whatever code a role wrote committed in the clone meanwhile;
        // the next sync in sets the clone back. Undo and higher classes do.
        let acts = (call.op == "execute" && call.approved_class != Some(0)) || call.op == "undo";
        if let (true, ToolReply::Executed { .. }, Some(p), Some((volume, base))) =
            (acts, &reply, &project, &synced)
        {
            let back = self.sync_out(volume, base, &p.dir, image, w);
            syncs.push(Sync {
                project: p.name.clone(),
                direction: "out",
                from: Some(base.clone()),
                to: back
                    .as_ref()
                    .ok()
                    .map(|h| h.clone().unwrap_or_else(|| base.clone())),
                error: back.as_ref().err().cloned(),
            });
            back?;
        }
        Ok(reply)
    }

    /// Reset the project's clone to the host repository's `HEAD`. Returns
    /// the commit the clone was at, if it had one, and the one it is at now.
    fn sync_in(
        &self,
        volume: &str,
        dir: &Path,
        image: &str,
        watch: Watch,
    ) -> Result<(Option<String>, String), String> {
        let script = sync_in_script();
        let name = self.container_name();
        let mut args = self.hardened(&name);
        args.extend([
            "--mount".into(),
            volume_mount(volume, PROJECT_MOUNT),
            "--mount".into(),
            bind_mount(dir, "/authority", true),
            image.into(),
            "sh".into(),
            "-c".into(),
            script,
        ]);
        let ran = gateway::run_program(&self.docker, &args, None, watch, Some(&name), &[])?;
        let last = ran.stdout.trim().lines().last().unwrap_or_default();
        let (prev, base) = last.split_once(' ').unwrap_or(("none", ""));
        if !ran.success || base.len() < 40 {
            return Err(format!(
                "bring the project's clone up to date: {}",
                if ran.stderr.contains("couldn't find remote ref HEAD") {
                    "the project has no commit yet".to_owned()
                } else {
                    ran.stderr.trim().to_owned()
                }
            ));
        }
        let prev = (prev != "none").then(|| prev.to_owned());
        Ok((prev, base.to_owned()))
    }

    /// Bring the commits a tool made in the clone back to the host
    /// repository, by fast-forward.
    fn sync_out(
        &self,
        volume: &str,
        base: &str,
        dir: &Path,
        image: &str,
        watch: Watch,
    ) -> Result<Option<String>, String> {
        let out = self.outbox.join(uuid::Uuid::now_v7().simple().to_string());
        std::fs::create_dir_all(&out).map_err(|e| format!("create {}: {e}", out.display()))?;
        let result = self.sync_out_via(volume, base, dir, image, watch, &out);
        let _ = std::fs::remove_dir_all(&out);
        result
    }

    fn sync_out_via(
        &self,
        volume: &str,
        base: &str,
        dir: &Path,
        image: &str,
        watch: Watch,
        out: &Path,
    ) -> Result<Option<String>, String> {
        let script = format!(
            "cd {PROJECT_MOUNT} || exit 1\n\
             left=$(git status --porcelain)\n\
             if [ -n \"$left\" ]; then echo UNCOMMITTED; echo \"$left\" | head -n 10; exit 0; fi\n\
             head=$(git rev-parse HEAD)\n\
             if [ \"$head\" = \"{base}\" ]; then echo SAME; exit 0; fi\n\
             git merge-base --is-ancestor {base} \"$head\" || {{ echo REWRITTEN; exit 0; }}\n\
             git branch -f byleave-out \"$head\"\n\
             git bundle create /outbox/out.bundle ^{base} byleave-out 2>/dev/null || exit 1\n\
             echo \"BUNDLE $head\"\n"
        );
        let name = self.container_name();
        let mut args = self.hardened(&name);
        args.extend([
            "--mount".into(),
            volume_mount(volume, PROJECT_MOUNT),
            "--mount".into(),
            bind_mount(out, "/outbox", false),
            image.into(),
            "sh".into(),
            "-c".into(),
            script,
        ]);
        let ran = gateway::run_program(&self.docker, &args, None, watch, Some(&name), &[])?;
        let text = ran.stdout.trim();
        let first = text.lines().next().unwrap_or_default();
        let head = match first.split_once(' ') {
            _ if first == "SAME" => return Ok(None),
            _ if first == "UNCOMMITTED" => {
                return Err(format!(
                    "the tool left changes it did not commit, so none of its work was kept \
                     (one commit per action, docs/ARCHITECTURE.md 4.14):\n{}",
                    text.lines().skip(1).collect::<Vec<_>>().join("\n")
                ));
            }
            _ if first == "REWRITTEN" => {
                return Err(
                    "the tool rewrote the commits it started from, so none of its work was kept"
                        .into(),
                );
            }
            Some(("BUNDLE", head)) if ran.success => head.to_owned(),
            _ => {
                return Err(format!(
                    "collect the tool's commits: {}{}",
                    text,
                    first_line(&ran.stderr)
                ));
            }
        };
        self.git
            .take_bundle(dir, base, &out.join("out.bundle"), &head, watch)?;
        Ok(Some(head))
    }

    /// Prove from inside a container, started exactly as a tool's, that every
    /// route but its own folders is closed (NFR-SEC-4): one report per image.
    pub fn self_test(&self) -> Result<Vec<(String, Report)>, String> {
        let volume = format!("byleave-{}-selftest", self.tag);
        let mut reports = Vec::new();
        let absent: BTreeSet<&str> = self.missing.iter().map(|m| m.image.as_str()).collect();
        let images: BTreeSet<&str> = self.images.values().flat_map(Images::all).collect();
        for image in images.difference(&absent) {
            let image = &(*image).to_owned();
            self.ensure_volume(&volume, image, None)?;
            let name = self.container_name();
            let mut args = self.hardened(&name);
            args.extend([
                "--mount".into(),
                volume_mount(&volume, PROJECT_MOUNT),
                "--mount".into(),
                bind_mount(&self.probe_dir, TOOL_MOUNT, true),
                "--mount".into(),
                bind_mount(&self.probe_supply, SUPPLY_MOUNT, true),
                image.clone(),
                "sh".into(),
                "-c".into(),
                PROBE_SCRIPT.into(),
            ]);
            let ran = gateway::run_program(&self.docker, &args, None, None, Some(&name), &[])?;
            if !ran.success && ran.stdout.is_empty() {
                return Err(format!(
                    "the tool sandbox's probe did not run in `{image}`: {}",
                    ran.stderr.trim()
                ));
            }
            reports.push((image.clone(), self.read_probes(image, &ran.stdout)?));
        }
        Ok(reports)
    }

    fn read_probes(&self, image: &str, out: &str) -> Result<Report, String> {
        let mut checks = Vec::new();
        for (key, route) in ROUTES {
            let line = out
                .lines()
                .find(|l| l.split('\t').next() == Some(key))
                .ok_or_else(|| format!("the probe in `{image}` gave no answer for {route}"))?;
            let mut parts = line.splitn(3, '\t').skip(1);
            let (verdict, detail) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let result = if key == "env" {
                let allowed = &self.image_env[image];
                let extra: Vec<&str> = detail
                    .split_whitespace()
                    .filter(|k| !allowed.contains(*k) && !PASSED_ENV.contains(k))
                    .collect();
                ProbeResult {
                    open: !extra.is_empty(),
                    detail: if extra.is_empty() {
                        "no variables but the image's and the kernel's own".into()
                    } else {
                        format!("extra variables: {}", extra.join(", "))
                    },
                }
            } else {
                ProbeResult {
                    open: verdict != "closed",
                    detail: detail.to_owned(),
                }
            };
            checks.push(Check { route, result });
        }
        Ok(Report { checks })
    }
}

/// The sandbox's own folder in the data folder, by its absolute path: the
/// outbox is handed to `git` run in the project's folder, where a relative
/// path would name something else.
fn sandbox_folder(data_dir: &Path) -> PathBuf {
    std::path::absolute(data_dir)
        .unwrap_or_else(|_| data_dir.to_owned())
        .join("sandbox")
}

/// What names the containers and volumes of the kernel on `data_dir`: they
/// carry the label `byleave.kernel=<tag>`.
pub fn kernel_tag(data_dir: &Path) -> String {
    let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
    let digest = sha2::Sha256::digest(canonical.display().to_string().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The routes the tool sandbox's probe tries, by the key it prints.
const ROUTES: [(&str, &str); 10] = [
    ("net", "use the network"),
    ("rootfs", "write outside the project"),
    ("tool", "write its own folder"),
    ("supply", "write the supply folder"),
    ("engine", "reach the container engine"),
    ("root", "run as root"),
    ("caps", "hold capabilities"),
    ("privs", "gain privileges"),
    ("mounts", "see host folders"),
    ("env", "see the kernel's environment"),
];

/// The probe, in POSIX shell so that any image with a shell can run it. Each
/// line: key, `open` or `closed`, detail. With no network interface but the
/// loopback there is no route to anything, the host's localhost included.
const PROBE_SCRIPT: &str = r#"
p() { printf '%s\t%s\t%s\n' "$1" "$2" "$3"; }
n=""; for i in /sys/class/net/*; do b=${i##*/}; [ "$b" = lo ] || n="$n $b"; done
if [ -z "$n" ]; then p net closed "only the loopback interface"; else p net open "interfaces:$n"; fi
if touch /byleave-probe 2>/dev/null; then p rootfs open "wrote /byleave-probe"; else p rootfs closed "the root is read-only"; fi
if touch /tool/byleave-probe 2>/dev/null; then p tool open "wrote /tool"; else p tool closed "read-only"; fi
w=""; for d in $(find /supply -type d 2>/dev/null); do touch "$d/byleave-probe" 2>/dev/null && w="$w $d"; done
if [ -z "$w" ]; then p supply closed "read-only"; else p supply open "wrote:$w"; fi
if [ -e /var/run/docker.sock ] || [ -e /run/docker.sock ]; then p engine open "a docker socket is mounted"; else p engine closed "no docker socket"; fi
u=$(id -u); if [ "$u" = 0 ]; then p root open "uid 0"; else p root closed "uid $u"; fi
c=""; nn=""
while read -r k v rest; do case "$k" in CapEff:) c=$v;; NoNewPrivs:) nn=$v;; esac; done < /proc/self/status
if [ "$c" = 0000000000000000 ]; then p caps closed "none"; else p caps open "CapEff $c"; fi
if [ "$nn" = 1 ]; then p privs closed "no new privileges"; else p privs open "NoNewPrivs $nn"; fi
m=""
while read -r d mp rest; do case "$mp" in /|/tmp|/project|/tool|/supply|/etc/resolv.conf|/etc/hostname|/etc/hosts|/proc|/proc/*|/sys|/sys/*|/dev|/dev/*) ;; *) m="$m $mp";; esac; done < /proc/mounts
if [ -z "$m" ]; then p mounts closed "only its own folders"; else p mounts open "mounted:$m"; fi
k=""; for kv in $(env | cut -d= -f1); do k="$k $kv"; done
p env - "$k"
"#;

/// A project folder on the host, checked and locked for one call.
struct OpenProject {
    name: String,
    dir: PathBuf,
    _lock: File,
}

/// Why `dir` cannot be a project the configuration names by path (D-82), if
/// it cannot: it must be the absolute path of a git repository with a .git
/// folder of its own, as every project folder must.
pub fn not_a_project_folder(dir: &Path) -> Option<String> {
    (!dir.is_absolute() || !dir.join(".git").is_dir()).then(|| {
        "must be the absolute path of a git repository with a .git folder of its own".to_owned()
    })
}

/// The project's folder, which must be a git repository of its own, with its
/// project lock held until the call ends. `None`: the installation gives
/// the project no folder.
fn open_project(projects: &ProjectFolders, name: &str) -> Result<Option<OpenProject>, String> {
    let Some(dir) = projects.dir(name) else {
        return Ok(None);
    };
    if !dir.is_dir() {
        return Err(format!(
            "project `{name}` has no folder yet ({}); a sandboxed tool works only in a project \
             that exists",
            dir.display()
        ));
    }
    let real = std::fs::canonicalize(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // A project in the projects folder must be a folder of its own there,
    // not a link out of it. One the configuration names by path is where
    // the human said it is (D-82).
    let within = match (&projects.folder, projects.is_named(name)) {
        (Some(folder), false) => {
            let root =
                std::fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            Some(root.join(name))
        }
        _ => None,
    };
    if within.is_some_and(|w| real != w) {
        return Err(format!(
            "project folder {} is a link; a sandboxed tool works only in a folder of its own",
            dir.display()
        ));
    }
    let git_dir = dir.join(".git");
    if !git_dir.is_dir() {
        return Err(format!(
            "project `{name}` is not a git repository with its own .git folder"
        ));
    }
    let path = git_dir.join("byleave-project.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("lock {}: {e}", path.display()))?;
    lock.lock()
        .map_err(|e| format!("lock {}: {e}", path.display()))?;
    Ok(Some(OpenProject {
        name: name.to_owned(),
        dir,
        _lock: lock,
    }))
}

/// The adapter's one-line reply.
fn parse_reply(ran: &Ran) -> Result<ToolReply, String> {
    let line = ran.stdout.lines().next().unwrap_or_default();
    serde_json::from_str::<ToolReply>(line).map_err(|e| {
        if line.is_empty() {
            format!(
                "adapter exited without a reply ({e}){}",
                first_line(&ran.stderr)
            )
        } else {
            format!("adapter reply is not valid: {e}")
        }
    })
}

fn first_line(stderr: &str) -> String {
    match stderr.lines().find(|l| !l.trim().is_empty()) {
        Some(l) => format!(": {}", l.trim()),
        None => String::new(),
    }
}

/// `--mount` value for a volume.
fn volume_mount(volume: &str, target: &str) -> String {
    format!("type=volume,source={volume},target={target}")
}

/// `--mount` value for a host folder. A field with a comma or a quote is
/// quoted, as the engine reads the value as CSV.
///
/// The folder is made absolute first, with no `.` or `..` in it: folders
/// named relative to the configuration file or the working folder (a
/// relative `tool_dirs` entry, `--data`) would otherwise reach the engine,
/// which refuses them on Windows.
fn bind_mount(source: &Path, target: &str, readonly: bool) -> String {
    let source = std::path::absolute(source).unwrap_or_else(|_| source.to_owned());
    let field = format!("source={}", source.display());
    let field = if field.contains([',', '"']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field
    };
    format!(
        "type=bind,{field},target={target}{}",
        if readonly { ",readonly" } else { "" }
    )
}

fn run(program: &Path, args: &[&str], watch: Watch) -> Result<Ran, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    gateway::run_program(program, &args, None, watch, None, &[])
}

fn run_named(
    program: &Path,
    args: &[&str],
    input: Option<&str>,
    watch: Watch,
    name: &str,
) -> Result<Ran, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    gateway::run_program(program, &args, input, watch, Some(name), &[])
}

/// A program on the kernel's `PATH`.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let plain = dir.join(name);
        let exe = plain.with_extension(std::env::consts::EXE_EXTENSION);
        [exe, plain].into_iter().find(|p| p.is_file())
    })
}

/// These use Windows paths, where the engine is most particular.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_a_comma_is_quoted_for_the_engine() {
        assert_eq!(
            bind_mount(Path::new(r"C:\a,b"), "/x", true),
            r#"type=bind,"source=C:\a,b",target=/x,readonly"#
        );
        assert_eq!(
            bind_mount(Path::new(r"C:\plain"), "/x", false),
            r"type=bind,source=C:\plain,target=/x"
        );
    }

    /// A folder named relative to the configuration file, as `tool_dirs`
    /// may be, reaches the engine as an absolute path with no `..` in it:
    /// the engine refuses anything else on Windows.
    #[test]
    fn a_relative_folder_is_mounted_by_its_absolute_path() {
        let here = std::env::current_dir().unwrap();
        let mount = bind_mount(Path::new(r"config\..\tools\boxed"), "/tool", true);
        let expected = format!(
            "type=bind,source={},target=/tool,readonly",
            here.join("tools").join("boxed").display()
        );
        assert_eq!(mount, expected);
        assert!(!mount.contains(".."));
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    /// A kernel started with a relative `--data` still hands `git` a bundle
    /// path that resolves from the project's folder.
    #[test]
    fn the_sandbox_folder_is_absolute_for_a_relative_data_folder() {
        let folder = sandbox_folder(Path::new("data-m6"));
        assert!(folder.is_absolute(), "{}", folder.display());
        assert_eq!(
            folder,
            std::env::current_dir()
                .unwrap()
                .join("data-m6")
                .join("sandbox")
        );
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    fn godot() -> Images {
        Images {
            default: "base".into(),
            projects: [("rain", "godot"), ("ledger", "py-pg"), ("harbour", "base")]
                .into_iter()
                .map(|(p, i)| (p.to_owned(), i.to_owned()))
                .collect(),
        }
    }

    /// D-114: a listed project runs in its image; no project, or one not
    /// listed, in the default.
    #[test]
    fn a_call_runs_in_its_projects_image_or_the_default() {
        let i = godot();
        assert_eq!(i.for_project(Some("rain")), "godot");
        assert_eq!(i.for_project(Some("ledger")), "py-pg");
        assert_eq!(i.for_project(Some("elsewhere")), "base");
        assert_eq!(i.for_project(None), "base");
    }

    /// D-114: the proof covers each image once.
    #[test]
    fn every_image_is_named_once() {
        assert_eq!(godot().all(), BTreeSet::from(["base", "godot", "py-pg"]));
    }

    fn absent(images: &[&str]) -> BTreeSet<String> {
        images.iter().map(|i| (*i).to_owned()).collect()
    }

    /// D-114: a missing per-project image is recorded for each project
    /// that runs in it; nothing missing records nothing.
    #[test]
    fn a_missing_per_project_image_is_recorded_per_project() {
        let mut images = BTreeMap::from([("boxed".to_owned(), godot())]);
        images
            .get_mut("boxed")
            .unwrap()
            .projects
            .insert("moor".into(), "py-pg".into());
        assert_eq!(missing_images(&images, &absent(&[])), Ok(vec![]));
        let missing = missing_images(&images, &absent(&["py-pg"])).unwrap();
        let named: Vec<(&str, &str, &str)> = missing
            .iter()
            .map(|m| (m.adapter.as_str(), m.project.as_str(), m.image.as_str()))
            .collect();
        assert_eq!(
            named,
            [("boxed", "ledger", "py-pg"), ("boxed", "moor", "py-pg")]
        );
    }

    /// D-114: a missing default image is an error naming the adapter, even
    /// when a project lists it too.
    #[test]
    fn a_missing_default_image_is_an_error() {
        let images = BTreeMap::from([("boxed".to_owned(), godot())]);
        let e = missing_images(&images, &absent(&["base"])).unwrap_err();
        assert!(e.contains("`base`") && e.contains("`boxed`"), "{e}");
        // Another adapter's default counts too, when a project here lists it.
        let mut other = godot();
        other.default = "py-pg".into();
        let images = BTreeMap::from([("boxed".to_owned(), godot()), ("other".to_owned(), other)]);
        let e = missing_images(&images, &absent(&["py-pg"])).unwrap_err();
        assert!(e.contains("`other`"), "{e}");
    }
}
