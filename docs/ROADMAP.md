# Roadmap

Eight milestones. Each one ends in something that runs and can be checked. Do them in order. Do not start one before the previous one meets its exit criteria.

The order follows one rule: build the kernel as a thin slice driven by a real pack, prove it with a second pack in a different domain, and only then build the orchestrator on top.

The milestones are built. Next comes long-running work under one root goal (D-79 to D-82). Beside the milestones runs the chat track: stages A to G of `CHAT_REQUIREMENTS.md`, from the end of this file. Its rest ships as two releases, the dashboard (0.17.0) and then the phone (0.18.0), with the rented server after both (D-107). After stage B comes the hardening track, after the chat track.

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

## M5. Pack format, skills and checks

**Build:** the pack format, the skill library, on-demand skill loading, planner role, check criteria with deterministic checks first, rate and cumulative limits, undo, simulator mode. Prove them with a small example pack kept in this repository for its own tests.

**The first real pack lives elsewhere** (D-33). The product owner's first real pack, migrated from their existing tools, is built in a private repository, the private distribution, against this milestone's pack format and a pinned version of this repository. Its plan and its own exit criteria are in that repository's roadmap. When it needs something the kernel cannot do, the change is made here, generically (invariant 12), never as a special case for that pack.

**Kernel requests from the first pack.** Made here after M5, generically, each with its own tests: K-1, tools that run code a role wrote run in the tool sandbox, and the project-write convention (D-44, `tests/k1_sandboxed_tools.rs`); K-2, prompt caching (B-73); K-3, a model adapter on the user's Claude subscription (B-75); K-4, a failed task can send an earlier task back (B-77).

**Met on 2026-11-26** (B-78). The last exit criterion was checked in the private distribution by a live run on v0.7.0; see `milestones/M5.md`.

**Exit criteria**
- A pack loads from declarative files alone.
- A goal runs from plan to finished work with no human step other than final review.
- Parallel doers work from a shared manifest.
- A deterministic check that fails prevents the model-based check from running.
- A skill load is logged with its version before the call that used it.
- A script shipped inside a skill runs only through the action gateway.
- Slicing one large action into many small ones triggers the cumulative limit.
- A class 1 action can be undone within its window.
- Adding a tool or a skill to a pack requires no kernel change.
- The product owner's first real pack loads and runs on this milestone's kernel (checked in the private distribution).

**Requirements:** FR-ROLE-5, FR-ACT-8, FR-ACT-9, FR-POL-4, FR-TOOL-4, FR-SKL-1 to FR-SKL-3, FR-PACK-1, FR-PACK-5

## M6. Second pack, different domain

**Build:** a second reference pack in a domain unlike the first, sharing at least one tool with it. Shared tool registry with per-pack grants. Pack-scoped hooks.

**The second real pack lives elsewhere** (D-45). The second real pack is built in the private distribution, on a release of this milestone's kernel. This repository builds and tests the kernel's side against small example packs of its own; the check that both real packs run on one kernel at once is made in the private distribution.

**Met on 2026-11-27** (B-82). The real-pack check was made in the private distribution by a live run on v0.8.1; the findings it forced are B-80 and B-81. See `milestones/M6.md`.

This milestone is the test of HR-1. **Every kernel change it forces is a finding: record each one in `DECISIONS.md`.** If the kernel needs domain-specific logic to fit the second pack, the abstraction is wrong and must be fixed here, not worked around.

**Exit criteria**
- Both packs run on the same kernel at once, with no kernel code that names either.
- One tool adapter serves both packs under different grants.
- A role cannot use a tool its own pack did not grant, even if another pack did.
- A pack that tries to lower a tool's class fails to load.
- A pack can be replaced while the other keeps running.
- A new tool, skill and model adapter can each be added without touching the kernel.

**Requirements:** FR-DSP-4, FR-POL-6, FR-TOOL-1, FR-PACK-2, FR-PACK-3, NFR-EXT-1

**After this milestone:** the repository can be published (D-33), once the name is checked (D-23). The license is settled: MIT OR Apache-2.0 (D-70).

## M7. Upward interface and orchestrator

**Built** (D-46 to D-48, B-83, B-84) in v0.9.0; findings from a real-model run fixed in B-85 (v0.9.1). The orchestrator is a role the kernel hosts; see `milestones/M7.md`.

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

**Built** (D-60 to D-63, B-87, B-88); see `milestones/M8.md`.

**Build:** learner role and knowledge proposals with review, the full console (log search and navigation, sampled review), replay against another model, hash chain enforcement, read access control and retention.

**Exit criteria**
- Repeated similar failures produce a proposed skill update, which takes effect only after acceptance and can be reverted.
- A proposal built from an untrusted observation cannot be applied without review.
- Any past role invocation can be replayed with identical inputs, and against a second model, without executing any real action.
- Altering a stored event is detected.
- The human is shown a random sample of unescalated actions at the configured rate.

**Requirements:** FR-LOG-6, FR-POL-8, FR-SKL-4, FR-HUM-1 (full), FR-HUM-2, FR-HUM-4, FR-AUD-1 to FR-AUD-3, FR-LRN-1, FR-LRN-2, NFR-SEC-3

## Long-running work under one root goal (D-79 to D-82)

**Status:** built, in v0.15.0 and v0.16.0. The first part, open roots (D-80) and projects named by path (D-82), is built (v0.15.0): its exit criteria are tested in `tests/d80_open_roots.rs` and `tests/d82_projects_by_path.rs`, and a sandboxed tool in a project named by path in `tests/k1_sandboxed_tools.rs`. Order between routed goals (D-79) is built (v0.16.0): its exit criteria are tested in `tests/d79_routed_order.rs`. Earlier results (D-81, with D-86 point 2) is built (v0.16.0): its exit criteria are tested in `tests/d81_earlier_results.rs`. With it, this section's build is done. Confirmed by the product owner on 2026-11-30 as D-79 to D-82, with Q-31 to Q-35 answered the same day, and put first the same day, ahead of the chat track's later stages and the hardening backlog, so that the private distribution can carry long pieces of work on it. Its exit criteria become tests first, as a milestone's do.

**Background:**
- Today nothing groups goals into one piece of work the kernel tracks:
  - each goal a chat client submits is a root of its own;
  - the orchestrator's goals all start at once;
  - a new goal's roles see nothing of earlier goals but what is in the repository.
- No project entity is added. A root goal that stays open is the piece of work (D-80).
- An open root is a container. A goal is filed under it by a link, `under`, and stays a root of its own, so its pack's limits, the depth limit and every existing total keep their meaning.
- New, and only added: the link, the open root's lifetime total, and its own budget, which lives in the policy store.
- "Project" keeps its meaning, a workspace folder (D-40). One open root may work in several.
- For a repository the owner also works in, the kernel is given a clone of its own, and the owner pulls from it (D-82).

**What it looks like:** the human opens a root, "Lanternfall", with a budget. A request filed under it goes to the orchestrator, which routes a goal for the game pack and one for the content pack `after` it. Weeks later a new chat session reads `status`, finds the root open and files the next goal under it; that goal's roles are listed the earlier goals and ask for the results they need. The human closes the root after the launch, and reopens it, signed, with a new budget, to build an expansion.

**Build:**
- `id` and `after` in `goals.routed`, and the kernel submitting each goal when the goals it comes after have completed, with their results (D-79), each cut at a fixed size and marked as cut (D-86);
- open roots: opening, filing a goal under one, closing and reopening, with their events and the root's own budgets (D-80);
- `under` in the MCP server's `submit_goal`, and the client channel's refusal for a root the client did not submit (D-80);
- the list of earlier goals under a root in a role's context, and the `goal_result` proposal (D-81), which also serves the goals a routed goal comes after (D-86);
- retention keeping a goal's result while a goal that comes after it is unfinished (D-86);
- projects named by path in the configuration (D-82);
- open roots, their goals and their spend in `byleave status`.

