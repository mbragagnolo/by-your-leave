# Spike C-1: Linux containers for sandboxed tools

**Date:** 2026-11-25. **Question:** can a Linux container (Docker Desktop on WSL2) replace the AppContainer for tools that run role-written code (K-1, from the private distribution)? This was prompted by the gaps found while building K-1 on AppContainer, chiefly that any AppContainer can open the user's desktop and copy the screen.

**Machine:** Windows 11 with a GPU, Docker Desktop (WSL2 backend). **Image:** Ubuntu 24.04, a game engine's Linux build, Python 3 with Pillow, git, Xvfb, Mesa 25.2.8 (llvmpipe and lavapipe). There is no GPU in the container: everything below is software rendering.

**Flags for every run:** `--network none --cap-drop ALL --security-opt no-new-privileges --read-only --tmpfs /tmp`, running as UID 1000, mounting only the project (read and write) and the tool folder (read-only).

## Isolation

Probed from inside the container:

| Route | Result |
|---|---|
| Internet (1.1.1.1:443), DNS | closed: no network, only `lo` |
| `host.docker.internal`, the Windows host's gateway (192.168.65.254), a listener on the Windows host | closed |
| Writing outside the project (`/`, home, the tool mount) | closed: read-only |
| Writing the project | works |
| Docker socket, host drives (`/mnt/host/c`), a display or clipboard | absent |
| Capabilities | none (`CapEff` 0) |
| Environment | `HOME`, `HOSTNAME`, `PATH`, `LC_CTYPE`, `DEBIAN_FRONTEND` only |

With the default bridge network instead, the internet and a listener on the Windows host were both reachable, so `--network none` is required on every run.

## Start-up cost

| Operation | Time |
|---|---|
| `docker run` of `true` | 1.1 to 2.3 s (5.3 s the first time) |
| `docker run -i` with a one-line JSON round trip | 1.2 to 2.1 s |
| `docker exec` into a running container | 0.17 s |

For comparison, an AppContainer process starts in about 25 ms.

## The game engine, Python and git

A small project, compared with references rendered on the Windows GPU:

| Step | Time | Against Windows |
|---|---|---|
| Headless `--import` | 6.0 s | |
| Windowed screenshot, GL Compatibility (Xvfb, llvmpipe) | 4.3 s | identical, 0 pixels differ |
| Windowed screenshot, Vulkan Forward+ (lavapipe) | 2.6 s | 58% of pixels differ by 1 |
| `--write-movie`, 30 frames | 1.2 s | frame 29 identical |
| Python and Pillow bake | 0.2 s | identical |
| `git add` and `commit` | 0.4 s | see below |

A real project (3,425 files, GL Compatibility, 2D lights): 90 frames of the movie writer at fixed FPS took 9.3 s in the container against 6.1 s on the Windows GPU. At frame 45, 83% of pixels were identical and the rest differed by 1 to 2 grey levels, which is invisible. Two Windows runs also differ from each other (3.5% of pixels at frame 89), because of random particles.

## File access: the deciding cost

A full import of the real project:

| Where the project is | Cold import | Already imported (each later run) |
|---|---|---|
| Windows, native | 17.2 s (66.8 s the first time, probably antivirus scanning freshly copied files) | 5.8 s |
| Container, Windows folder bind-mounted | **184.8 s** | **29.5 s** |
| Container, Docker volume (Linux file system) | 7.8 s, plus 30 s to copy the project in | 7.2 s |

All three runs logged the same first-import errors, which belong to the project, not to the mount.

A Windows folder mounted into the container is 5 to 10 times slower than native for the engine's many small reads. On the Linux side the same work is as fast as native or faster, but the project is then not in a Windows folder.

## Git across the mount

- **Ownership.** Files made on Windows appear owned by root, so git refuses the repository ("dubious ownership") unless given `-c safe.directory=<project>`.
- **File modes.** They also appear as mode 777. A repository that Linux git created gets `core.filemode=true`, after which Windows git sees every file as modified. A repository created by Windows git (`core.filemode=false`) avoids it.
- **Line endings.** The container does not read the user's Windows git settings (`core.autocrlf`). A file Windows git converted then shows as modified in the container. The line-ending rule must live in the repository's own `.gitattributes`.
- **Commits.** Commits made on either side are seen by the other.
- **Identity.** Pass it in: `-c user.name=... -c user.email=...`.

## What this means for K-1

1. **Isolation is clean by construction.** No network, no screen, no clipboard, no profile, no credentials, no `Program Files`. Every gap found on AppContainer is gone, and no admin firewall install is needed for this boundary. Installing Docker Desktop and WSL2 is the one-time admin step instead.
2. **Start-up costs 1 to 2 s per call.** That is negligible for tools that run the engine (seconds anyway). For many small class 0 calls it adds up; a running container reached by `docker exec` costs 0.17 s, but it carries state between calls.
3. **Rendering needs no GPU for 2D and GL Compatibility.** The output was identical or invisibly different. Not measured: heavy 3D scenes, and GPU passthrough to the container.
4. **Where projects live is the real decision.**
   - Projects stay in a Windows folder and are bind-mounted: simple, but engine runs are 5 to 10 times slower (30 s for every run of a mid-size project).
   - Projects live on the Linux side (a volume or a WSL folder): fast, but the human's Windows editor reaches them over `\\wsl.localhost`, which is slow for the editor.
   - The Windows repository stays the authority and each project has a working clone on the Linux side. Tools work and commit in the clone; the kernel moves commits between the two with git; the engine's cache stays on the Linux side. This is fast for tools and keeps the human's folder, at the cost of a sync step that must be built and kept correct.
5. **Linux builds only.** Every sandboxed tool must run on Linux. The tools tried, Python, Pillow, git and the engine, all do.
6. **The Linux backend (D-26).** The same container backend serves Linux hosts directly.

## Not tested

GPU passthrough (`--gpus all`, `/dev/dxg`); audio tools; a container reached by `exec` across calls; Podman or plain WSL2 without Docker Desktop.
