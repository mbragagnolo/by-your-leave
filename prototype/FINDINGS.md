# Prototype findings: AppContainer isolation for agent processes (P-3)

## Question

From Rust on Windows, can the kernel start an agent process in an AppContainer with no capabilities, still exchange messages with it over stdin/stdout, and have the OS deny it every route to the log, a secret, the network and localhost?

## What was tried

`prototype/appcontainer-spike/`, its own Cargo workspace, using the `windows` crate 0.62.

- `kernel` creates a fake log file, a secret file and a credential in its own environment, and starts a localhost listener that sends `hello`. It then creates an AppContainer profile (no admin needed), grants that profile read and execute on the agent's folder only, and starts the agent with `CreateProcessW`. Three settings are attached at launch: the AppContainer with no capabilities, a list limiting inherited handles to the two pipe ends, and an explicit minimal environment.
- `agent` reads a JSON request on stdin, tries each route, and reports the result on stdout.
- Every probe also runs as a plain child process under the same user, as a control, to prove each probe really works.

Run: `cargo build --release && target/release/kernel.exe` in `prototype/appcontainer-spike/`.

## Result

| Probe | Plain child, same user | AppContainer |
|---|---|---|
| Read the log file | allowed | **denied** (os error 5) |
| Open the log for writing | allowed | **denied** (5) |
| Create a file next to the log | allowed | **denied** (5) |
| List the log's folder | allowed | **denied** (5) |
| Read a secret file | allowed | **denied** (5) |
| List the user's profile folder | allowed | **denied** (5) |
| See a credential in the environment | allowed | **denied** (explicit environment) |
| Connect to the internet (1.1.1.1:443) | allowed | **denied** (10013, forbidden by access permissions) |
| DNS lookup | allowed | **denied** (11001) |
| Connect to localhost and receive bytes | allowed | **ALLOWED** |

Timing (release build, mean of 20 starts with one pipe round trip each): **plain 10.1 ms, AppContainer 22.6 ms.**

### Findings

1. **Files, the secret, the environment and the internet are all closed.** The process starts and talks over pipes normally.
2. **Localhost is open.** Windows is meant to block AppContainers from localhost by default, but here an agent could connect to a localhost listener and receive data. No AppContainer is exempted (`CheckNetIsolation LoopbackExempt -s` lists none). The machine's active firewall is Bitdefender, and the localhost block appears to come from Windows Firewall's filtering rules, which are probably not enforced while a third-party firewall owns the machine. 17 services were listening on localhost at the time. Any local service is reachable: a local model runtime such as Ollama (bypassing the model gateway, invariant 5), or a future kernel or adapter port.
3. **A plain child process inherits the kernel's environment, credentials included.** The control run saw the fake API key. The real launcher must always pass an explicit environment.
4. **The environment can't be empty.** `CreateProcessW` fails with `0xCB` (environment option not found) unless `LOCALAPPDATA`, `TEMP` and `TMP` are present. Windows rewrites them to the container's own folders, so passing them reveals nothing.
5. **Inherited handles must be listed explicitly.** Otherwise, any handle the kernel opened as inheritable would pass to the agent, including a handle to the log. The spike passes only the two pipe ends. It does not test the failure case.
6. **The agent's executable needs an explicit grant.** The kernel grants the container read and execute on one folder holding the agent binary. Nothing else is granted.
7. **No admin needed** to create the profile, set the grant or start the process. The gnu toolchain build needs only system DLLs.

## Recommendation

AppContainer does everything P-3 needs except block localhost, which it does not guarantee: the result depends on which firewall owns the machine. The OS default can't be relied on, so the design has to close localhost itself. Options, roughly in order of preference:

1. **A Prospero-owned WFP filter** (Windows Filtering Platform, the layer every Windows firewall builds on) that blocks all connections from Prospero's AppContainer, including to localhost. It works whichever firewall product owns the machine. It needs admin once at install, and the kernel can verify at startup that the filter is present. **Not yet proven: needs a second spike with one elevated run.**
2. **A startup self-test regardless of the above**: before accepting work, the kernel starts a probe agent that tries localhost. If it gets through, the kernel refuses to start, or logs a warning, depending on policy. This turns "the OS should block it" into something checked.
3. **No Prospero component listens on TCP.** Agents talk to the kernel over anonymous pipes. Tool adapters (P-10) use stdio or named pipes with permissions that deny the AppContainer. This closes Prospero's own ports, but not other software's.
4. **Docker with `--network none`** would close localhost outright, at about 1 s per invocation and the cost of running Docker Desktop.

For `DECISIONS.md` (through refine, not from this spike): P-3 becomes "AppContainer, no capabilities, explicit environment, explicit handle list, read and execute grant on the agent folder only, plus a localhost block (mechanism to be settled) and a startup self-test". Record Q-17 as Windows first, then Linux. The isolation test in M2 must include the localhost probe, and the Windows CI job is where it runs.
