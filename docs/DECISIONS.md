# Decisions

Three lists: what is settled, what is proposed but not confirmed, and what is open. The coding agent must not treat a proposal or an open question as settled. Add to this file whenever a decision is made during the build, with the date and the reason.

## Settled

These were decided during design. Changing one means revisiting `REQUIREMENTS.md` and `ARCHITECTURE.md`.

| ID | Decision | Reason |
|---|---|---|
| D-1 | A fixed kernel plus declarative domain packs. | Environment independence. The orchestrator sees every capability through one contract. |
| D-2 | Event sourcing: the append-only log is the only source of truth, and state is derived from it. | Auditability, crash recovery and replay come from the same mechanism. |
| D-3 | Agents propose, the kernel disposes. Roles never write the log and never call tools. | The only way to guarantee that no agent can alter the record or act unseen. |
| D-4 | Roles are stateless. Memory is a projection of the log. | Agents start blank each time. Engineering memory once, centrally, also makes replay possible. |
| D-5 | Hooks, not polling. Time enters only as timer events from one clock. | Saves compute. A reactive system still needs a watchdog for work that silently stalls. |
| D-6 | One action gateway for every effect and every read. | A single place to classify, limit and record. |
| D-7 | Irreversibility has four classes (0 to 3), based on the cost of return. The tool declares the class, never the agent. Undeclared means class 3. | The escalation threshold must rest on something an agent cannot talk its way around. |
| D-8 | Policy is deterministic code. Only a human changes it, and each change is logged. | A limiter that reasons can be persuaded. Logging changes makes threshold drift visible. |
| D-9 | Tools live in a shared registry. Packs hold grants, not implementations. A pack may tighten a class and never loosen it. | Two packs can use the same calendar or generator without duplicating it or its credentials. |
| D-10 | Skills are knowledge, separate from tools, in their own shared library. A skill cannot grant a tool. Executable content in a skill is a tool. | Keeps "what a role knows" apart from "what a role can do." |
| D-11 | Packs never talk to each other. A pack emits a need without naming a provider, and the orchestrator routes it. | Packs stay replaceable. |
| D-12 | Work whose parts share a contract belongs in one pack. Work that splits into independent goals is split by the orchestrator. | The contract between parts is domain knowledge the orchestrator should not hold. |
| D-13 | The checker defaults to a different model than the doer. | Agents on one model share blind spots. |
| D-14 | Observations from the environment are untrusted data. Only the goal-setter and accepted skills carry authority. | Otherwise text in a tool result can rewrite the goal. |
| D-15 | Knowledge updates from the learner need human acceptance and are versioned. | A changed skill alters every later task, and could make an injected instruction permanent. |
| D-16 | Build order: kernel slice, first pack, second pack, then orchestrator. | The second pack is the test of whether the kernel is generic. |
| D-17 | The kernel, gateways, clock, projections and command-line console are written in Rust. | Product owner's choice. Crate selection is left to the build and must be logged below. |
| D-18 | The event log is stored in SQLite, owned by the kernel process, with the log as one insert-only table behind an interface that hides the store. | Enough for one machine, and replaceable later. |
| D-19 | The first pack is built by migrating the product owner's existing repository, **kiln**, into the pack format. It is not written from scratch. | Kiln already does part of the game-factory work, in a different shape. |
| D-20 | The game engine and its version are pack and tool configuration, never kernel knowledge. The first version targets Godot 4.6 (but see Q-15). | Engine versions will change and more tools will be added. Neither may touch the kernel. |
| D-21 | Kiln's scripts stay in Python and are wrapped as tool adapters. They are not rewritten in Rust. | They work, and they encode measured lessons. The Rust kernel only needs to call them through the action gateway. |
| D-22 | Planned additions to the game factory: Unreal, Unity and Blender. No engine abstraction is built until the second engine is actually added. | Generality is tested by the second case. Blender is a content tool and arrives as adapters and skills, not as an engine. |
| D-23 | The project is named **Prospero**, after the magician in Shakespeare's *The Tempest*, who sets the goals and limits while spirits carry out the tasks. | Product owner's choice. The name has not been checked for conflicts with existing crates, repositories or trademarks. Check before publishing anything under it. |
| D-24 | Event payloads, role outputs and tool inputs are described in JSON Schema (draft 2020-12). | Product owner, confirming P-4. One schema language that the Rust kernel and adapters in other languages (D-21) can both read. |
| D-25 | **Agent isolation (Windows):** each role invocation runs in its own process inside one Prospero AppContainer with no capabilities. The kernel gives it an explicit minimal environment (only `SystemRoot`, `LOCALAPPDATA`, `TEMP`, `TMP`), an explicit inherited-handle list (only its two pipe ends), and read and execute access to the one folder holding the agent binary. It talks to the kernel only over those pipes. A Prospero-owned Windows Filtering Platform sublayer blocks connect, accept and bind for the container's SID, IPv4 and IPv6, localhost included. It is installed once with admin. At startup the kernel runs a probe agent and **refuses to start** if any route is open. No Prospero component listens on a TCP port. | Settles P-3. Proven by the spike in `docs/spikes/P-3-appcontainer.md`. AppContainer alone left localhost open on a machine with a third-party firewall. The Prospero filter closed it. About 25 ms per invocation, against about 1 s for a container. Failing closed is the product owner's choice. The rule against TCP listeners and the one-time admin install come from the spike's recommendation. |
| D-26 | **Platforms:** Windows first, then Linux. Until Linux is added, the agent sandbox has only the Windows backend, and the isolation tests run in a Windows CI job on pull requests. The Linux backend (separate user, Landlock, a network namespace with no network) arrives with Linux support. | Settles Q-17. Product owner. A Windows CI job costs twice the minutes of a Linux one, so it runs on pull requests only. |
| D-27 | **Model adapters are separate processes** holding their own credentials, like tool adapters. The kernel starts one adapter process per model call, writes one JSON line on its stdin and reads one on its stdout (`crates/prospero-protocol`). It passes the adapter a minimal environment and never reads a credential. | Product owner, choosing the cleaner design over keeping keys in the kernel's gateway. It keeps "the kernel holds no credentials" literally true (`ARCHITECTURE.md` 10), makes NFR-EXT-1 possible for models (a new provider is a new adapter, not a kernel change), and pulls the adapter-process part of P-10 forward from M3. |
| D-28 | **First model provider: Anthropic.** The adapter `prospero-model-anthropic` calls `POST /v1/messages` with `anthropic-version: 2026-10-21`, asks for JSON through `output_config.format` when the role has an output schema, and treats `stop_reason: refusal` as a failed call. Its key lives in Windows Credential Manager as `prospero/anthropic`, stored with `prospero-model-anthropic set-key`. | Product owner (P-5). Kiln's skills were written for Claude (Q-16). |

