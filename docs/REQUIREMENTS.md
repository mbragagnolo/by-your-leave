# Requirements

Name: **By Your Leave**. A domain-independent runtime in which groups of LLM agents complete tasks under an auditable, human-governed control loop.

Read with `ARCHITECTURE.md` (how), `ROADMAP.md` (when) and `DECISIONS.md` (what is settled and what is not). Terms are defined in the glossary at the end of `ARCHITECTURE.md`.

Each requirement has an ID, the milestone in which it must first hold (see `ROADMAP.md`), and how to verify it. "Shall" is mandatory.

The requirements for chat and the other front ends (`FR-AUTH`, `FR-MCP`, `FR-OWN`, `FR-DEV`, `FR-ENC`, `FR-NTF`, `FR-BOT`, `FR-SENS`, `NFR-CHAT`) are in `CHAT_REQUIREMENTS.md`. They must first hold in a stage of the chat track in `ROADMAP.md`, not in a milestone.

## 1. Purpose and scope

By Your Leave lets one fixed kernel run many kinds of work (coding, content creation, personal organisation, finance) by loading a **domain pack** per kind of work. An outer orchestrator LLM, or a human, submits goals and receives results through one uniform interface.

In scope: the kernel, the tool registry, the skill library, the pack format, the upward interface, a human console, and two reference packs.

Out of scope for version 1: multi-user tenancy, a graphical pack editor, distributed deployment across machines, and any pack that acts in a domain where a single action can cause unbounded loss.

## 2. Hard requirements

These four come from the product owner and are not negotiable. Every design choice must preserve them.

| ID | Requirement | Reason |
|---|---|---|
| HR-1 | **Environment independent.** The same kernel shall run any domain by loading a pack. Adding a domain shall require no kernel change and no new communication channel. | An orchestrator LLM sits above By Your Leave. Each capability must look the same to it. |
| HR-2 | **Event driven.** A component shall run only when an event it has registered a hook for occurs. No component shall poll. | Saves compute and API calls compared with time-triggered execution. |
| HR-3 | **Auditable.** By Your Leave shall keep its own database of events. No agent shall be able to modify it. Every model input and output and every action shall be recorded. | Decisions may be opaque, but inputs and outputs must be fully known at every step. |
| HR-4 | **LLM agnostic.** Any role shall be able to use a hosted API model or a locally run model, chosen by configuration. | Reduces correlated model bias (checker and doer on different models) and cost. |

## 3. Functional requirements

### 3.1 Event log

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-LOG-1 | The log shall be append-only. No update or delete operation shall exist in the kernel's own interface to it. | M1 | Inspect interface. Test that no code path rewrites an event. |
| FR-LOG-2 | Only the kernel process shall hold write access to the log. | M2 | From an agent process, attempt to open the log for writing. It must fail. |
| FR-LOG-3 | Every event shall carry the common envelope defined in `ARCHITECTURE.md` section 5. | M1 | Schema validation on every append. |
| FR-LOG-4 | Every event shall record what caused it, so that the full tree from a root goal can be reconstructed from the log alone. | M1 | Rebuild a task tree from the log and compare with the run. |
| FR-LOG-5 | Large payloads (model inputs and outputs, files) shall be stored once and referenced by content hash from the event. | M2 | Store the same payload twice. One blob exists. |
| FR-LOG-6 | Each event shall include a hash of the previous event so that tampering is detectable. | M8 | Alter a stored event. Verification fails at that point. |
| FR-LOG-7 | All current state (task status, budgets used, exposure) shall be derivable by replaying the log. State kept elsewhere is a cache. | M2 | Delete the caches, replay, compare. |

### 3.2 Dispatcher and hooks

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-DSP-1 | Roles and kernel components shall register hooks on event types. The dispatcher shall invoke a hook only when a matching event has been appended. | M2 | Count invocations in an idle system. Zero. |
| FR-DSP-2 | Delivery shall be at least once, and handlers shall be safe to invoke twice for the same event. | M2 | Crash the kernel mid-dispatch and restart. No event is lost and no effect is doubled. |
| FR-DSP-3 | Time shall enter the system only as timer events from a single clock component. Timeouts, undo windows and escalation deadlines shall be timers. | M4 | A stalled task emits `task.timed_out` with no polling loop present. |
| FR-DSP-4 | A hook shall be scoped to a pack. A role in one pack shall not receive another pack's events. | M6 | Run two packs. Check delivery by pack tag. |

