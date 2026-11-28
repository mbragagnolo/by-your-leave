# Spike P-25: the kernel as a Windows service under its own account

**Date:** 2026-11-28. **Question:** can the kernel run as a Windows service under an account of its own, with the owner's account as a client of the human channel (an amendment to D-69)? What breaks, what it costs, and whether the screen-capture known limit (D-44, `ARCHITECTURE.md` section 13) still applies in the service session.

**Machine:** Windows 11 Pro 26200, NVIDIA Quadro RTX 4000, Docker Desktop 29.1.2 (WSL2), Ollama 0.18.0 installed in the owner's profile, Bitdefender. User Account Control at Windows' default.

**Set-up.**
- A local account, `prospero-kernel`: not an administrator, with the right to log on as a service, and a member of `docker-users`.
- A service, `ProsperoSpike`, running as that account. It is a small wrapper (`spikes/kernel-service` on the branch `spike/kernel-service`) that runs `prospero run` and ends its process tree when the service stops.
- The kernel binaries are v0.12.0 with the spike's changes behind environment variables (below).
- One installation with three packs:
  - `files`: a workspace write to a project the owner's account owns;
  - `boxed`: one action in the tool sandbox, which commits to that project;
  - `local`: one answer from `llama3.2:3b` through an Ollama the kernel starts (D-37).
- Every run was first made under the owner's account, where all three work. That is the baseline.

## Results

| Test | Result | Needed |
|---|---|---|
| Agent sandbox and its self-test | **Fails as built**: every agent process exits with `0xC0000142` (DLL initialisation failed) | Two kernel changes, then every route is closed |
| Screen-capture known limit | **Does not apply** in the service session | Nothing |
| Docker Desktop and the tool sandbox, owner signed in | Works | The owner's account must read the tool sandbox's mounts |
| Docker Desktop, **no one signed in** | **Gone** within a minute of signing out; the kernel refuses to start | No fix found in the spike |
| Project folder and git across accounts | The kernel's own git works once it trusts the repository; the workspace tool **does not** | A kernel or installation change |
| Local model service | Works, on the GPU, signed in or out | The models folder and Ollama readable by the kernel account |
| Credentials in the kernel account's store | Works: written, read and deleted in the service session | A way to store the key as that account |
| Device enrolment and signed approvals | Works across the two accounts | The owner on the human channel's access rule |

### The agent sandbox

A service runs in session 0, on a window station of its own (`Service-0x2-...$`), not on `winsta0`.

1. **The private desktop names the wrong window station.** `private_desktop` creates the desktop on the process's own window station but tells the agent it is on `winsta0\prospero-<pid>`. Named on the right station, the agent still failed.
2. **The profile needs access to the window station.** On `winsta0`, Windows already grants it. A service's window station grants nothing to an AppContainer.
   - Granted `ENUMDESKTOPS`, `READATTRIBUTES`, `ACCESSGLOBALATOMS`, `ENUMERATE` and `READ_CONTROL` (`0x20123`), the agent starts.
   - The same without `READ_CONTROL` fails.
   - Neither `READSCREEN` nor clipboard access is needed.
   - Integrity labels made no difference: the station has no access control on its label, the desktop none, and setting both to Low changed nothing.

With both changes, `prospero sandbox check` run as the kernel account in the service session closes every route: the log, the data folder, the credential store, the network, both channels, the user's windows, the screen, the clipboard and the user's desktop.

### The screen-capture known limit

| Probe | Kernel as the owner, on the owner's desktop | Kernel as a service |
|---|---|---|
| Enter the user's desktop | **KNOWN:** opened, found the canary window and copied a 3440×1440 screen | closed: `OpenInputDesktop` fails ("incorrect function"); session 0 has no input desktop |
| Copy the screen | closed | closed: "invalid handle" |
| The kernel account's own process, not sandboxed, copying the screen | (not applicable) | fails: "invalid handle" |

An agent of a kernel running as a service cannot see the owner's screen, and neither can anything else running as the kernel's account. Session 0 isolation closes the route that D-44 left open.

### Docker Desktop and the tool sandbox