## Proposed, awaiting confirmation

Technology choices were not made during design. These are suggested defaults so that work can start. **Confirm each with the product owner before the milestone shown.** If the coding agent has a better-founded alternative, it should say so before starting, not after.

| ID | Proposal | Needed by | Notes |
|---|---|---|---|
| P-1 | Confirmed as Rust. See D-17. | | |
| P-2 | Confirmed as SQLite. See D-18. | | |
| P-3 | Confirmed as an AppContainer with a Prospero network block. See D-25. | | |
| P-4 | Confirmed as JSON Schema. See D-24. | | |
| P-5 | Confirmed: the first adapter targets Anthropic's Messages API. See D-28. A generic chat-completions adapter can follow with the local runtime in M4. | | |
| P-6 | First pack: the game factory, migrated from kiln (D-19). Its parts are sorted into Prospero's shapes: executable pieces become tool adapters in the registry, know-how becomes skills, its steps become roles, and its validation becomes check criteria. A versioned workspace and the engine run headless in a sandbox are required. | M5 | Start M5 with a written inventory of kiln (see `ROADMAP.md`). The engine skill is pinned to the version kiln uses, Godot 4.6 for now. Generated games should use original art and titles. |
| P-10 | Confirmed for model adapters in M2 (D-27). Tool adapters use the same mechanism from M3. | | |
| P-11 | Kiln stays a separate repository for now. The game-factory pack references a pinned version of it. Whether to absorb it is decided after M5. | M5 | The product owner is undecided. Keeping it separate is the reversible choice, and kiln keeps working on its own meanwhile. |
| P-12 | A role may be bound to a deterministic handler in place of a model. It receives the same event and returns the same kind of proposal, with no model call. | M5 | Kiln separates mechanical steps from steps that need judgement. Mechanical steps should cost no tokens. The proposal still goes through validation and both gateways, so nothing else changes. Needs a small addition to FR-ROLE-1 if accepted. |
| P-13 | Kiln's chain runner (`game-factory`) is dissolved into hooks. It is not wrapped as a single tool. Its hash ledger is replaced by the event log. | M5 | Wrapping it would hide a second orchestrator with its own state inside one tool call, outside the audit. |
| P-14 | A **project** is a versioned workspace, separate from the pack. A goal names the project it applies to. Project values (kiln's bible) live in the workspace. | M5 | Mirrors kiln's own rule that skills hold no project data. Needs a field in the goal payload if accepted. |
| P-7 | Second pack: house organiser (calendar, tasks). | M6 | Unlike the first in every way that matters: external accounts, other people affected, real boundary crossings. |
| P-8 | Pack, tool and skill definitions as plain files in a directory, one folder each. | M5 | Readable, diffable, versionable. |
| P-9 | Upward interface exposed as a local service, and also wrapped as a tool server using the Model Context Protocol so that an orchestrator LLM can call it as tools. | M7 | Confirm against the orchestrator actually chosen. |

## Open questions

These need an answer from the product owner. The coding agent should ask when the milestone is reached, and should not guess.

| ID | Question | Needed by |
|---|---|---|
| Q-1 | One user or several? Version 1 assumes one human who is goal-setter, approver and auditor. | M3 |
| Q-2 | How does an escalation reach the human when they are away from the console? Notification channel, and what happens to the waiting task meanwhile. | M3 |
| Q-3 | Default escalation threshold for each pack. Suggested: escalate at class 2 and above. | M3 |
| Q-4 | Default budgets: spend per task, per root goal, per pack, and globally. | M4 |
| Q-5 | Which local model runtime, and which models for doer and checker in the first pack. | M4 |
| Q-6 | Retry caps: how many revise cycles before a task fails or escalates. | M4 |
| Q-7 | Which image and music generation services, and their costs. | M5 |
| Q-8 | Which model is the orchestrator, and may it be the same model as any role beneath it? | M7 |
| Q-9 | Log retention and what private data may be stored in it. | M8 |
| Q-10 | Sampling rate for the human review of unescalated actions. | M8 |
| Q-11 | Partly answered: kiln is a set of Claude Code skills with Python scripts. A first sorting is in `KILN_INVENTORY.md`, built from the README only. Still open: the questions in section 10 of that file, which need the repository itself. | M5 |
| Q-12 | Kiln: separate repository or absorbed? Undecided. P-11 proposes separate for now. | After M5 |
| Q-13 | Answered: Godot 4.6 only for the first version. See D-20. | |
| Q-14 | Answered: Unreal, Unity and Blender. See D-22. | |
| Q-15 | Godot version: the product owner says 4.6. Kiln's README says its project scaffold is written for Godot 4.7 and that the pinned test runner (GUT 9.7.1) needs it. Which is true today? The engine adapter and skill must be pinned to one version that the test runner works on. | M5 |
| Q-16 | Kiln's skill instructions were written for one model family. How much quality loss on other models is acceptable, and which roles must stay on the original family at first? | M5 |
| Q-17 | Answered: Windows first, then Linux. See D-26. | |

## Log of decisions made during the build

Add entries here. Newest last.

| Date | ID | Decision | Reason | Affects |
|---|---|---|---|---|
| 2026-11-24 | D-17, D-18 | Rust and SQLite confirmed. | Product owner. | P-1, P-2 closed. |
| 2026-11-24 | D-19, D-20 | First pack is a migration of kiln, currently on Godot 4.6. Engine version is configuration. | Product owner has existing work and plans more tools. | P-6 rewritten. P-10 and Q-11 to Q-14 added. `ROADMAP.md` M5 updated. |
| 2026-11-24 | D-21, D-22 | Kiln's Python scripts are wrapped, not rewritten. Unreal, Unity and Blender are planned, with no engine abstraction until the second engine. | Product owner, after sharing kiln's README. | `KILN_INVENTORY.md` added. P-11 to P-14 and Q-15 to Q-17 added. Q-13 and Q-14 closed. |
| 2026-11-24 | D-23 | Project named Prospero. | Product owner. | Working title replaced in all six documents. |
| 2026-11-24 | D-24 | P-4 confirmed: JSON Schema. | Product owner. | P-4 closed. |
| 2026-11-24 | B-1 | Kernel crate dependencies for M1: `rusqlite` (bundled SQLite), `serde`, `serde_json`, `jsonschema`, `uuid`, `thiserror`. Dev only: `tempfile`. | Approved by product owner before M1. Bundled SQLite gives one known version on every machine. | `crates/prospero-kernel/Cargo.toml` |
| 2026-11-24 | B-2 | `jsonschema` is used with default features off. | Its defaults fetch remote schemas over HTTP and pull in an HTTP and TLS stack. The kernel must never reach the network to validate an event. | `Cargo.toml` |
| 2026-11-24 | B-3 | Cargo workspace at the repository root. The kernel is the crate `crates/prospero-kernel`; the log is its `log` module. | Leaves room for the console, clock and adapters as separate crates without restructuring. | Repository layout |
| 2026-11-24 | B-4 | Event, goal and task IDs are UUIDv7. Time is milliseconds since the Unix epoch, as an integer. | UUIDv7 sorts by creation time, which helps when reading logs by hand. Integer time avoids a date library. | Envelope |
| 2026-11-24 | B-5 | Kernel payload schemas live in `crates/prospero-kernel/schemas/kernel/<type>/<version>.json` and are compiled into the binary. A test fails if the files and the catalogue disagree. | Validation then never reads a file at run time, and the schemas stay readable by other languages. | Catalogue |
| 2026-11-24 | B-6 | A kernel payload schema is **provisional** until the milestone that first emits the event type is complete, and may be changed in place until then. After that a change means a new version. | M1 had to define all 39 schemas, but most types are not emitted until M2 to M8. No persistent log holds them yet, so a new version for each correction would only add noise. | Catalogue |
| 2026-11-24 | B-7 | Payload schemas set `additionalProperties: false`. | An unknown field is refused, not silently stored. Evolution goes through schema versions. | Catalogue |
| 2026-11-24 | B-8 | The envelope's trust field is derived from the actor (human, orchestrator, kernel: authoritative; role: proposal; tool: observation). Callers cannot set it. | Nothing can label its own output as authoritative. Supports D-14 and FR-ACT-7 before M3. | Envelope, `ARCHITECTURE.md` 5.1 |
| 2026-11-24 | B-9 | An event's `caused_by` must name an event already in the log, or the append is refused. Root goal, goal and task IDs are one optional `GoalContext` value: a task implies a goal, and a goal implies a root goal. SQLite CHECK constraints enforce the same. | Cause links can then never dangle or form a cycle, so the tree in FR-LOG-4 is always rebuildable. | Envelope |
| 2026-11-24 | B-10 | SQLite runs in WAL mode with `synchronous = FULL`, foreign keys on and recursive triggers on. Triggers abort any UPDATE or DELETE on `events`. Store format version is kept in `PRAGMA user_version`, and a newer format is refused. | FULL makes each append durable before it returns. WAL lets later readers (projections, console) read while the kernel writes. Recursive triggers make a REPLACE fire the delete trigger. | `src/log/sqlite.rs` |
| 2026-11-24 | B-11 | The previous-hash field is stored empty (null) until M8. | FR-LOG-6 is M8, and filling it needs a canonical serialisation and a hash, which are better decided with enforcement. Risk: events logged before M8 will have no hash, so a chain built in M8 starts at its first hashed event. Acceptable while logs before M8 are development data. | Envelope |
| 2026-11-24 | D-25 | P-3 settled: AppContainer, explicit environment and handle list, a Prospero WFP block, a startup self-test that fails closed, no TCP listeners. | AppContainer spike: AppContainer alone left localhost reachable under Bitdefender; with the WFP block every probe was denied. Self-test behaviour is the product owner's choice. | P-3 closed. NFR-SEC-1 verification extended. NFR-SEC-4 and NFR-PORT-2 added. ROADMAP M2 exit criteria extended. ARCHITECTURE 10 updated. P-10 must use stdio or named pipes, not TCP. |
| 2026-11-24 | D-26 | Q-17 answered: Windows first, then Linux. | Product owner. | Q-17 closed. A Windows CI job is needed from M2. |
| 2026-11-24 | D-27, D-28 | P-5 and the model-adapter part of P-10 settled. | Product owner. | P-5 closed. P-10 confirmed for models. `ARCHITECTURE.md` 4.5 and 10 updated. |
| 2026-11-24 | B-12 | M2 dependencies, approved by the product owner: `sha2` (kernel, content hashes), `windows` (kernel: sandbox; agent and Anthropic adapter: Credential Manager), `ureq` (Anthropic adapter only; the kernel has no HTTP client). | The kernel cannot call a model directly when it does not link an HTTP client (invariant 5). | `Cargo.toml` files |
| 2026-11-24 | B-13 | Workspace crates: `prospero-kernel` (library and the `prospero` command line), `prospero-protocol` (message shapes only), `prospero-agent`, `prospero-model-scripted`, `prospero-model-anthropic`. The kernel's tests build the other binaries through cargo before using them. | When the agent was a binary of the kernel crate it linked the whole kernel and weighed 128 MB in debug builds, which made every start slow and put SQLite code inside the sandbox. Now it is 12 MB in debug builds and depends only on the protocol. | Repository layout |
| 2026-11-24 | B-14 | Until the pack format (M5), the kernel reads one JSON configuration file: a pack name, adapters, model bindings with prices, and roles. Roles with tool grants or skill references are refused. | FR-ROLE-1 and FR-MOD-4 need roles and bindings defined by configuration in M2. Every event still carries the pack name. | `src/config.rs` |
| 2026-11-24 | B-15 | Provisional limits until Q-6 is answered (M4): 3 attempts per trigger, then `goal.failed`; at most 4 model calls per invocation. Both configurable. | FR-ROLE-4 needs a bound in M2. The catalogue has no `role.failed` type; while one role serves a goal, its failure is the goal's failure. | `src/config.rs`, `src/kernel.rs` |
| 2026-11-24 | B-16 | Payloads are stored in a second insert-only table, `blobs`, in the same SQLite file, keyed by the SHA-256 of the bytes. JSON is stored as serde_json writes it, with object keys sorted (`preserve_order` is off), so equal values get equal hashes. | FR-LOG-5. Keeping blobs in the log's file keeps the store one thing to protect and back up. | `src/log/sqlite.rs` |
| 2026-11-24 | B-17 | `model.called` stores two blobs. `request` holds the adapter name, settings and internal request: everything the kernel sends. `response` holds the provider's request and response bodies as the adapter reports them, plus the internal response or error. `work.produced` v1 changed to `{output: hash, summary?}`, and `model.called` v1 gained an optional `error`. | FR-MOD-3: the complete input and output, with no credential (adapters never return headers). The schema changes are allowed by B-6. | Catalogue |
| 2026-11-24 | B-18 | Crash safety without a delivery cursor. Each hook answers "already handled?" from the projection: a role hook by a `role.invoked` for that trigger, the invocation runner by an outcome, the retry hook by a following invocation or failure. On start the kernel replays the log and re-queues every unhandled event. A resumed invocation gets the logged model responses instead of calling the model again. | FR-DSP-2 and NFR-REL-1 with all state in the log (FR-LOG-7). Limit: a call that reached the provider but was not yet logged when the kernel died is made again after restart. It is not doubled in the log. | `src/kernel.rs` |
| 2026-11-24 | B-19 | Projections live in memory and are rebuilt by replay at every start. | The smallest thing that meets FR-LOG-7. A persisted cache can come if replay ever gets slow. | `src/state.rs` |
| 2026-11-24 | B-20 | One kernel per data folder, enforced by an exclusive lock file. | Two kernels on one log would both act on the same events. | `src/kernel.rs` |
| 2026-11-24 | B-21 | Crash points for the recovery tests are injected with `PROSPERO_TEST_CRASH=before:<event type>:<n>` or `after:...`, read only in debug builds. | Lets the tests kill a real kernel process at every step of a task. | `src/bin/prospero.rs` |
| 2026-11-24 | B-22 | The sandbox self-test runs 12 probes: read or write the log, list or create in the data folder, read a secret file, write into the agent's own folder, list the user profile, read a canary credential from Credential Manager, see extra environment variables, internet, DNS, localhost. Its localhost listener exists only while the self-test runs, the one exception to "no TCP listeners". | NFR-SEC-4. The canary credential checks the store where the Anthropic key lives. Cost: inside the sandbox Windows takes about 2.3 s to refuse the credential read, and concurrent refusals queue, so a kernel start takes about 2.5 s and the test suite about 2 minutes. | `src/sandbox/selftest.rs` |
| 2026-11-24 | B-23 | The example Anthropic binding uses `claude-opus-5-5`, effort `high`, `max_tokens` 16000 and server-side refusal fallbacks (`fallbacks: "default"`, beta `server-side-fallback-2026-07-01`). | Current default model. Fallbacks reroute a refused request to another model inside the same call; the model that actually answered is logged as `model_version`. Remove `fallbacks` from the binding to turn them off. | `examples/` |