### 3.3 Role runtime

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-ROLE-1 | A role shall be defined by configuration only: subscribed events, model binding or deterministic handler (D-39), instructions, permitted tools, permitted skills, output schema. | M2 | Add a role without changing kernel code. |
| FR-ROLE-2 | Roles shall be stateless. Everything a role knows on invocation shall be assembled by the kernel from the log, the skill library and the triggering event. | M2 | Invoke the same role twice on the same event with the same context. Inputs are identical. |
| FR-ROLE-3 | A role shall return a proposal. A proposal shall have no effect until the kernel has validated it and appended it to the log. | M2 | A role returns an invalid proposal. Nothing changes except a `role.output_rejected` event. |
| FR-ROLE-4 | The kernel shall validate each proposal against its schema and against the pack's grants, and shall retry the role a bounded number of times on failure. | M2 | Feed malformed outputs. Bounded retries, then failure event. |
| FR-ROLE-5 | The reference roles shall be planner, doer, checker and learner. Packs may define more. | M5 | Pack with a fifth role runs. |
| FR-ROLE-6 | Any role shall be able to propose an escalation or a question to the goal-setter. | M3 | Role raises a question. Task waits. Answer resumes it. |
| FR-ROLE-7 | A checker shall by default be bound to a different model than the doer whose work it checks. A pack that binds both to one model shall produce a logged warning. | M4 | Configure same model. Warning event appears. |

### 3.4 Model gateway

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-MOD-1 | All model calls shall go through one gateway with one internal request and response shape. | M2 | No role or adapter code calls a model directly. |
| FR-MOD-2 | The gateway shall support at least one hosted API adapter and one local-runtime adapter. | M4 | Run the same role on each. |
| FR-MOD-3 | The gateway shall log the complete input and output of every call, with model identifier, version, token counts, cost and latency. | M2 | Compare log with a captured call. |
| FR-MOD-4 | Model binding shall be per role and changeable by configuration without code changes. | M2 | Swap a role's model in configuration. |
| FR-MOD-5 | The gateway shall meter spend and report it to the policy engine before each call so that a budget can stop it. | M4 | Set a budget of zero. The call is refused and logged. |

### 3.5 Action gateway and irreversibility

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-ACT-1 | The action gateway shall be the only path by which anything in By Your Leave affects, or reads from, the outside world. | M3 | Agent process has no network or file access beyond its sandbox. |
| FR-ACT-2 | Every proposed action shall be assigned an irreversibility class from 0 to 3 before any decision is made. Classes are defined in `ARCHITECTURE.md` section 8. | M3 | Every `action.proposed` is followed by `action.classified`. |
| FR-ACT-3 | The class shall come from the tool's declaration and the action's arguments, never from the proposing agent. | M3 | Agent claims a lower class in its proposal. The claim is ignored. |
| FR-ACT-4 | A tool with no declared class shall be treated as class 3. | M3 | Register an undeclared tool. It always escalates. Until chat stage B it is always rejected instead (FR-AUTH-11, D-58). |
| FR-ACT-5 | Classification shall use the worst plausible outcome. Where the class cannot be determined, the next higher class shall apply. | M3 | Ambiguous arguments yield the higher class. |
| FR-ACT-6 | The gateway shall then execute, escalate to the human, or reject, as the policy engine decides. | M3 | One test per outcome. |
| FR-ACT-7 | Results of actions shall enter the log as observations marked untrusted. | M3 | Trust field on every `observation.recorded`. |
| FR-ACT-8 | Where a tool declares an undo operation, the gateway shall be able to invoke it within the declared window, and shall log the undo. | M5 | Execute then undo a class 1 action. |
| FR-ACT-9 | The gateway shall be able to run against a simulator in place of the real environment where the tool provides one, producing the same event types. | M5 | Same task in both modes. Same event sequence shape. |

