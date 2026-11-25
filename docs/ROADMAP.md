# Roadmap

Eight milestones. Each one ends in something that runs and can be checked. Do them in order. Do not start one before the previous one meets its exit criteria.

The order follows one rule: build the kernel as a thin slice driven by a real pack, prove it with a second pack in a different domain, and only then build the orchestrator on top.

## From the first day

These three are cheap now and very hard to add later. They apply from the milestone shown, whatever else is deferred.

- **Process isolation** between agents and the kernel (M2). `NFR-SEC-1`, `FR-LOG-2`
- **Full logging of every model call** through the gateway (M2). `FR-MOD-3`
- **The untrusted mark on observations** (M3). `FR-ACT-7`, `NFR-SEC-2`

## M1. Event schema and log

**Build:** the event envelope, the kernel event catalogue with payload schemas, the append-only log, schema validation on append, cause links.

**Exit criteria**
- Events can be appended and read back in order. No update or delete exists.
- An event that does not match its schema is refused.
- A tree of events can be rebuilt from cause links alone.
- The previous-hash field exists in the envelope, even though it is not yet enforced.

**Not yet:** dispatching, roles, models.

**Requirements:** FR-LOG-1, FR-LOG-3, FR-LOG-4

## M2. Dispatcher, one role, one model adapter

**Build:** hook registry and dispatcher, role runtime in an isolated process, model gateway with one adapter (a separate process holding its own key, D-27), proposal validation, payload storage by content hash, projections rebuilt from the log.

**Exit criteria**
- Submitting a goal wakes one doer role, which calls a model and produces a logged work product.
- An idle system makes no model calls and invokes no hooks.
- The agent process cannot open the log for writing, and has no other route to files, credentials, the environment's secrets, the network or localhost.
- If the sandbox leaks, the kernel refuses to start and says which route is open.
- A malformed model output leads to a bounded retry and then a logged failure.
- Killing the kernel mid-task and restarting loses nothing and doubles nothing.
- Deleting the projections and replaying the log restores the same state.

**Not yet:** tools, policy, checking.

**Requirements:** FR-LOG-2, FR-LOG-5, FR-LOG-7, FR-DSP-1, FR-DSP-2, FR-ROLE-1 to FR-ROLE-4, FR-MOD-1, FR-MOD-3, FR-MOD-4, NFR-SEC-1, NFR-SEC-4, NFR-PORT-2, NFR-REL-1, NFR-COST-1

## M3. Action gateway, one tool, command-line approval

**Build:** tool adapter contract, one real tool (workspace files through git, D-31), irreversibility classification, policy engine with a class threshold (D-30), escalation and answer through the human channel and a command-line client (D-32), kill switch, policy-change events, untrusted observations, role-raised questions. Tool declarations are read from folders named in configuration, and every message format between processes carries a version (D-33).

**Exit criteria**
- An action below the threshold executes. One above it waits for the human. One that breaks policy is rejected.
- The class an agent claims is ignored. An undeclared tool is always class 3.
- Text in a tool result that looks like an instruction changes nothing about goals or grants.
- The kill switch stops execution immediately.
- An agent cannot change policy. A human change appears in the log with old and new values.
- The tool's credential appears nowhere in any agent-visible context.

**Not yet:** budgets, checking, more than one tool.

**Requirements:** FR-ACT-1 to FR-ACT-7, FR-POL-1, FR-POL-2, FR-POL-5, FR-POL-7, FR-TOOL-2, FR-TOOL-3, FR-ROLE-6, FR-HUM-1 (command line), FR-HUM-3, NFR-SEC-2

## M4. Checker on a second model, retry loop, watchdog

**Build:** checker role, second model adapter for a local runtime, the fail-and-revise loop with a retry cap, the clock and timer events, stalled-task timeouts, budgets per task and per root goal, spend metering.

**Exit criteria**
- A doer on one model and a checker on another complete a fail, revise, pass cycle.
- The whole loop also runs offline on a local model.
- Binding doer and checker to the same model logs a warning.
- A role that never returns produces `task.timed_out` with no polling anywhere.
- A budget of zero refuses the next model call and logs why.
- A failing tool or model error does not stop the kernel.

**Not yet:** packs as separate bundles, skills.

**Requirements:** FR-DSP-3, FR-ROLE-7, FR-MOD-2, FR-MOD-5, FR-POL-3 (task and root goal), NFR-REL-2, NFR-PORT-1

## M5. First pack, end to end

**Build:** the pack format, the skill library, on-demand skill loading, planner role, check criteria with deterministic checks first, rate and cumulative limits, undo, simulator mode. Then the first reference pack.

**Before anything else:** create the private repository for the product owner's own packs, skills and tools, and move the kiln documents into it (D-33). This milestone's kiln work happens there, against a pinned version of this repository. This repository keeps a small example pack for its own tests.

**First pack: game factory, migrated from kiln.** Chosen because its workspace is versioned (so almost everything is class 1) and the game engine provides objective checks. The product owner's existing repository, kiln, already does part of this work in a different shape. See `DECISIONS.md` D-19, D-20, P-6 and P-10.