- **Signed in.** The kernel account reaches Docker Desktop's engine through `docker-users`, on the default pipe `docker_engine`. The account has no Docker settings of its own, so it does not use Docker Desktop's `desktop-linux` context. Containers start, and the tool sandbox's commit came back by fast-forward.
- **Bind mounts are read as the signed-in user,** not as the kernel's account: Docker Desktop's file sharing runs in the owner's session.
  - The kernel closes its data folder to other accounts (NFR-SEC-3), so mounting `data\sandbox\probe-tool` failed with "Access is denied".
  - Granting the owner's account access to that folder and to `outbox` was not enough. The next run failed with `stat /run/desktop/mnt/host/f/.../probe-tool: permission denied`, because the path through the data folder and `data\sandbox` was closed too.
  - It worked once the owner's account could read and traverse those two folders, with nothing inherited by what is in them.

  What the owner's account could reach in the end:

  | Folder | Owner's access | Inherited | Why | What is in it |
  |---|---|---|---|---|
  | `data` | read, list, traverse | no, the folder only | the command line names the channel from its full path; Docker's path to the mounts | `log.db` and the rest, whose own rule stays the kernel's account, SYSTEM and the Administrators (checked: `log.db` has no other entry). The owner sees the names, not the contents |
  | `data\sandbox` | read, list, traverse | no, the folder only | Docker's path to the mounts | the agent's binary folder, the two below |
  | `data\sandbox\probe-tool` | read and execute | yes | mounted read-only into the start-up probe | the probe script the kernel writes at each start. Read-only matters: a writable probe could report every route closed |
  | `data\sandbox\outbox` | modify | yes | mounted read-write: the container writes the bundle | one bundle per sync, deleted after |

  The outbox can only be written, not read-only, while the bundle comes back through a mount. A process running as the owner could spoil a sync through it, but not forge one: the kernel fast-forwards only to the commit id the container printed (`merge --ff-only <head>`), not to what the bundle holds. Neither mount needs to be under the data folder. Both might not need a mount at all, if the bundle came back on the container's output and the probe went in on its input; that was not tried.
- **No one signed in.** The service ran a check every minute after the owner signed out.
  - At 14:59, still signed in: the engine answered.
  - From 15:00 to 15:05: `open //./pipe/docker_engine: The system cannot find the file specified`.
  - A kernel started at 15:05 refused to run: "the tool sandbox needs Docker running Linux containers". This is its start-up check, as designed.

  Docker Desktop's engine lives and dies with the owner's session. A kernel with a sandboxed tool therefore cannot run without the owner signed in, and one already running would fail every sandboxed action from then on. The spike did not try alternatives: an engine in a WSL distribution of the kernel's account, another container engine, or a Docker Desktop setting.
- **A missing engine stops the whole kernel, today and not only as a service.** `prepare_tool_sandbox` checks the tool sandbox whenever any registered tool asks for it, whether or not a loaded pack grants that tool, and refuses to start without Docker. A pack that never runs a sandboxed tool, a house organiser for one, is down with it. Proposed (product owner, after the spike), not built:
  - an open route still refuses the start (NFR-SEC-4 unchanged);
  - an engine that is missing only makes the tool sandbox unavailable;
  - a sandboxed action is then held for the human (as a budget is, B-84) or rejected, with the reason;
  - the full check runs again before the next sandboxed action, rather than by polling (invariant 11).

  This changes D-44's start-up rule, so it is a decision of its own, useful with or without P-25.

### The project folder and git

- **The project must be writable by both accounts.** The test folder was on a drive where every signed-in account may write; a project in the owner's profile would be closed to the kernel's account.
- **git refuses a repository another account owns** ("detected dubious ownership"). Two cases differ:
  - **The kernel's own git** (the version tool and the tool sandbox's sync) runs with the user's settings (`HELPER_ENV`). Once the kernel account's global git settings named the repository in `safe.directory`, the commit came back by fast-forward.
  - **A tool adapter**, here the workspace tool, gets only `SystemRoot`, `TEMP`, `TMP`, `LOCALAPPDATA` and `PATH`, so it never reads those settings. Its `git rev-parse` failed. The class could not be worked out, so the action was escalated (the safe failure), and once approved it failed.

  The fix proposed (product owner, after the spike): every git command on a project names the trusted repository itself, as `git -c safe.directory=<project> ...`, for a project under the `projects` folder the human configured. That covers the workspace tool, the version tool and the tool sandbox's sync alike. Adapters keep their cleared environment, and nothing relies on the account's settings. git honours `safe.directory` given on the command line: it is "protected configuration" (the command scope), per the git 2.38 documentation. Not tried in the spike. A machine-wide `safe.directory`, or projects owned by the kernel's account, were the alternatives.
- **Who owns what the kernel writes.** After the kernel's fast-forward, `boxed.txt`, the newest object and `refs/heads/main` belonged to the kernel's account. Both accounts could still write them, because their access came from the drive's inherited rule (every signed-in account may modify), not from their owner.
  - **Checked:** the owner's `git status` and `git fsck` were clean.
  - **Not checked, and the installation is gone:**
    - the owner editing and saving a file the kernel wrote;
    - the owner's git rewriting the kernel's objects (`gc`, a checkout over `boxed.txt`);
    - the kernel's git after the owner had repacked.

  Ownership would matter where a folder's access comes from its creator (`CREATOR OWNER`), or where it is closed to one of the two accounts. A project in the owner's profile, for one, the kernel could not write at all. A real installation would give the `projects` folder an explicit inherited rule for both accounts.