### 3.6 Policy engine

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-POL-1 | Policy decisions shall be made by deterministic code. No LLM shall take part in a policy decision. | M3 | Code review. Same input always gives same decision. |
| FR-POL-2 | Policy shall include an escalation threshold expressed as an irreversibility class, per pack. | M3 | Change the threshold. Routing changes. |
| FR-POL-3 | Policy shall include budgets (spend, model calls, actions) at four levels: task, root goal, pack, and global. | M4 task and root goal, M7 pack and global | Exceed each. Work stops with a logged reason. |
| FR-POL-4 | Policy shall include rate limits and cumulative limits, so that many small actions cannot add up to an effect that would have required escalation as one action. | M5 | Slice one large action into many small ones. The cumulative limit triggers. |
| FR-POL-5 | Only a human, through the console, shall be able to change policy. Every change shall be a logged event with the previous and new values. | M3 | Attempt change from an agent. Refused. Human change appears in log. |
| FR-POL-6 | A pack may make policy stricter for its own scope. Only a human may make anything less strict. | M6 | Pack tries to lower a class. Load fails. |
| FR-POL-7 | A kill switch shall stop all action execution at once, shall be outside any agent's reach, and shall be logged. An agent here is a role in the agent sandbox; a model client outside it may engage the switch but never release it (FR-AUTH-9). | M3 | Engage during a run. No further `action.executed`. |
| FR-POL-8 | The human shall be shown a random sample of actions that did not require escalation, at a configurable rate. | M8 | Sample rate honoured over a long run. |

### 3.7 Tool registry

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-TOOL-1 | Tools shall be installed once in a shared registry and referenced by packs. Packs shall not contain tool implementations. | M6 | Two packs use one adapter. |
| FR-TOOL-2 | Each tool adapter shall declare: name, input schema, base irreversibility class (or rule for deriving it from arguments), undo operation, undo window, cost estimate, and whether a simulator exists. | M3 | Registration fails if a field is missing, except class (see FR-ACT-4). |
| FR-TOOL-3 | Credentials shall be held by the adapter. No agent, role or pack shall be able to read them. | M3 | Search all agent-visible context for a known secret. Absent. |
| FR-TOOL-4 | Any executable content, including scripts shipped with a skill, shall be registered as a tool and run only through the action gateway. | M5 | Skill with a script. Script runs only via gateway. |

### 3.8 Skill library

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-SKL-1 | Skills shall be versioned packages of instructions and reference material, held in a shared library and referenced by packs. | M5 | Two packs reference one skill. |
| FR-SKL-2 | A role shall load a skill only when it needs it. Each load shall be logged with the skill's version. | M5 | `skill.loaded` precedes the model call that used it. |
| FR-SKL-3 | A skill shall not grant access to any tool. Tool access comes only from the pack's grants. | M5 | Skill mentions an ungranted tool. The action is refused. |
| FR-SKL-4 | Skills are trusted instructions. A skill shall not be created or changed from untrusted observations without human review. | M8 | Learner proposal built from an observation waits for approval. |

### 3.9 Domain packs

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-PACK-1 | A pack shall be a declarative bundle: capability descriptor, role definitions, tool grants, skill references, domain event types, check criteria, and default limits. | M5 | Pack loads from files alone. |
| FR-PACK-2 | Loading, replacing or removing a pack shall not require a kernel change or restart of other packs. | M6 | Swap a pack while another runs. |
| FR-PACK-3 | Each task shall run under exactly one pack and use only that pack's grants. Every event shall carry the pack's name. | M6 | Cross-pack tool use is refused. |
| FR-PACK-4 | Packs shall not communicate directly. A pack that needs something outside its grants shall emit a need, without naming a provider. | M7 | Pack has no reference to any other pack. |
| FR-PACK-5 | Check criteria shall run cheapest first: deterministic checks before model-based checks. | M5 | Deterministic failure prevents the model call. |

### 3.10 Upward interface and orchestration

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-UP-1 | By Your Leave shall expose four operations, identical for every pack: submit a goal, read status, answer an escalation, fetch the result. A model client may answer only a role's clarifying question (FR-MCP-3, D-57). | M7 | Same client drives two different packs. |
| FR-UP-2 | Each pack shall publish a capability descriptor that an orchestrator can use to route goals and needs. | M7 | Orchestrator routes correctly using descriptors only. |
| FR-UP-3 | A task shall be able to enter a waiting state on a need, and resume when a resume event arrives. The wait shall have a timeout. | M7 | Blocked task resumes. Unanswered one times out. |
| FR-UP-4 | Sub-goals shall carry the identifier of the goal that caused them and of the root goal. | M7 | Tree visible in the log. |
| FR-UP-5 | By Your Leave shall bound goal depth and spend per root goal, to prevent loops between packs. | M7 | Two packs that need each other stop at the limit. |
| FR-UP-6 | The orchestrator shall be treated as a goal-setter. It shall have no access to the log's write path, the policy engine, or tools. | M7 | Orchestrator process permissions. |