**Start with an inventory, before writing anything.** A preliminary one exists in `KILN_INVENTORY.md`, built from kiln's README only, which may be out of date. Check every row of it against the kiln repository, answer the questions in its section 10, and correct it. It sorts every part of kiln into one of five destinations:

| Kiln part is... | It becomes... |
|---|---|
| Something that executes or touches files, the engine or a service | A tool adapter in the registry, with a declared irreversibility class |
| Know-how, conventions, prompt text | A skill, pinned to the engine version it applies to |
| A step in kiln's pipeline that needs judgement | A role in the pack |
| A validation or test | A check criterion, deterministic ones first |
| Sequencing, scheduling, state or logging of its own | Removed. The kernel does this |

Give the corrected inventory to the product owner and get agreement before migrating. Then migrate one thin chain end to end before widening, in the order suggested in section 9 of the inventory. Anything in kiln that calls a model or acts on the world directly must end up behind the model gateway or the action gateway. Nothing may keep a side door.

The engine version (Godot 4.6, subject to `DECISIONS.md` Q-15) appears only in the engine adapter's configuration and in the skill that is pinned to it. Keep everything Godot-specific behind its own adapters and skills, so that a second engine can be added beside it later. Do not build an engine abstraction now (D-22).

**Exit criteria**
- The pack loads from declarative files alone.
- A goal such as "make a simple fixed-shooter arcade game" runs from plan to exported build with no human step other than final review.
- Parallel doers work from a shared asset manifest.
- A deterministic check that fails prevents the model-based check from running.
- A skill load is logged with its version before the call that used it.
- A script shipped inside a skill runs only through the action gateway.
- Slicing one large action into many small ones triggers the cumulative limit.
- A class 1 action can be undone within its window.
- Nothing migrated from kiln calls a model or touches the environment except through the two gateways.
- Changing the engine version, or adding a new tool to the pack, requires no kernel change.

**Requirements:** FR-ROLE-5, FR-ACT-8, FR-ACT-9, FR-POL-4, FR-TOOL-4, FR-SKL-1 to FR-SKL-3, FR-PACK-1, FR-PACK-5

## M6. Second pack, different domain

**Build:** a second reference pack in a domain unlike the first, sharing at least one tool with it. Shared tool registry with per-pack grants. Pack-scoped hooks.

This milestone is the test of HR-1. **Every kernel change it forces is a finding: record each one in `DECISIONS.md`.** If the kernel needs domain-specific logic to fit the second pack, the abstraction is wrong and must be fixed here, not worked around.

**Exit criteria**
- Both packs run on the same kernel at once, with no kernel code that names either.
- One tool adapter serves both packs under different grants.
- A role cannot use a tool its own pack did not grant, even if another pack did.
- A pack that tries to lower a tool's class fails to load.
- A pack can be replaced while the other keeps running.
- A new tool, skill and model adapter can each be added without touching the kernel.

**Requirements:** FR-DSP-4, FR-POL-6, FR-TOOL-1, FR-PACK-2, FR-PACK-3, NFR-EXT-1

**After this milestone:** the repository can be published (D-33), once Q-19 (license) is answered and the name is checked (D-23).

## M7. Upward interface and orchestrator

**Build:** the four-operation interface, capability descriptors, the waiting state for needs, resume, parent and root goal links, depth and spend bounds per root goal, pack-level and global budgets, the orchestrator itself.

**Exit criteria**
- One client drives both packs through the same four operations.
- A request spanning both domains is split into goals that run in parallel.
- A pack that hits a need outside its grants waits, the orchestrator routes the need to the other pack, and the first task resumes.
- No pack contains a reference to another pack.
- Two packs that need each other stop at the depth limit.
- Two packs each within their own limits are stopped by a global limit.

**Requirements:** FR-POL-3 (pack and global), FR-PACK-4, FR-UP-1 to FR-UP-6

## M8. Learner, full console, replay, tamper evidence

**Build:** learner role and knowledge proposals with review, the full console (log search and navigation, sampled review), replay against another model, hash chain enforcement, read access control and retention.

**Exit criteria**
- Repeated similar failures produce a proposed skill update, which takes effect only after acceptance and can be reverted.
- A proposal built from an untrusted observation cannot be applied without review.
- Any past role invocation can be replayed with identical inputs, and against a second model, without executing any real action.
- Altering a stored event is detected.
- The human is shown a random sample of unescalated actions at the configured rate.

**Requirements:** FR-LOG-6, FR-POL-8, FR-SKL-4, FR-HUM-1 (full), FR-HUM-2, FR-HUM-4, FR-AUD-1 to FR-AUD-3, FR-LRN-1, FR-LRN-2, NFR-SEC-3

## Deliberately deferred

| Item | Until | Why |
|---|---|---|
| Learner | M8 | It needs a history of failures to learn from |
| Hash chain enforcement | M8 | Append-only with restricted writes is enough while the builder is the only user |
| Cross-pack limits | M7 | Meaningless with one pack |
| Orchestrator | M7 | The human can play goal-setter by hand. Its contract should survive two packs first |
| Graphical console | M8 | A command line is enough to approve and inspect. Its shape is open (Q-18); any shape is a client of the human channel (D-32) |