**Exit criteria**
- The orchestrator routes two goals for two packs, the second `after` the first. The second's `goal.submitted` follows the first's `goal.completed`, and its roles are given the first's result.
- A `goals.routed` whose `after` names an unknown id, or forms a cycle, is rejected as any role's invalid output is.
- A goal after one that failed is never submitted, and the request fails.
- A result longer than the cut reaches the later goal's roles cut and marked as cut. A shorter one reaches them whole (D-86).
- With a retention period set, the result of a finished goal is not expired while a goal that comes after it is unfinished, and it can expire once that goal has finished (D-86).
- An open root stays open when every goal under it has finished, and across a restart of the kernel.
- An open root belongs to no pack and wakes no role. A goal filed under it with no pack goes to the orchestrator.
- A goal filed under an open root is shown under it in `status` and counts against its budgets. When they run out, the work is held for the human, though every goal is within its pack's limits.
- A goal filed under an open root is held by its pack's root-goal limits as a root is today, while the open root's own budget is not spent.
- Depth counts from the goal filed under the open root: a chain of needs stops where it would with no open root.
- The human changes an open root's budget while it is open. The change is a `policy.changed` that names the root, signed once a device is enrolled. A root a model client opens has the default.
- A model client files a goal under a root it submitted. Filing under any other root is refused, and the refusal is logged.
- A closed root takes no new goal, and the goals already under it run to their end.
- Reopening is refused to a model client. With a device enrolled, an unsigned reopening is refused. A reopening sets the root's budgets, and its spend from before the closing still counts in its total.
- After a reopening, a new goal's roles are listed the goals from before the closing.
- A role asks for an earlier goal's result and is invoked again with it. The request is logged before that invocation, and a result whose payload has expired is reported as expired.
- A role of a routed goal that is under no open root asks for the whole result of a goal it comes after, and is invoked again with it (D-86).
- The list of earlier goals is built with no model call.
- The goals the orchestrator routed for an earlier request are listed under it, each with a handle of its own, and can be asked for. Asking for the request itself, which handed in no work of its own, is rejected with a reason that names its routed goals.
- A request for a goal the role was not given, for one that failed, or for a result already loaded on the same line of work is rejected as invalid output, with the reason, and nothing is loaded.
- An input that loading results carries past the protocol's 8 MiB line fails the invocation with a reason that names its size and the limit, before the agent is sent it; nothing hangs.
- A project the configuration names by path, outside the `projects` folder, is worked in as one inside it.
- `byleave status` shows each open root, the goals under it and its spend against its budgets.
- A clone of a repository the owner works in, placed in the `projects` folder, is worked in with no change to the kernel, and the owner's repository pulls the kernel's commits from it.

**Not part of it:** replanning after each goal (D-79), and a summary of earlier goals written by a model (D-81).

## A supply folder for sandboxed tools (D-83)

**Status:** built (v0.16.0). It was on `main` from pull request #39 and stayed untagged until that release was tagged on 2026-12-01 (D-85, B-107). Confirmed by the product owner on 2026-11-30 as D-83, from the private distribution's request K-6, and built after the security patch release, ahead of D-79 and D-81. Its exit criteria are tested in `tests/d83_supply.rs` (the host side) and `tests/k1_sandboxed_tools.rs` (the sandbox side, with Docker).

**Background:**
- A tool that runs a project's own test suite needs the project's dependencies, and the tool sandbox has no network (D-44).
- A lockfile a role edits chooses which install scripts run, so installing is running code a role chose. It stays in the sandbox.
- Downloading is not running. A host tool, which declares its network (D-77), downloads what the lockfile names and runs none of it.
- The kernel only carries a folder from the one to the other. It does not read it or know what it holds (invariant 12).

**Build:**
- `supplies` in the configuration: the absolute path of a folder, as `projects` is. Each project has a folder of its own in it, made when first needed;
- `"supply": true` in a tool declaration, and `supply_dir` on that adapter's calls that name a project: the project's supply folder for an adapter on the host, `/supply` for a sandboxed one, where the folder is mounted read-only;
- the tool sandbox's proof started with the mount, and a route for it: writing `/supply` must fail.

**Exit criteria**
- A sandboxed tool that declares the supply reads, at `/supply`, a file that a host tool wrote to its project's supply folder in an earlier call.
- A sandboxed tool cannot write `/supply`. The sandbox's proof reports that route, and a supply that can be written leaves the tool sandbox unproven, so it runs nothing.
- A tool that does not declare the supply gets no `supply_dir` and, in the sandbox, sees no `/supply`.
- A call that names no project gets no `supply_dir`.
- A call for one project never sees another project's supply.
- A tool that declares the supply, on an installation that names no `supplies` folder, is refused with a message that names the missing setting.
- No kernel code reads the folder's contents, and the test of invariant 12 still passes.

**Not part of it:** fetching or installing anything, which a pack's tools do; an image per project for one adapter; a supply kept in a volume, which a supply of thousands of small files may need (D-83).

## The Claude Code adapter reads a role's history from the cache (D-87)

**Status:** confirmed by the product owner on 2026-12-01 as D-87, after a spike (`docs/spikes/P-44-claude-code-cache.md`), and built (v0.16.0) straight after earlier results (D-81), as the product owner set the same day. Its exit criteria are tested in the Claude Code adapter's own tests, with a stand-in for `claude`, and in `tests/d87_model_requests.rs` (the logged count). The last criterion, against a real model, is an ignored test of the adapter, run on request with the product owner's budget. It was run once on 2026-12-01, with the product owner's go-ahead: three calls on one thread with Haiku 5.5, whose tokens read from and written to the cache were 0 and 4,551, then 4,159 and 1,906, then 5,673 and 1,906. The first call wrote the cache and the later ones read it.

**Background:**
- The adapter starts headless Claude Code once for each call and gave it the whole input as one text. The cache then served the system prompt alone, and the whole input was written to it again on every call.
- The agent already lays a role's input out with the steady part first and marks where it ends (`breaks`, B-73). Only the Anthropic adapter used the marks.
- The spike showed that one marker of the adapter's own, with a one-hour lifetime, before the changing part, has the whole history read from the cache from the second call on. Blocks with no marker changed nothing.
- Where Claude Code puts markers of its own is not documented. A marker of ours that does not fit them is refused, and every call fails.

**Build:**
- the input given to Claude Code as content blocks, split at the message's `breaks`, with a one-hour cache marker on the last block before the changing part;
- on a refusal of a marked call, the same call sent once more with no marker of ours, and the reply saying so;
- the number of model requests a call made, reported with the usage as an optional field and logged.

**Exit criteria**
- A message with `breaks` reaches Claude Code as blocks split there, with one marker of ours, of a one-hour lifetime, on the last block before the changing part. A message with no `breaks` carries no marker of ours.
- Each call is still a fresh process that keeps no session.
- A marked call that the API refuses with a message naming `cache_control` is sent once more unmarked. The second attempt's reply is the call's reply, and it says the marker was refused.
- A marked call that the API refuses as an invalid request with any other message is sent once more unmarked in the same way.
- A marked call refused for another cause, a usage limit or a missing login among them, is not sent again by the adapter, and reaches the kernel as it does today.
- After a fallback, the logged model call shows the input that was sent in the end, the unmarked one, and that a first attempt was refused.
- An unmarked call that is refused is not sent again by the adapter.
- The reply carries the number of model requests the call made, and the logged model call shows it. When Claude Code's output does not give it, the field is left out.
- The protocol version does not change.
- Run on request, with the product owner's budget, against a real model: over three calls with a growing history, the second and third read the history from the cache, and each writes only what is new.

**Not part of it:** a session kept by Claude Code between calls (invariant 4); finding out why Claude Code makes a second request inside a call, which the count will show first; a second marker of ours.

## A repeated skill load is refused (D-88)

**Status:** confirmed by the product owner on 2026-12-01 as D-88, and built (v0.16.0) after the Claude Code adapter's cache (D-87), as the architecture and coding sessions agreed. Its exit criteria are tested in `tests/m8_exit_criteria.rs`, beside the learner's.

