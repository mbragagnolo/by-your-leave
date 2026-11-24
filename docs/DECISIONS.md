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

## Proposed, awaiting confirmation

Technology choices were not made during design. These are suggested defaults so that work can start. **Confirm each with the product owner before the milestone shown.** If the coding agent has a better-founded alternative, it should say so before starting, not after.

| ID | Proposal | Needed by | Notes |
|---|---|---|---|
| P-1 | Confirmed as Rust. See D-17. | | |
| P-2 | Confirmed as SQLite. See D-18. | | |
| P-3 | Agent isolation: each role invocation in a separate operating-system process under a different user or in a container, with no file path to the store and no network. | M2 | The mechanism matters less than the test: the agent process must fail to reach the log. |
| P-4 | Schemas: JSON Schema for event payloads, role outputs and tool inputs. | M1 | One schema language everywhere. |
| P-5 | Model adapters: first a generic adapter for the widely used chat-completions style of HTTP interface, which many hosted providers and local runtimes accept, then provider-specific adapters as needed. | M2, M4 | Verify against the specific providers and local runtime chosen. Do not assume feature parity, especially for structured output. With Rust, plan on writing adapters directly against each provider's HTTP interface, and do not depend on a provider offering an official Rust client. |
| P-6 | First pack: the game factory, migrated from kiln (D-19). Its parts are sorted into Prospero's shapes: executable pieces become tool adapters in the registry, know-how becomes skills, its steps become roles, and its validation becomes check criteria. A versioned workspace and the engine run headless in a sandbox are required. | M5 | Start M5 with a written inventory of kiln (see `ROADMAP.md`). The engine skill is pinned to the version kiln uses, Godot 4.6 for now. Generated games should use original art and titles. |
| P-10 | Tool adapters run as separate processes and talk to the action gateway over a language-neutral protocol. An adapter may be written in any language. | M3 | Follows from the trust zones in `ARCHITECTURE.md` section 10. D-21 depends on it: kiln's Python scripts can only be wrapped if adapters may be written in another language than the kernel. It also makes adding future tools a matter of one adapter and one grant. |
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
| Q-17 | Kiln's setup is Windows-shaped (PowerShell, junctions). Which operating systems must Prospero and the game-factory adapters run on? | M3 |

## Log of decisions made during the build

Add entries here. Newest last.

| Date | ID | Decision | Reason | Affects |
|---|---|---|---|---|
| 2026-11-24 | D-17, D-18 | Rust and SQLite confirmed. | Product owner. | P-1, P-2 closed. |
| 2026-11-24 | D-19, D-20 | First pack is a migration of kiln, currently on Godot 4.6. Engine version is configuration. | Product owner has existing work and plans more tools. | P-6 rewritten. P-10 and Q-11 to Q-14 added. `ROADMAP.md` M5 updated. |
| 2026-11-24 | D-21, D-22 | Kiln's Python scripts are wrapped, not rewritten. Unreal, Unity and Blender are planned, with no engine abstraction until the second engine. | Product owner, after sharing kiln's README. | `KILN_INVENTORY.md` added. P-11 to P-14 and Q-15 to Q-17 added. Q-13 and Q-14 closed. |
| 2026-11-24 | D-23 | Project named Prospero. | Product owner. | Working title replaced in all six documents. |