### The local model service

- The kernel account ran Ollama from the owner's install, given read and execute on it. It used the owner's models folder, readable by everyone on that drive. It loaded `llama3.2:3b` wholly into video memory on CUDA and answered in 2 to 3 s, both with the owner signed in and signed out.
- Through the kernel, the `local` pack's goal completed.
- The owner's `OLLAMA_MODELS` (set with `setx`) belongs to the owner's account. The kernel's account needs the folder in the service's `env`.
- Not tested: the owner's own Ollama running at the same time. Both would want port 11434.

### Credentials

- The service's account has a loaded profile. Its credential store works in the service session: a generic credential was written, read and deleted.
- The self-test writes its canary credential there, and the sandboxed agent cannot read it.
- The owner's processes cannot read that store at all, an improvement on today.
- Not tested: storing the real model key. It needs a process running as the kernel's account, for example `runas /user:prospero-kernel` with `prospero-model-anthropic set-key`, so that the account's password is needed once.

### Device enrolment and signing

- **Enrolment.** `prospero device enrol` was run from the owner's elevated terminal. The kernel, a service under another account, impersonated the caller and read it as `Prompted`. It logged `device.enrolled` (how `first`), signed by the new key.
- **Approvals.** Two approvals were signed at the Windows Hello prompt from an ordinary terminal and logged with the device's signature. `prospero verify` checked 3 device signatures.
- **The Windows Hello keys stay in the owner's account,** as before. The kernel's account holds public keys only.
- **What had to change.** The human channel's access rule names the owner's account, beside the kernel's. The command line could not name the channel either until the owner's account could open the data folder itself: `pipe_name` resolves the folder's full path, which Windows refuses for a folder closed to the caller.

## What it would take

Kernel changes, each made behind a spike switch on `spike/kernel-service`:

1. The agents' private desktop on the process's own window station, and that station granted to the profile (`0x20123`).
2. The human channel's access rule naming the owner's accounts, from the configuration, as `clients` names the model clients.
3. The data folder closed again to the owner, as today. The channel is named without opening the folder (from the parent's full path and the folder's name), and the tool sandbox's mounts move out of it. The spike's stopgap, read and traverse on `data` and `data\sandbox` themselves, works but shows the owner the file names.
4. The tool sandbox's mounts usable by the account Docker Desktop runs as: `probe-tool` read-only, `outbox` writable. Or no mounts at all (above).
5. Every git command on a project naming it as trusted (`-c safe.directory=<project>`), with adapters' environment still cleared.
6. Service control. The spike's wrapper ends the whole process tree, Ollama included. A real service would stop the kernel cleanly, with its services, on the Service Control Manager's stop.

Installation work: the account and its right to log on as a service; `docker-users`; read access to the local model install; projects in a folder both accounts can write; the model key stored as the kernel's account; and a way to change that account's password without breaking the service. A virtual service account (`NT SERVICE\...`) would need no password, but its credential store and Docker access were not tested.

## What it buys and what it does not

**Buys:**
- The screen-capture known limit is gone.
- The owner's processes can no longer write the log or the data folder, or read the kernel's credentials. Only the kernel's account and the Administrators can.

  This narrows the hash chain's known limit ("anyone who can write the log's file") and stops an owner-account process from reading the model key. The Windows Hello known limits are unchanged: the signing key still answers to any process running as the owner.

**Does not buy, as tested:**
- Running with no one signed in, for any pack with a sandboxed tool, because Docker Desktop's engine is gone.
- A start at boot before the owner signs in would refuse to run for the same reason. Waiting for Docker would need a timer-driven retry, since invariant 11 forbids polling.

**Costs:**
- A second account to keep.
- The changes above, two of them in the sandbox, which want the K-1 tests rerun.
- The owner still needs read and traverse on two folders, and Docker Desktop's file sharing means the tool sandbox's mounts are open to the owner's account anyway.

## Recommendation

Worth it for isolation, not yet for unattended running.

- **If the aim is to keep the owner's account away from the agents and the log,** this works with the six changes, and it removes a known limit.
- **If the aim is to run while no one is signed in,** a container engine that runs without a session must come first. That is a spike of its own, before D-69 is amended.

## Noted on the way

- **Bitdefender flagged the spike's probe script,** which copies the screen and writes a credential from a background process. It deleted the script and its new folder, and went on refusing the file's path after a folder exclusion was added. The script ran under another name in the excluded folder. Prospero's own binaries were never flagged.
- **`quser` lies to the service.** Run as the kernel's account it reports no one signed in even when the owner is, because the account may not list sessions. The signed-out times above come from the owner and from Docker's own failures.