**Background:**
- A role asks for a skill, and the kernel gives it the skill's text on every later invocation of that role on that thread (D-41).
- Nothing stopped a role asking for the same skill again. The second load gave it nothing new and spent an invocation.
- A request for an earlier result that is already loaded is rejected (D-81). Skills had no such guard (B-103).

**Build:**
- the rejection of a skill request when the same role on the same thread already loaded the same skill, or the same file of it, at the same effective version, the one `skill.loaded` records.

**Exit criteria**
- A role loads a skill and asks for it again on the same thread. The second request is rejected as invalid output, with a reason that says the skill is already loaded at this version and is in the role's input, and no second `skill.loaded` is logged.
- The same holds for one file of a skill asked for twice.
- After an accepted update changes the skill's effective version, the same role's request for it on the same thread is accepted, and the role is given the newer text.
- After that update is reverted, the same role's request is accepted again, and the role is given the text from before the update.
- In a planned goal, a role that loaded a skill in one task asks for it in another task, and the request is accepted: each task is a thread of its own.
- A request for another file of a skill the role already loaded is accepted.
- A second role on the same thread asks for a skill the first role loaded, and its request is accepted.

**Not part of it:** refusing a load after the skill's effective version changed; any change to how a loaded skill's text is given to a role.

## The Mistral Vibe adapter (D-117)