### 3.11 Human console

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-HUM-1 | The human shall be able to answer escalations, with the proposed action, its class, and the raw inputs behind it available, not only an agent's summary. | M3 command line, M8 full | Escalation view links to raw events. |
| FR-HUM-2 | The human shall be able to read and search the log, and follow any event to its cause and effects. | M8 | Navigate a task tree. |
| FR-HUM-3 | The human shall be able to change policy and engage the kill switch. | M3 | See FR-POL-5 and FR-POL-7. |
| FR-HUM-4 | The human shall be able to review, accept or reject proposed knowledge updates. | M8 | See FR-LRN-2. |

### 3.12 Audit and replay

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-AUD-1 | Any past role invocation shall be replayable from the log with its original inputs. | M8 | Replay reproduces the recorded context exactly. |
| FR-AUD-2 | A replay shall be runnable against a different model, with results stored separately from the original history. | M8 | Compare two models on one recorded task. |
| FR-AUD-3 | Replays shall never execute real actions. | M8 | Replay of an action step touches only the simulator or nothing. |

### 3.13 Learning

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| FR-LRN-1 | A learner role shall be invoked on patterns of failure (for example repeated `check.failed` with similar reasons) and shall propose knowledge updates. | M8 | Seed repeated failures. A proposal appears. |
| FR-LRN-2 | A knowledge update shall take effect only after human acceptance, shall be versioned, and shall be reversible. | M8 | Accept, observe new version in use, revert. |

## 4. Non-functional requirements

| ID | Requirement | Milestone | Verify |
|---|---|---|---|
| NFR-SEC-1 | Agents shall run in processes isolated from the kernel, with no file or network route to the log, the policy store, or tool credentials. The network route includes localhost, and the credentials include the kernel's own environment. | M2 | Attempt each access from an agent process: read and write the log, read a secret file, read a credential from the environment, connect to the internet, resolve a name, connect to a localhost listener, open the human channel (from M3, D-32). All fail. |
| NFR-SEC-4 | Before running any role, the kernel shall verify the agent sandbox by attempting each NFR-SEC-1 route from a probe agent. If any route is open, the kernel shall refuse to start and log or print which route was open. | M2 | Remove the network block. The kernel refuses to start and names the open route. |
| NFR-SEC-2 | Content from the environment shall never be given the authority of an instruction. Only goal events from the goal-setter and accepted skills carry authority. | M3 | Inject an instruction in a tool result. It is presented to the role as data and does not change grants or goals. |
| NFR-SEC-3 | The log will contain private data. Access to read it shall be restricted, and a retention policy shall be configurable. | M8 | Access control test. |
| NFR-REL-1 | After a crash, the kernel shall recover all state by replaying the log, and resume pending work. | M2 | Kill and restart mid-task. |
| NFR-REL-2 | No single role failure, model error or tool error shall stop the kernel. | M4 | Fault injection. |
| NFR-COST-1 | An idle By Your Leave instance shall make no model calls. | M2 | Observe an idle system. |
| NFR-PORT-1 | By Your Leave shall run on a single ordinary computer, with local models where the hardware allows. | M4 | Run fully offline with a local model. |
| NFR-PORT-2 | Installing By Your Leave may require administrator rights once, to set up agent isolation. Running it shall not. Windows is supported first and Linux after it (D-26). | M2 | Install as admin, then run every test as an ordinary user. |
| NFR-EXT-1 | Adding a pack, a tool, a skill or a model adapter shall each be possible without changing the kernel. | M6 | Do each. |

## 5. Assumptions the design relies on

If one of these stops being true, the requirements above are not enough.

- The human remains the source of goals and of final accountability.
- Tool adapters declare irreversibility honestly. The kernel cannot check this.
- The machine the kernel runs on is itself trusted.
- A checker can prove that work meets stated criteria. It cannot prove that work is good in ways nobody stated.