**Status:** the route confirmed by the product owner on 2026-12-21 as D-117 (#117), after spike #118 (the headless `vibe -p` CLI, no-go) and spike #120 (the embeddable Python harness, conditional go). Built in parts: #121 (the crate, the credential and the decision records — built 2026-12-22), #122 (the generic helper and the sanitized mapping), #123 (the pinned no-spend loopback contract), #124 (the kernel binding, docs and verification). The detail and the requirement mapping live in `DECISIONS.md` (D-117, B-144).

**Background:**
- Vibe's embeddable harness (`execute_utility_completion` with `backend="generic"` and explicit `api_style="openai"`) reached the model in the spike with zero credential occurrences, canary changes or child processes; the headless CLI leaked tool definitions and system text despite isolation flags.
- The adapter is a separate trusted process (D-27, NFR-EXT-1) speaking the existing adapter protocol: one `AdapterCall` line in, one `AdapterReply` line out.
- **No real-model calls and no provider network are authorized**: stand-ins and loopback only, until the hard cumulative ceiling is designed and authorized (it remains open and blocks any real call).

**Build (part #121):**
- the crate `by-your-leave-model-vibe` (binary `byleave-model-vibe`), the workspace's only new member, following the existing model adapters;
- the outer protocol and the initial-settings validation (`model`, `max_tokens` and an absolute `python` required; `timeout_s` optional, default 120, an integer in 1..=3600);
- `byleave-model-vibe set-key`: the key on stdin (input cap 64 KiB), stored as UTF-8 in the fixed Windows Credential Manager entry `byleave/vibe` (CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE), read back as UTF-8 or UTF-16LE;
- a well-formed call reads that credential and builds the launch spec (env_clear, the absolute pinned python, adapter-owned home/temp paths, the dedicated variable `BYLEAVE_VIBE_API_KEY`, timeout) behind an injected `Runner` trait, then returns the settled bounded `unsupported` error naming #122, with the spec logged sanitized — no helper starts and no network code exists in this part.

**Exit criteria (part #121):**
- Bad calls (malformed JSON, unsupported protocol, invalid settings) get bounded error replies and start no helper; `set-key` starts no helper either (canary-tested).
- The credential never appears in the reply, stdout or stderr; the kernel names neither `byleave/vibe`, `BYLEAVE_VIBE_API_KEY` nor `api.mistral.ai` (invariants 5 and 13 extended, nothing weakened).
- `docs/DECISIONS.md` and this file record #117, the defaults, the no-real-call gate and the requirement/test mapping (FR-MOD-1/3/4/5, FR-ROLE-2/4, FR-TOOL-3, NFR-EXT-1, NFR-SEC-1, NFR-COST-1, D-27/D-72/D-77, invariants 4, 5, 6 and 13).

**Not part of it:** the helper launch and the completion call (#122); the pinned interpreter distribution and `requirements.lock` hashes (#123); any real-model call, call-time Python installation, saved sessions, caching, tools, plugins, skills, hooks, MCP, connectors or subagents.

## Chat track

The stages of `CHAT_REQUIREMENTS.md` section 7. The product owner put stage A before M8 on 2026-11-27, and stage B after it. A stage follows the same rules as a milestone: its exit criteria become tests first.

### Stage A. Chat in a terminal, through MCP

**Built** (D-56 to D-59, B-86). The manual check under a second account was made on 2026-11-27, with a scripted MCP client in place of Claude Code; see `milestones/CHAT_A.md` and `CHAT_SETUP.md`.

**Build:**
- the client channel, a second pipe, and with it:
  - clients named by operating-system account;
  - the `client` actor;
  - per-client daily budgets and goal rate;
- the client operations, and the refusal of every other operation;
- cancelling a client's own goals;
- class 3 actions rejected;
- the untrusted mark on what a client is given;
- `byleave-mcp`, a stdio MCP server that is a client of the client channel;
- the documented Claude Code setup under a separate account.

D-56 to D-59 cover this stage.

**Exit criteria**
- A client submits a goal. `goal.submitted` names the client as actor, and the goal runs under the pack's grants and policy.
- Every authority operation sent on the client channel is refused, and the refusal is logged. The operations are:
  - approving or rejecting an action;
  - answering a review, a failed task or a budget hold;
  - changing policy;
  - undo;
  - loading or removing a pack;
  - releasing the kill switch.
- A client answers a role's question. An action the role then proposes at or above the threshold still escalates.
- A client cancels a goal it submitted, together with the goals beneath it. Its attempt to cancel any other goal is refused.
- A client engages the kill switch, and no `action.executed` follows.
- With two clients, the events and budgets are separate, and a client over its daily budget or goal rate is refused.
- A class 3 action is rejected at every threshold and from every front end, and no escalation is raised.
- Whatever a client is given that came from the environment carries the untrusted mark.
- The sandbox self-test proves that an agent cannot open the client channel.
- `byleave-mcp` drives the kernel in a test that speaks MCP over stdio as a chat app would. Its tool list holds exactly the client operations.
- A manual check, recorded: from a separate account named as a client, the command line cannot reach the kernel, and Claude Code can, through `byleave-mcp`.

**Requirements:** FR-MCP-1 to FR-MCP-6, FR-MCP-8 to FR-MCP-10, FR-AUTH-1, FR-AUTH-9 to FR-AUTH-11

### Stage B. Signed approvals on the desktop

**Built** (D-64 to D-69, B-90). The manual check with Windows Hello was made on 2026-11-28; see `milestones/CHAT_B.md`.

D-64 to D-69 cover this stage.

**Build:**
- devices: enrolment, recovery and revocation, with their events;
- the elevation check for a first enrolment and a recovery;
- the signing protocol: prepare, the statement, the challenge, the signed answer;
- signatures required on every authority operation once a device is enrolled, and `authority.refused`;
- `signed` in each decision event, and `verify` checking every signature;
- class 3 escalating again, with the per-pack delay and its withdrawal;
- Windows Hello signing in `byleave`, which shows the kernel's view before the prompt;
- the documented setup, and a manual check.

**Exit criteria**
- Once a device is enrolled, an authority operation that is unsigned, wrongly signed or signed by an unknown or revoked device is refused, and the refusal is logged. Before any device is enrolled, the human channel works as in stage A.
- A signature is spent by its first use: reusing it fails, attaching it to another challenge fails, and an expired one fails. One made for one action cannot approve another.
- A signed policy change holds the old and the new value, and they match `policy.changed`. If the value changed after the statement was made, the signature is refused.
- Every signed decision's event holds the device and the signature, and `verify` checks each one from the log alone.
- The statement and the approval view are built from the kernel's data: the tool, its arguments, the class, the pack and the raw events. Text a model wrote changes neither.
- With a device enrolled, a class 3 action escalates. Its signed approval runs only after the pack's delay. An approval withdrawn during the delay rejects the action, and a pack whose delay is 0 runs it at once.
- The first device is enrolled only from an elevated caller, with User Account Control prompting. The new key must sign its own enrolment. A recovery revokes every device. The last device cannot be revoked.
- Enrolment and revocation are logged with the signing device.
- No private key is in the data folder or the log, and an agent cannot reach either channel.
- A manual check, recorded: a device is enrolled with Windows Hello from an elevated `byleave`, an approval is signed with the prompt, and a process with no person present cannot get a signature.

**Requirements:** FR-AUTH-2 to FR-AUTH-8, FR-DEV-1, FR-DEV-2, FR-DEV-5 to FR-DEV-7

### Stage C. Private dashboard and phone chat

**Status:** in progress. The product owner put the chat track next on 2026-12-01, once the long-running work, D-87 and D-88 were on `main`, and settled the stage the same day as D-89 to D-97. The first step is built and is in v0.16.0. Parts 1 to 3 are built (B-108 to B-110) and are in v0.17.0, the dashboard release, with stage E and the rule for an unanswered escalation (D-107). Part 4 is built in pull request #67 (B-114 to B-117), brought up to date with `main` after v0.17.2; it ships in 0.18.0, the phone release (D-107), and its manual check waits for the rented server and the owner's phone (`milestones/CHAT_C.md`). Before D-107, parts 1 to 4 built toward 0.17.0 (B-107). It is built in this order: the first step, then parts 1 to 4 (D-89). Each is usable when it lands, and each one's exit criteria become tests first. Part 4's open points were settled on 2026-12-12 (D-103 to D-106), and its build list and exit criteria are written below.

**Background:**
- The human channel is a pipe that only the owner's account can open, and every front end is a separate client of it (D-32). The dashboard's server is one more client, running as the owner, as `byleave` does (D-95). The kernel gains no listener on the network (D-25) and no third channel.
- Every view the dashboard needs has a read on the human channel today: status, escalations with their raw events, a goal's tree, result and events, search of the log, the trace of an event's causes and effects, and the subscription to new events.
- A port has no access rule as the pipe has. The agent sandbox and the tool sandbox cannot reach a port on this computer, and tests prove it. The chat's client account, any other local account and a page open in the owner's browser can. So the server checks for itself that a request comes from the owner's browser (D-95).
- Signing does not change. A decision made on a page is handed over to `byleave`, which gets the statement from the kernel, shows the kernel's view and asks for Windows Hello (D-94). The server sends no decision.
- This repository ships plain pages that prove each function. A distribution serves pages of its own from the same server (D-93).

**What it looks like:** the owner runs `byleave` to open the dashboard, and the browser shows the goals, the open roots and their spend, and a card for an action a role asked for. The owner reads the card and chooses to approve. A window of `byleave` shows what the kernel says is about to be signed, Windows Hello asks for the PIN, and the card turns to approved without a reload. Later the owner types a request in the chat view; the chatbot answers and submits a goal in its own name, and when that goal needs an approval the kernel's card appears in the conversation, set apart from the chatbot's words.

**Requirements:** FR-ENC-1 to FR-ENC-5, FR-OWN-1 to FR-OWN-6, FR-BOT-1 to FR-BOT-3, NFR-CHAT-1, NFR-CHAT-2, NFR-CHAT-4

#### First step. The approval view in one library (D-91, D-96, D-97)

**Status:** built (v0.16.0). Its exit criteria are tested in the library's own tests (`by-your-leave-approval`), `tests/m4_exit_criteria.rs` and `tests/m5_exit_criteria.rs` (the quoted words of a review and a failed task), and `tests/m1_exit_criteria.rs` (the new event version); the build for a target that is not Windows is CI's Linux job.

**Background:**
- Before a device signs, the front end shows what is about to be signed, from the kernel's data (FR-AUTH-7). Today only `byleave` builds that view, in its own code (B-90).
- The dashboard, and later the phone, must show the same thing. A copy in each front end could drift from the others.
- For two kinds of decision, a piece of work that failed its check and a task that failed, the kernel's question quotes the checker's or the role's words inside its own sentence. A front end cannot tell the two apart (D-96).

**Build:**
- a library crate that takes what the kernel's `prepare` returns, the view and the statement, and gives the approval view as ordered, labelled parts and as plain text made from those parts;
- a new version of `escalation.raised` with an optional field for the words the kernel quotes, the two writers putting those words there and not in the question, and the same optional field in the escalation's view (D-96);
- the pack as an optional field in the escalation's view, where today only the prepared view names it;
- the library drawing the quoted words as a part of their own, labelled as a role's words, and escaping the characters that change the direction of text (D-97);
- `byleave` showing what is about to be signed through that library.

**Exit criteria**
- For a prepared approval of an action, the library's view holds the operation, the tool, its class, the pack, the arguments, the role, the goal, the identifiers of the raw events behind the proposal, the request, the subject and the expiry (FR-AUTH-7).
- For a prepared decision that is not an action, a policy change or a release of the kill switch among them, the view holds what `byleave` shows today: the operation, the question where there is one, the request, the subject and the expiry.
- The plain text is made from the parts: every part is in it, in the parts' order. A front end that draws the parts and one that prints the text show the same content.
- The same input gives the same view. The library reads no file, no clock, no environment variable and no network.
- A piece of work fails its check, and a task fails. In each escalation the kernel's question holds no word a role wrote, and the checker's or the rejection's reasons are in the field for quoted words (D-96).
- The library shows quoted words in a part of their own, labelled as a role's words. They are in none of the parts that name what is decided, and changing them changes none of those parts (FR-AUTH-7).
- For an escalation of those two kinds logged before the new version, which has no such field, the library labels the whole question as holding a role's words.
- A role's reasoning and a chatbot's summary are no input to the library.
- The escalation's view names the pack the escalation belongs to, so a front end can show it before any statement is prepared (FR-AUTH-7).
- Arguments are shown as JSON, so a control character in an argument is shown escaped and cannot move the cursor or hide text in a terminal.
- A character that changes the direction of text, in any part, is shown as its escape and has no effect on the order in which the text is displayed (D-97).
- `byleave` shows what is about to be signed through the library, and its output before the Windows Hello prompt is the same as before the change, apart from three things: the expiry, which is shown as a time with the number it came from; the quoted words, which are now a part of their own; and the raw events, which are named and not only counted.
- The library depends on the protocol crate and not on the kernel, and it builds for a target that is not Windows.
- The protocol version does not change.

**Not part of it:** signed statements a person can read, the other half of P-29, which stays proposed; drawing the view as a web page, which is part 1's; any change to the statement or to what is signed.

#### Part 1. The dashboard on the desktop, read-only (D-93, D-95)

**Status:** built (v0.17.0; B-108). Its exit criteria are tested in `crates/by-your-leave-dashboard/tests/part1_exit_criteria.rs`, against a stand-in kernel on every platform, and in `tests/chat_c1_dashboard.rs`, against the real kernel on Windows. The pages as a real browser draws them are checked by an ignored test in the same file, run on request, since CI installs no browser. The manual check from the chat's client account was not made: the product owner chose not to make it (D-101; `milestones/CHAT_C.md`).

**Build:**
- the dashboard's server: a program of its own, a client of the human channel, which listens on this computer's loopback address, offers the kernel's reads over HTTP and serves the pages as files;
- `byleave` starting it and opening the browser with a secret that works once;
- the server keeping one subscription to the kernel's events and passing changes to an open page over a connection the page keeps open;
- plain pages: goals and their status, a goal's tree, the open roots and their spend, pending escalations as cards, use against limits, the state of the kill switch, and the log with search and the trace of an event;
- a setting that names another folder of pages to serve (D-93).

**Exit criteria**
- The server is a process of its own. The kernel's process opens no listener on the network (D-25) and depends on no HTTP crate.
- The server listens on the loopback address only. A connection to the machine's other addresses is not accepted (FR-ENC-4).
- A request with no secret, or a wrong one, is refused, for the pages' data and for every operation. The link `byleave` opens works once: a second use of it is refused.
- A request that a page of another site makes from the owner's browser is refused, though the browser adds what it holds for the server. A request whose `Host` is not the server's own address is refused.
- A manual check, recorded: from the chat's client account, a request to the server is refused.
- The dashboard shows each goal with its status, its parent and its root; each open root with the goals under it and its spend against its budgets; each pending escalation; the day's use against the limits of the kernel, each pack and each client; and the state of the kill switch (FR-OWN-4).
- A goal's tree is walked from the dashboard, and from any event shown the page reaches its causes and its effects (FR-OWN-4).
- A pending escalation is drawn as a card from its kind and its fields, the tool, the class, the pack and the options among them, not from its prose. In part 1 the card offers no action.
- Text that a model or the environment wrote, in a result, an argument or an event, is shown as text. Markup in it is not interpreted, and it cannot draw a card.
- An escalation raised, and a goal's change of status, appear on an open page with no reload. The server holds one subscription to the kernel and the page one connection to the server: neither asks again on a timer (invariant 11).
- In part 1 the server offers no operation that changes anything in the kernel.
- When the kernel stops, the open page says that it is not connected, and shows nothing as current.
- While it is not connected, the server tries the kernel again only when a page asks: when a page is loaded, or when the owner chooses to reconnect. Neither the server nor the plain pages try on a timer.
- With the setting naming another folder, the server serves those pages. Its operations and its refusals are the same.

**Not part of it:** any action from a page (part 2); the chat (part 3); a listener beyond this computer (part 4).

#### Part 2. Actions from the dashboard (D-94)

**Status:** built (v0.17.0; B-109). Its exit criteria are tested in `crates/by-your-leave-dashboard/tests/part2_exit_criteria.rs`, against a stand-in kernel and a stand-in for `byleave` on every platform, and in `tests/chat_c2_dashboard.rs`, against the real kernel and the real `byleave` on Windows, with no device enrolled. The cards' buttons as a real browser draws them are checked by part 1's ignored browser test. The manual check was made on 2026-12-11: an action and a release of the kill switch approved from the dashboard with the Windows Hello prompt, and a hand-over abandoned at the prompt; see `milestones/CHAT_C.md`.

**Build:**
- entering a goal directly, filing one under an open root, cancelling a goal, and engaging the kill switch, from the pages;
- the hand-over to `byleave` of an escalation's answer and of the release of the kill switch: the page asks its server, and the server starts `byleave` in a window of its own on the owner's desktop, where it shows the kernel's view through the library and signs (D-94);
- the cards offering their options.

**Exit criteria**
- A goal entered on a page is recorded with the human as its actor (FR-OWN-5). Filed under an open root, it is shown under that root.
- The kill switch is engaged from a page. Releasing it is a decision: it is handed over to `byleave` and, with a device enrolled, needs a signature (FR-AUTH-9).
- The owner approves an action from its card. The page sends its server the escalation's identifier and the answer; the server starts `byleave`, which asks the kernel to prepare the statement, shows the kernel's view, and asks for Windows Hello; the kernel logs the signed approval; and the card shows it from the kernel's events (FR-OWN-6, FR-AUTH-6).
- The server's route that starts `byleave` accepts the identifier of a pending escalation with an answer among that escalation's options, or the release of the kill switch, and nothing else: no note, no command and no path. Anything else is refused and starts nothing.
- The data folder `byleave` is started with is the server's own, from its configuration. What the page sent reaches `byleave` as arguments and passes through no command interpreter.
- The server starts `byleave` and sends no decision itself: the request the kernel acts on comes from `byleave`, after the Windows Hello prompt.
- The server has no route that sends an operation D-65 lists. A test goes through the list.
- A page changed to show another action on a card changes neither what `byleave` shows nor what is signed (FR-AUTH-7).
- A hand-over that is abandoned, by closing the window or refusing the Windows Hello prompt, approves nothing, and the card stays pending (NFR-CHAT-4).
- With no device enrolled, a decision still goes through `byleave`, which sends it as it does today.
- A manual check, recorded: an action is approved from the dashboard with the Windows Hello prompt.

**Not part of it:** signing in the browser; a decision made on a phone (stage F); a note with an answer; a policy change, a knowledge update, a pack or a device decided from a page, which stay at the command line until the product owner says when they come to the dashboard.

#### Part 3. The chatbot and the chat view (D-90)

**Build:**
- the chatbot in the installation's configuration, a model binding and instructions, hosted by the kernel in the agent sandbox; any binding, a local model's included (D-99);
- a human-channel operation that says something to the chatbot, and events for the owner's message and the chatbot's reply;
- the chatbot's requests passing the filter a model client's pass (D-57), with a budget and a rate limit of its own;
- its context assembled from the logged conversation, the oldest turns left out when it would pass the context limit the binding states (D-99);
- the chat view: the owner's messages, the chatbot's replies as text, and the kernel's cards in the same stream.

**Exit criteria**
- A message typed on a page is logged as the human's. The chatbot is invoked on that event, its reply is logged and shown, and the model call behind it is a `model.called` like any other (FR-OWN-2).
- The chatbot's model is changed by configuration alone (FR-BOT-1).
- The chatbot submits a goal. The goal's actor is the chatbot, not the human, and it counts against the chatbot's own budget and rate limit; past them, the request is refused and the refusal logged (FR-AUTH-10, FR-MCP-4).
- The chatbot is a client under a name kept for it, with no new kind of actor in the event envelope (D-90). An installation cannot name a model client by that name.
- The chatbot asks for an operation outside those of D-57, an approval, a policy change and a release of the kill switch among them. Each is refused and logged, as for a model client (FR-BOT-2, FR-AUTH-1). It can engage the kill switch (FR-AUTH-9).
- The chatbot runs in the agent sandbox: it has no route to the log, the policy store, a tool or a credential.
- A conversation longer than the bound model's limit still works. The input stays within the limit, the oldest turns are absent from it and present in the log, and no model call builds the context (FR-BOT-3).
- A second browser session shows the same conversation (FR-OWN-1).
- The chatbot writes text that imitates a card. It is shown as the chatbot's text. A card comes only from a kernel event (FR-OWN-3).
- An escalation raised during a conversation appears in the stream as the kernel's card. What the chatbot says about it is shown as the chatbot's, beside the card and never in it (FR-AUTH-7).
- Content from the environment that reaches the chatbot, in a goal's result, is marked as untrusted data (invariant 10).
- A goal the chatbot submitted finishes, completed or failed: the chatbot is invoked on that event, with the outcome, and its message about it appears in the conversation, after the kernel's card for the goal and apart from it (D-100). The turn is a `model.called` like any other and counts against the chatbot's budget and rate limit.
- The dashboard shows which model the chatbot's binding names and whether its provider can read the conversation; the documentation says where to see it (FR-ENC-5, D-99).
- The MCP server and its tests are unchanged (D-51).

**Settled before part 3:** the chatbot speaks when a goal it submitted finishes (D-100).

**Not part of it:** replay to compare models (stage E); results of a sensitive pack kept from a hosted chatbot (stage E). Which model the chatbot uses is a distribution's choice (D-99).

**Status:** built (v0.17.0; B-110). Its exit criteria are tested in `tests/chat_c3_chatbot.rs`, against the real kernel with scripted models on Windows, in `tests/chat_c3_dashboard.rs`, with two dashboard sessions on the real kernel, and in `crates/by-your-leave-dashboard/tests/part3_exit_criteria.rs`, on every platform. The MCP server and its tests are unchanged. The chatbot runs in the agent sandbox as every role does, whose isolation the invariant tests check from inside; its input is checked to carry no tool. The manual check was made on 2026-12-11, in a real browser, with the chatbot and the pack on a local model (Qwen3.5-9B on llama.cpp's server); see `milestones/CHAT_C.md`. It found issue #56, fixed by B-112.

#### Part 4. The private network and the phone

**Build:**
- the dashboard server listening on the mesh's address as well as on loopback, still as the owner (D-103, D-105);
- pairing a phone from the desktop dashboard with a one-time code and its QR code, signed once a device is enrolled; the paired phones listed and removed there; each pairing and removal logged; an unused session expiring after a time set in policy (D-104);
- the pages on a phone: the chat, status, goals entered and cancelled, a role's questions answered, the kill switch engaged, the log, and approvals shown pending and read-only (D-92, D-105);
- no decision and no hand-over to `byleave` started by a request from the network (D-105);
- the setup in `CHAT_SETUP.md`: Headscale and its relays on a rented server, the clients on the desktop and the phone, and the machine signing in, locking and starting the kernel, the model server and the dashboard by itself (D-103, D-106).

**Exit criteria**
- The server listens on loopback and on the mesh's address, and on no other address (FR-ENC-4).
- A request from the mesh without a paired session is refused, and so is a request from loopback that carries a phone's session. A pairing code works once, and not after it expires (D-104).
- Once a device is enrolled, a pairing without the owner's signature is refused. A pairing and a removal are each logged as the owner's (D-104).
- A removed phone's next request is refused, and its stream of changes is closed. A session unused for longer than the policy's time is refused (D-104).
- From a paired phone: a message reaches the chat as the human's; a goal entered is the human's (FR-OWN-5); any goal can be cancelled; a role's question can be answered; the kill switch can be engaged; status and the log can be read (D-105).
- From a paired phone, an approval is shown pending and read-only. A request to decide anything, or to start a hand-over, is refused, and the kernel receives none of the operations D-65 lists (D-92, D-105).
- The phone loses its connection while an escalation is pending: nothing is approved, and the escalation is rejected at its deadline as before (NFR-CHAT-4).
- The desktop dashboard on loopback works as after part 3.

**Manual check**, on the owner's machine and phone, recorded in `milestones/CHAT_C.md`:
- The pages work in a browser on the owner's Android phone without Google components; anything that does not is documented (NFR-CHAT-2).
- Traffic captured on the rented server's relay is unreadable (FR-ENC-1). A device the mesh does not know cannot reach the kernel's machine, and the phone reaches it by its name on the mesh (FR-ENC-2, FR-ENC-3).
- A scan from the internet finds nothing open at home (FR-ENC-4).
- The power is cut: the machine comes back signed in and locked, the dashboard is back on the phone, and pending work resumes (NFR-CHAT-1).

**Settled before part 4** (2026-12-12): the network (D-103), the phone's pairing (D-104), the server's account and what the phone may do (D-105), and the restart (D-106).

**Not part of stage C:** notifications (stage D); sensitive packs and their local-only bindings (stage E); a signing key on the phone (stage F).

### Later stages

The product owner grouped the rest of the chat track into two releases on 2026-12-13, the dashboard first (D-107). Each stage's open questions are settled before it is built, as part 4's were.

| Release | What it holds | Where it stands |
|---|---|---|
| 0.17.0, the dashboard | Stage C parts 1 to 3; stage E; from stage D, the rule for an unanswered escalation (FR-NTF-5) | Released, v0.17.0, 2026-12-14 |
| 0.17.1, two requests from a distribution | The log search pages backwards (K-11, D-110); one settings file for a distribution's pages (K-12, D-111). Cut from `main` before the phone release, at the owner's choice (issue #90) | Released, v0.17.1, 2026-12-15 (B-127 to B-129) |
| 0.17.2, two more requests from a distribution | An unroutable need goes to the human (K-13, D-112, amends D-48); the configuration names a pack's project (K-14, D-113). Cut from `main` before the phone release, at the owner's choice (issue #94) | Released, v0.17.2, 2026-12-16 (B-130 to B-132) |
| 0.17.3, two more requests from a distribution | A sandboxed adapter's image per project (K-15, D-114); an answer's note stays in the role's history (K-16, D-115); and the fixes since 0.17.2 (#82, #83, #87, #88, #99). Cut from `main` before the phone release | Released, v0.17.3, 2026-12-17 (B-138 to B-140) |
| 0.18.0, the phone | Stage C part 4; stage D's notifications (FR-NTF-1 to FR-NTF-4); stage F | Part 4 built in pull request #67 (B-114 to B-117), brought up to date with `main` after v0.17.3; its manual check waits for the rented server and the phone |
| After both | Stage G | Not planned |

| Stage | Content | Requirements | Release |
|---|---|---|---|
| D. Notifications | Self-hosted, content-free notifications. Rules for unanswered escalations. | FR-NTF-1 to FR-NTF-4; FR-NTF-5 | 0.18.0; FR-NTF-5 in 0.17.0 |
| E. Sensitive packs and local-only bindings | Sensitive marking, local-only binding, results as cards, replay to compare models. Shares replay with M8. | FR-SENS-1 to FR-SENS-4, FR-MCP-7, FR-BOT-4 | 0.17.0 |
| F. Approvals on the phone | A signing key on the phone, enrolled from the desktop, with revocation. | FR-DEV-3, FR-DEV-4, FR-OWN-6 in full | 0.18.0 |
| G. Rented server, if wanted | The kernel moved, with sensitive packs and local models left at home. | NFR-CHAT-3 | After both |

### The dashboard release, 0.17.0 (D-107 to D-109)

**Status:** released as v0.17.0 on 2026-12-14 (B-126), after its manual checks were made the same day (`milestones/CHAT_C.md`). Step 1 is B-118, step 2 B-119 to B-122, step 3 B-124 and B-125. It holds stage C parts 1 to 3 (built), stage E and the rule for an unanswered escalation (D-107). It is built in three steps, in this order, each usable when it lands and each one's exit criteria written as tests first. 0.17.0 is tagged once all three are built and their manual checks made. Then pull request #67 (stage C part 4) is brought up to date with `main` for the phone release.

**Background:**
- The dashboard shows a goal's tree, its tasks and its events, but not its result. The chat view's card for a finished goal names the goal and its outcome only. Today a result reaches the owner through `byleave result`, or in the chatbot's own words (D-100).
- An escalation's deadline is a `timer.set` event (B-36). When it fires unanswered, an action is rejected and the role goes on; a question or a review fails its task (D-36). The default is `deadlines.escalation_s` 86,400, which a pack can tighten.
- Text written by a pack's roles travels beyond the pack along these paths:
  - the chatbot's turn when a goal it submitted ends (D-100), and its `goal_result` read;
  - the client channel's result, which the MCP server passes on (FR-MCP-2);
  - earlier results under a root and after a routed goal (D-79, D-81);
  - a need, which the orchestrator reads and turns into a goal (D-48);
  - the learner, which is given a role's failures (FR-LRN-1);
  - replay, which sends a recorded input to another binding (FR-AUD-2).
  The sensitive rule has to close each of them.
- A model adapter declares its network (D-77), recorded and not enforced. Nothing says yet whether a model is local.
- Replay runs one recorded invocation again, against its recorded responses or another binding, and acts on nothing (`kernel/replay.rs`). A chat turn is an invocation of the chatbot's role, so its input is in the log.

#### Step 1. Results and deadlines on the dashboard (D-109)

**Build:**
- a goal's result shown on the dashboard as a kernel card: in the goal's view, and in the chat view's card for a goal that ended. It is marked as untrusted data and rendered as text, as everything from the environment is (invariant 10);
- an escalation's card showing when it fails if unanswered, as a time read from its `timer.set` (the pages run no timer, so it is a time, not a countdown);
- D-109 in the kernel:
  - `deadlines.escalation_s` defaults to 14,400;
  - when an action's escalation goes unanswered, the action is rejected by policy and its task fails, so its role is not invoked again. A sandbox hold's escalation goes the same way;
  - the reason logged names the hours and D-109;
  - `PACKS.md` gives the new default.

**Exit criteria**
- A goal that completed shows its result in its view and in the chat view's card. Markup in the result is shown as text, not run.
- A failed goal's card shows its reason and no result.
- A waiting escalation's card shows the time its deadline falls. The time is the one in its `timer.set`.
- With no `deadlines.escalation_s` set, an escalation's timer is 4 hours.
- An action's escalation goes unanswered past its deadline: `action.rejected` by policy, then `task.failed`. The role is not invoked again for that task.
- The failed task is put to the owner as any failed task is (retry, skip, stop). If that too goes unanswered, the goal stops at its deadline, as today.
- A question's and a review's escalations end as before. A pack's tighter deadline still wins.

**Manual check**, in `milestones/CHAT_C.md`: a real goal's result read in the goal's view and the chat view; an escalation left with a short deadline, its card's time checked, and its task seen failed at that time.

#### Step 2. Sensitive packs (D-108; FR-SENS-1 to FR-SENS-4, FR-MCP-7)

**Build:**
- **Which models are local:** a model adapter's entry in the configuration says `"local": true` when its model runs on a machine of the owner's. It must then declare its network (D-77). Like the network, the mark is recorded in `model_adapter.registered` and shown by `byleave status`, and is trusted, not enforced. Every other adapter is hosted. A binding is local when its adapter is.
- **The marking:** `"sensitive_packs": [...]` in the configuration, empty by default. Each pack loaded is logged with whether it is sensitive, again when that changes. `byleave status` and the dashboard show it. A pack's own definition has no such field, and one that adds it is refused (D-108).
- **Local-only bindings:** the kernel refuses to start when a role of a sensitive pack is bound to a hosted model, naming the role and the binding. The model gateway also refuses such a call, as a second check (FR-SENS-2).
- **What counts as sensitive:** everything a sensitive pack's roles wrote or read: results, work, needs, failures, escalation contents, and the inputs that held them. The kernel gives it to no hosted model, by every path in the background above:
  - **the chatbot:** a hosted chatbot is told only that a sensitive goal ended, with its outcome. Its `goal_result` read returns the same. A local one is given the result as today (FR-SENS-3, FR-SENS-4);
  - **the client channel:** a sensitive goal's result is a reference and its outcome, not the content. The MCP server passes that on unchanged (FR-MCP-7);
  - **earlier results:** a hosted role is told a sensitive earlier goal ended and cannot load its result;
  - **needs:** a sensitive role's need is routed only by a local orchestrator and only to sensitive packs. Otherwise it is not met, and the role is told why (D-48);
  - **the learner:** it is given a sensitive pack's failures only when it is bound locally;
  - **replay:** replaying a sensitive pack's invocation against a hosted binding is refused.
- **The owner sees everything:** the dashboard and `byleave` show sensitive results in full. A sensitive goal is marked as such on its card.
- **Settled defaults:** the documentation names health and finance as the usual candidates and marks nothing (D-108).

**Exit criteria**
- With no `sensitive_packs`, every existing test passes unchanged.
- A configuration binding a sensitive pack's role to a hosted model is refused at start, naming both. A gateway call for that role on a hosted binding is refused and logged.
- `"local": true` with no network declared is refused at start. The mark is logged once, and again when it changes.
- A sensitive goal submitted by the chatbot ends with a hosted chatbot bound. The chatbot's logged input holds the goal's outcome and none of its result. A `goal_result` read gives the same. The dashboard's card shows the result.
- The same goal with a local chatbot bound: its logged input holds the result (FR-SENS-4).
- A client fetches a sensitive goal's result over the client channel, and through the MCP server: a reference and the outcome, no content.
- A hosted role under the same root as a sensitive goal is listed that goal's end, and its request for the result is refused. A local role's is met.
- A sensitive role's need with a hosted orchestrator is not met, and the role is told why. With a local orchestrator it is routed, and only to a sensitive pack.
- A hosted learner is not woken by a sensitive pack's failures. A local one is.
- `byleave replay` of a sensitive invocation against a hosted binding is refused. Against a local one it runs.

**Manual check**, in `milestones/CHAT_C.md`: a pack marked sensitive on the owner's installation, run on a local model, with a hosted chatbot. Its result is read on the dashboard, and the chatbot's logged input is read for its absence.

#### Step 3. Replay to compare chat models (FR-BOT-4)

**Build:**
- `byleave replay --chat --since DATE [--until DATE] --model BINDING` replays each chatbot turn in the window against the candidate binding, as one replay each. It acts on nothing, as replay never does, and logs `replay.finished` for each from the human. Before it starts it says how many model calls it will make. It is bounded by `--limit` (50 by default).
- Turns whose input held sensitive content are not sent to a hosted candidate, and the run counts them as left out (step 2).
- The dashboard's replay view, read-only: per turn, the owner's message, the recorded reply and each candidate's reply side by side. A run's totals: replies, failed or refused turns, tokens, and time. Starting a run stays on the command line.

**Exit criteria**
- A week of scripted chat turns replayed against two bindings: each turn has a reply from each, the totals add up, and the log gains only `replay.finished` events (FR-BOT-4).
- No request a replayed reply makes is carried out: no goal submitted, no question answered.
- A turn that held a sensitive result is left out for a hosted candidate and replayed for a local one.
- `--limit` stops the run at its count, and says how many turns it left.
- The replay view shows a run's turns side by side, with replies as text.

**Manual check**, in `milestones/CHAT_C.md`: the owner's own chat of a recent week replayed against two local models, and the view read.

**Not part of this release:** reminders for an unanswered escalation, and notifications (the phone release, D-107); enforcing an adapter's declared network (P-35); starting a replay from the dashboard; a pack marking itself sensitive (D-108).

## Hardening track

Set by the product owner on 2026-11-28, after the P-25 spike. Do the steps in order; a step's exit criteria become tests first, as a milestone's do. A step whose decision is still Proposed waits for the product owner's confirmation before it starts.

### Step 1. Release the license and the spike

**Build:** nothing new. Commit the license work (D-70, closes Q-19), the P-25 spike report and its proposal, and the patch already on the branch: the `class3.delay_seconds` line in `prospero policy` and the stage B note.

**Exit criteria**
- `LICENSE-MIT`, `LICENSE-APACHE`, the README, `deny.toml` and the workspace's `license = "MIT OR Apache-2.0"` are on `main`, through a pull request labelled `windows-ci` with every check green.
- `cargo deny check licenses` passes on the merged tree.
- An annotated tag, `v0.12.1`, says it is the last release under the Prospero name.
- The private distribution is told of the release.

### Step 2. The tool sandbox as a state (D-71, amends D-44)

**Built** (D-71, B-91). The tests are `p26_tool_sandbox_state`, with a scripted engine in place of Docker; `k1_sandboxed_tools` passes against the real one.

**Build:** the tool sandbox's state (unproven, proven, unavailable, unsafe), the proof attempts, the hold on a sandboxed action, the engine identity check and the proof's maximum age.

**Exit criteria**
- A sandboxed action runs only when the state is proven, whatever happened before it.
- With no loaded pack granting a sandboxed tool, the kernel starts without calling the container engine, even when a sandboxed adapter is registered.
- At start with a loaded pack granting one, and at the load of such a pack, the proof is attempted. With no engine reachable, the kernel starts or the pack loads, the state is unavailable, `byleave status` shows why, and the log records it.
- Pack load always succeeds, and its result reports the sandbox's state.
- A proof at start that finds an open route still refuses the start (NFR-SEC-4).
- Before a sandboxed action, the proof is attempted when the state is unproven or unavailable. If it fails for want of the engine, the action is held for the human with two answers, retry or stop. The hold is answered like any other: on the human channel, signed once a device is enrolled.
- An action whose tool classifies its own calls in the sandbox is held the same way before it is classified, and is classified only once a retry proves the sandbox; it is not rated up and escalated.
- Retry attempts the full proof again, the self-test included, not a ping. If it passes, the action runs; if the engine is still missing, the action is held again.
- Stop rejects the action with the reason, and the role is told.
- An engine failure during an action sets the state to unavailable.
- A proof that finds an open route, at any time, sets the state to unsafe. Every sandboxed action is then rejected and logged, with no hold. Retry and pack load do not clear it; only a restart whose proof passes does.
- While proven, one `docker info` before each sandboxed action reads the engine's ID and versions. A change sets the state back to unproven, and the action proves it again; a failed call sets it to unavailable.
- A proof older than `tool_sandbox.max_age_seconds` (global, an hour by default), measured between event timestamps, counts as unproven, and the next sandboxed action proves it again.
- Actions that need no sandbox run throughout, whatever the state.
- `k1_sandboxed_tools` passes with `--include-ignored`, and every invariant test stays.

### Step 3. Rename to By Your Leave (D-72, supersedes D-23)

**Done** (D-72, B-92). The product owner's own installation was moved on 2026-11-29: `byleave-migrate` applied, the new network block installed and Prospero's removed, the projects' old locks deleted, and the old programs and Docker volumes cleared.

**Build:** the crates as `by-your-leave` (the kernel), `byleave` (the command) and `by-your-leave-*`, and the programs as `byleave` and `byleave-*`, with every pipe, profile, container, volume, credential and lock name following; `byleave-migrate`; a top-level README; a list of where the public documents name the product owner's own machines and repositories; a release.

**Exit criteria**
- Before anything changes, the name is checked on crates.io, npm, PyPI and GitHub, for repositories and accounts, and by a trademark search (D-23).
- No `prospero` is left in the crates, binaries, pipe names, data paths, Docker names or documents, but in the history (the decision log, the milestone records, the spike reports, the release tags) in what is already written (the log's events, the signed statements' purpose, the Windows Hello keys of devices enrolled before the rename), and in what moves an installation from the old name (`byleave-migrate`, `MIGRATING.md`, `byleave sandbox remove-old`).
- No event in an existing log is rewritten, and no protocol version changes. A log written before the rename opens and verifies, its signatures included.
- A device enrolled before the rename signs without enrolling again.
- `byleave-migrate` shows what it would do and changes nothing without `--apply`; with it, it moves the stored credentials (never printing a secret), the Claude Code adapter's home and the old sandbox profile, and refuses while a kernel of either name runs. It lists what it leaves to the owner: the network block for the renamed AppContainer, the client accounts' Claude Code registration, the configuration's old names.
- A README at the top says what By Your Leave is, how it differs from tools that only coordinate agents, how to start, and the license.
- A release is tagged under the new name, and the private distribution is given the new binary and repository names and the new pin.

### Step 4. Second P-25 spike

**Done** (2026-11-29): every check passed, without a service (`docs/spikes/P-25-kernel-service.md`, "Second spike").

**Build:** a smaller set-up and clean-up script for the kernel's account and service, and the four checks the first spike left open. No kernel change is kept; the results go into `docs/spikes/P-25-kernel-service.md`.

**Exit criteria**, each with a recorded result:
- `git -c safe.directory=<project>`, on a repository owned by the other account, works from each account with the account's own git settings removed. The workspace tool, the version tool and the tool sandbox's sync work through it with the adapters' cleared environment.
- A file the kernel's account wrote can be saved from the owner's editor, and both accounts can still read and write it afterwards.
- After the owner's git repacks the repository (`git gc`), the kernel's git still reads it and the next sync fast-forwards it.
- A project in the owner's profile, with an explicit inherited rule for both accounts on its folder, syncs. The rest of the profile stays closed to the kernel's account.
- The spike's account, service, folders and Docker volumes are gone afterwards.

Hardened mode, planned as step 5, was postponed by the product owner on 2026-11-29 and moved to the possible improvements below. The `.git` patch and P-34 (D-76, B-97) shipped in its place, as v0.13.3.

### Step 5. Backlog, proposals only

Recorded, not scheduled. Each needs the product owner's confirmation before it is planned.

- (a) **Done** (D-77): adapters are fully trusted code, and each declares its network destinations, recorded and not enforced (P-28). Enforcing them is P-35.
- (b) **Confirmed in part** (D-91): the client library crate that renders the canonical approval view is stage C's first step. Still proposed: signed statements a person can read (P-29).
- (c) **Done** (D-78): a pack author's guide, `docs/PACKS.md` (P-30).
- (d) **Confirmed** (D-89 to D-97): chat stage C, as in the chat track above. Its part 4's open points are settled (D-103 to D-106).
- (e) **Built** (D-98, v0.16.0), the order check in `timed_out_in_order` and its own test in `tests/m4_exit_criteria.rs`: the test of a role that never returns made independent of the runner's speed. Its exit criterion: with the first attempt's `model.called` present, and with it absent, the test passes; with any other event missing or out of order, it fails.
- (f) **Set aside** by the product owner on 2026-12-01: submitting the project's own published security advisories to the RustSec database, so that they show on a crate's Security tab on crates.io. It was the optional last step of the v0.13.3 security release. It is a report of fixed issues, not an open one: `cargo deny check advisories` finds nothing in the workspace's dependencies, and `deny.toml` ignores nothing. No condition was given for taking it up again.

**Exit criteria:** each is a row of `DECISIONS.md`.

## Possible improvements

Designed, not scheduled, and not to be built until the product owner takes one up.

### Hardened mode (P-25, would amend D-69)

**Status:** postponed by the product owner on 2026-11-29. P-25 stays Proposed.

**Background:**
- Both spikes are in `docs/spikes/P-25-kernel-service.md`: the first (2026-11-28) from "Results" to "Recommendation", the second (2026-11-29) under "Second spike: the four checks left open". Their scripts are on the branches `spike/kernel-service` and `spike/p25-second`.
- Open: Q-30, whether hardened mode refuses a project whose own configuration defines a filter, merge or diff driver. Today such drivers are a known limit (D-76; `ARCHITECTURE.md`, section 13), and in hardened mode they would let a process running as the owner get code run as the kernel's account.
- Not tested: a virtual service account (`NT SERVICE\...`) in place of an account with a password.

**Build:** running the kernel as a Windows service under an account of its own, as an option of the installation. The owner's account becomes a client of the human channel. Both tool-sandbox mounts move out of the data folder. The default installation stays as D-69 has it.

**Exit criteria**
- An installation without the option behaves as before, and its tests pass unchanged.
- In hardened mode, the owner's account cannot open the data folder or the log: the channel's name is found without opening the folder, and no mount is under it.
- The probe's mount is read-only to the container's side; the bundle comes back through a writable folder outside the data folder, or with no mount at all.
- Every git command the kernel runs on a project passes `-c safe.directory=<project>`, for projects under the configured `projects` folder only.
- The agent sandbox's self-test passes inside the service, every route closed. The screen-capture route is reported closed, not as a known limit.
- From the owner's account, `byleave` works as a client of the human channel: status, approvals signed with Windows Hello, and a device's enrolment.
- The model adapters' credentials are kept in the kernel account's store.
- With no one signed in and no container engine, the kernel keeps running under step 2's rule.
- Q-30 is answered, and what it settles has a test.
- The set-up is documented, and a manual check is recorded.

## Deliberately deferred

| Item | Until | Why |
|---|---|---|
| Learner | M8 (built) | It needs a history of failures to learn from |
| Hash chain enforcement | M8 (built) | Append-only with restricted writes is enough while the builder is the only user |
| Signed checkpoints of the hash chain | Chat stage B (built) | Each signed decision names the head of the log (B-90); what comes after the last one is covered by the chain alone |
| Postmortem role (P-15) | The private distribution | It needs an issue tool, which belongs there (D-33, D-63) |
| Cross-pack limits | M7 | Meaningless with one pack |
| Orchestrator | M7 | The human can play goal-setter by hand. Its contract should survive two packs first |
| Graphical console | Chat stage C | A command line is enough to approve and inspect. A private dashboard is settled (D-52), and the rest of its shape is open (Q-18). Any shape is a client of the human channel (D-32) |
| Signed approvals, and class 3 approvals | Chat stage B (built) | Until a device is enrolled, a class 3 action is rejected (D-58) |
| Chat turns in the log | Chat stage C | In stage A, Claude Code calls its model itself, not through the model gateway (D-59) |
