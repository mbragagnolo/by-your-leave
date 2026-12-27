# Writing a pack

A pack is the part of By Your Leave that knows a domain. It says which roles work on a goal, what each may do, what "done" means, and how strict the limits are. The kernel knows no domain: everything it does with a pack comes from the pack's files.

This guide is for someone writing a pack outside this repository. It walks through the example pack `examples/packs/notes`, then lists every field. A test (`tests/d78_pack_guide.rs`) checks that the walkthrough below is the example pack as it is, and that every field this guide lists is one the kernel reads.

## What a pack is, and what it is not

A pack is **a folder of plain files**: a `pack.json` and the files it names, such as each role's instructions. It holds no code.

What a pack names but does not hold belongs to the **installation**, the configuration a person runs the kernel with:

| The pack names | The installation defines |
|---|---|
| a role's model, such as `writer` | the model binding `writer`: which adapter, which model, its price |
| a tool, such as `workspace.write` | the tool's adapter, in a tool folder (`tool_dirs`), with its `tool.json` |
| a skill, such as `note-style` | the skill's folder, in a skill folder (`skill_dirs`) |

So a pack is shared as its folder, and the person who installs it supplies the model bindings, tools and skills it names. A pack that names something the installation does not have does not load, and the error says what is missing.

**A pack may only make things stricter for itself.** Its limits may only tighten the kernel's defaults, it may only raise a tool's class, and its caps may only lower the installation's. Only a person loosens policy.

## Where a pack lives

The installation's configuration lists folders that hold packs (`pack_dirs`) and the packs to run (`packs`):

```json
{
  "packs": ["notes"],
  "pack_dirs": ["packs"],
  "skill_dirs": ["skills"],
  "tool_dirs": ["../tools"]
}
```

The kernel finds a pack by the `name` in its `pack.json`, in any of the `pack_dirs` or one folder below. While the kernel runs, a person can load, replace or remove a pack without stopping the others: `byleave pack --data <data folder> load notes`, or `remove notes`; `byleave pack --data <data folder>` lists the packs loaded. A pack with goals still open is not removed.

`examples/notes.json` is a whole configuration that runs the example pack.

## The example: `notes`

The `notes` pack writes short notes into a project's workspace. A planner splits the goal into notes, writers write them in parallel, each note is checked, and a person reviews the result.

```text
examples/packs/notes/
  pack.json
  roles/planner.md
  roles/writer.md
  roles/checker.md
```

Its `pack.json`:

<!-- guide: notes pack -->
```json
{
  "format": 1,
  "name": "notes",
  "version": "0.1.0",
  "description": "Writes short notes in a project's workspace: a planner splits the goal into notes, writers write them in parallel, each is checked, and the human reviews the result.",
  "roles": [
    {
      "name": "planner",
      "plans": true,
      "subscribes": ["goal.submitted"],
      "model": "planner",
      "instructions_file": "roles/planner.md",
      "output_schema": {
        "type": "object",
        "properties": { "path": { "type": "string", "pattern": "^notes/[a-z0-9-]+[.]md$" } },
        "required": ["path"]
      }
    },
    {
      "name": "writer",
      "model": "writer",
      "instructions_file": "roles/writer.md",
      "output_schema": {
        "type": "object",
        "properties": {
          "summary": { "type": "string" },
          "path": { "type": "string" },
          "text": { "type": "string" }
        },
        "required": ["summary", "path", "text"],
        "additionalProperties": false
      },
      "tools": ["workspace.read", "workspace.write"],
      "skills": ["note-style"]
    },
    {
      "name": "checker",
      "checks": "writer",
      "model": "checker",
      "instructions_file": "roles/checker.md"
    }
  ],
  "criteria": {
    "writer": [
      {
        "name": "length",
        "tool": "note-style.length",
        "arguments": { "field": "text", "min_words": 20, "max_words": 200 }
      }
    ]
  },
  "limits": {
    "budget.actions": 30,
    "cumulative.workspace.write": 20000,
    "rate.workspace.write": 20
  },
  "final_review": true
}
```

What happens when a goal is submitted to it:

1. **The planner wakes**, because it subscribes to `goal.submitted`. It has `plans: true`, so its work is a plan: a list of items, each for one role. Its `output_schema` is what each item adds to the kernel's own fields, here a `path` under `notes/`.
2. **The kernel makes a task of each item** and runs the items whose predecessors are done, in parallel. The writer has no `subscribes`: a plan item wakes it.
3. **The writer loads its skill.** It may load `note-style`, so it sees that skill's name and description and asks for it; the kernel logs the skill's text and invokes the writer again with it.
4. **The writer acts.** It may propose actions with `workspace.read` and `workspace.write`, and nothing else. A read can ask for part of a file, with `first_line` and `lines`, and every read says how many lines the file has (`total_lines`), so a role on a long task can read only the part it needs (D-121). Each action goes through the action gateway: it is classified from the tool's declaration, checked against the policy, then run, sent to a person, or rejected.
5. **The writer hands in its work**, which must match its `output_schema`.
6. **The work is checked.** First the criteria, in order: the kernel itself runs `note-style.length` on the work, a class 0 tool from the `note-style` skill. Then the checker role, which `checks: "writer"`, gives its verdict. A failed check sends the work back to the writer, with the reasons; after too many failed checks it goes to a person.
7. **A person reviews the result**, because of `final_review: true`, and the goal completes.

The limits allow at most 30 actions per goal, 20,000 bytes written in all (the workspace tool counts a write's amount in bytes), and 20 writes a minute. Past any of them, the next action waits for a person.

## Roles

A role is one kind of participant. Each time it is woken, it is invoked afresh: a model, or a program, is given its instructions, the event that woke it and its own history from the log, and returns one proposal. A role keeps nothing between invocations. Everything it knows comes from the log.

Every role runs in the agent sandbox: no network, no access to the log, no credentials, no files. It cannot call a tool. It can only propose.

### What wakes a role

- **`subscribes`**: event types, usually `goal.submitted`. The role wakes for those events of its own pack only.
- **A plan item** for the role, as the writer above.
- **`checks`**: a checker wakes when the role it checks hands in work.

A role that nothing wakes never runs.

### A model or a program

- **`model`**: the name of a model binding in the installation.
- **`handler`**: a program, in place of a model. It gets the same invocation, in the same sandbox, and returns the same kind of proposal; it makes no model call. A path relative to the pack folder, or a file name in the kernel's adapter folder.

A role has exactly one of the two.

### Instructions

`instructions` holds them in `pack.json`; `instructions_file` names a file relative to the pack folder. Write them as you would brief a capable colleague who has never seen the domain: what the role does, what it hands in, what to do when its work is rejected. The kernel adds the rest: the shape of what to return, the tools and skills it may use, its history.

Instructions are guidance, not a guarantee. "Never write outside `notes/`" in the instructions is a wish. `tool_arguments` (below) is a rule the kernel enforces.

### What a role returns

One proposal, a JSON object with exactly one of these keys:

| Key | What it is | What the kernel does |
|---|---|---|
| `work` | the role's work product, matching its `output_schema` | validates it, logs it, runs the checks |
| `action` | `{ "tool": ..., "arguments": {...} }` | classifies it, applies the policy, then runs it, asks a person, or rejects it |
| `question` | `{ "text": ..., "options": [...] }` for a person | asks, and invokes the role again with the answer |
| `skill` | a skill's name, or `name/path` for one of its files | logs its text and invokes the role again with it |
| `need` | `{ "text": ... }`: something outside the role's grants | the orchestrator may route it as a goal to another pack |

A role is shown only the branches it may use: an `action` per tool it is granted, a `skill` if it may load any, a `need` only while the installation has an orchestrator, and never to a checker. Nothing a role returns has any effect until the kernel has checked and logged it. A class a role claims for its action is ignored.

### Planners

A role with `plans: true` hands in a plan:

```json
{ "items": [
    { "id": "intro", "role": "writer", "brief": "What the project is for", "path": "notes/intro.md" },
    { "id": "setup", "role": "writer", "brief": "How to set it up", "path": "notes/setup.md", "after": ["intro"] }
] }
```

`id`, `role` and `brief` are the kernel's; `after` names items that must be done first; the rest is what the planner's `output_schema` adds. Each item becomes a task, checked on its own. A task that fails does not fail the goal: a person is asked whether to retry it, skip it or stop.

### Checkers

A role with `checks: "<role>"` judges that role's work. Its output is fixed:

```json
{ "passed": false, "reasons": ["The note does not say where the figure comes from."] }
```

Give each reason as a sentence the role can act on: it is what that role sees when its work comes back. A checker should use a different model from the role it checks where it can, since two of the same model share blind spots.

### Grants: tools and skills

- **`tools`**: the tools the role may propose actions with. The kernel checks each against the installation's tools when the pack loads.
- **`tool_arguments`**: for a tool in `tools`, a JSON Schema its arguments must also match. The grant then holds only for those arguments; an action outside it is rejected as not granted. Use it to keep a role to one folder:

  ```json
  "tool_arguments": {
    "workspace.write": {
      "type": "object",
      "properties": { "path": { "type": "string", "pattern": "^notes/" } }
    }
  }
  ```

- **`skills`**: the skills the role may load. A skill grants no tool.

### Other fields

- **`output_schema`**: the JSON Schema the role's work must match. A checker's is fixed; a planner's is what each item adds.
- **`clock`**: `true` tells the role when its invocation started, in UTC, as logged. Without it, the same history gives the role byte-identical input, which replay relies on, so set it only for a role that needs the time.

## Checks

`criteria` says, per role, what its work must pass before the checker role sees it. Each criterion is an action the kernel proposes on the work:

```json
"criteria": {
  "writer": [
    { "name": "length", "tool": "note-style.length",
      "arguments": { "field": "text", "min_words": 20, "max_words": 200 } }
  ]
}
```

- **The tool** must be class 0, as it runs on every piece of work without asking anyone; a pack whose criterion names any other does not load. The kernel calls it with the criterion's `arguments` plus the work as `work`, and it answers `{"passed": ..., "reasons": [...]}`.
- **In order:** each criterion runs only once the one before it passed, and the checker role only once the last one passed. The first that fails stops the check, and its reasons go back to the role.
- **Deterministic first.** A criterion costs no model call. Put everything that code can check in criteria, and leave the checker role what needs judgement.
- **`on_fail: { "rework": "<role>" }`**: where a failure goes. Without it, the role whose work failed does it again. With it, the nearest earlier task that role did is sent back with the reasons, and every task after it runs again.

After `max_failed_checks` failures (three unless set), the work goes to a person.

## Tools

A tool is an action a role may propose. Tools belong to the installation: one registry, shared by every pack. A pack only grants them. If your pack needs a tool the installation does not have, the tool is a separate thing to write and install.

**Each tool declares how hard its actions are to undo**, its class:

| Class | Meaning | Examples |
|---|---|---|
| 0 | No side effects | read, search |
| 1 | Undone inside the system | a versioned file edit |
| 2 | Undone at a cost, or with someone else's help | a refund, spending money, moving a meeting others attend |
| 3 | Cannot be undone | publishing, disclosure, deleting without a backup |

The class comes from the tool's declaration and the action's arguments, never from the role. A tool that declares none is class 3. Actions at or above the threshold (2 unless set) wait for a person, and a class 3 action needs a signed approval and a delay. The person approves the action, rejects it, or stops it. A rejection is shown to the role, which may try another way. `stop` rejects the action and stops the goal, so the role is not asked again (D-102).

**A pack may raise a tool's class for itself** with `tool_classes`, never lower it. The `errands` example makes every write wait for a person:

```json
"tool_classes": { "workspace.write": 2 }
```

**Writing a tool.** A tool adapter is a program with a `tool.json` beside it, in one of the installation's `tool_dirs`. The kernel starts it for each call and exchanges one JSON line each way: `classify`, `execute`, and, where the declaration says so, `simulate` and `undo`. `tools/workspace/tool.json` is a full declaration, and `crates/by-your-leave-protocol/src/tool.rs` is the protocol. A tool that runs code a role wrote declares `"sandbox": true` and runs in the tool sandbox, a Linux container with no network. A tool that needs its project's dependencies there declares `"supply": true` and reads them at `/supply`, read-only; a host tool that declares it gets the same folder, `supply_dir`, and may write it, which is where a tool that downloads what the project's lockfile names puts them (D-83).

**An adapter is trusted code.** It runs outside every sandbox, as the person who runs the kernel, with their files and their network, and it holds its own credentials. Install only adapters you would run yourself. Each declares the network destinations it reaches, as `host:port` in its `tool.json` (`"network": ["api.example.com:443"]`, or `[]` for none). The kernel logs the declaration and `byleave status` shows it, but nothing enforces it.

## Skills

A skill is knowledge, not a capability: instructions and reference material for doing a kind of work well. It is a folder in one of the installation's `skill_dirs`:

```text
note-style/
  SKILL.md         front matter (name, description), then the instructions
  reference/...    files the instructions point to
  scripts/...      programs, which run only as registered tools
  tool.json        declares those scripts as tools
```

`examples/skills/note-style` is the example. A role sees the `name` and `description` of each skill it may load, so the description should say when to load it. Its version is a hash of the folder, so every change is a new version, and the log records which version each role read.

A script in a skill is a tool like any other. It is registered from the skill's `tool.json`, and a role may use it only if the pack grants it. The `length` check above is such a script.

## Limits

`limits` sets the pack's defaults. Each holds until a person sets a value for the pack, and each may only be stricter than the kernel's:

| Key | What | The kernel's default |
|---|---|---|
| `threshold` | actions of this class and above wait for a person | 2 |
| `budget.spend_micros` | model spend per goal, in millionths of a US dollar | 1,000,000 |
| `budget.model_calls` | model calls per goal | 40 |
| `budget.actions` | actions per goal | 40 |
| `budget.day.spend_micros`, `budget.day.model_calls`, `budget.day.actions` | the same per UTC day, for the pack | none |
| `cumulative.<tool>` | the most a goal's actions with that tool may add up to, in the tool's own unit | none |
| `rate.<tool>` | the most actions with that tool approved in one minute | none |
| `review.sample_rate` | the share of actions that ran without asking that a person is shown afterwards | 0.05 |
| `class3.delay_seconds` | how long a signed class 3 approval waits before it runs | 600 |
| `repeat_limit` | how many steps in a row may each repeat an earlier step of the same task (same tool, arguments and result) before the task waits for a person | 3 |

A budget that runs out holds the goal for a person, and so does a role that keeps repeating the same step (D-122). A cumulative or rate limit makes the next action wait for a person.

The pack may also lower the installation's caps:

| Field | What | The installation's default |
|---|---|---|
| `max_attempts` | invocations of a role for one trigger before the goal fails | 3 |
| `max_invocations_per_goal` | role invocations a goal may take, retries included | 16 |
| `max_failed_checks` | failed checks before the work goes to a person | 3 |
| `deadlines.invocation_s` | how long one invocation may take | 900 |
| `deadlines.action_s` | how long one action may take | 600 |
| `deadlines.escalation_s` | how long an escalation may wait for a person; then an action is rejected and its task fails, and a question's task fails (D-109) | 14,400 |
| `deadlines.need_s` | how long a need may wait for an outcome before its task fails | 86,400 |

## Sensitive packs

Some work should reach no model run by someone else: health and finance are the usual candidates. Whether it does is your call, not the pack's (D-108). A pack cannot mark itself sensitive, and no pack is sensitive until the installation's configuration says so:

```json
"sensitive_packs": ["health", "finance"]
```

Each name must be a pack the configuration loads, or the kernel refuses to start. A sensitive pack's roles must be bound to local models, and the kernel refuses to start, or to load the pack, while one is bound to a hosted model. Its checkers and planners are roles too; a role a handler answers for calls no model, and may stay. Its results reach you in full, on the dashboard and on the command line. A hosted model is told only that its goals ended: a hosted chatbot, a model client through `byleave-mcp`, a hosted role of a later goal, a hosted orchestrator or learner, and a replay on a hosted binding.

**Local or hosted.** A model is local when its adapter declares its `network` and every destination there is on this machine or on your private mesh:
- a loopback address (`localhost`, `127.0.0.1` or any `127.x.x.x`, `[::1]`);
- an address in `100.64.0.0/10`, the range Tailscale and similar meshes give machines.

Any other destination, or no `network` declaration at all, makes it hosted. The kernel judges by the declaration and resolves no name. A llama.cpp server on this machine, declared as `"network": ["127.0.0.1:8080"]`, is local. `byleave status` shows each model adapter as local or hosted.

## A pack's project

A goal names the project it works in. When a pack's roles work in one project only, you can name it once in the installation's configuration, and a goal submitted for that pack without a project gets it (D-113):

```json
"pack_projects": { "game": "rain" }
```

Each key must be a pack the configuration loads, and each value a project name, or the kernel refuses to start. A goal that names a project keeps its own. `byleave pack` shows each pack's project. As for sensitive packs, this is your call: a pack's own `pack.json` cannot name a project, so the pack stays usable in any project.

The key needs version 0.17.2 or later. An earlier kernel refuses `pack_projects` as a field it does not know and does not start, so upgrade the binaries before you add it to the configuration.

## Every field

`pack.json`, with every field the kernel reads. Only `format`, `name`, `version`, `description` and `roles` are required. Here a planner hands items to a researcher and a writer; the writer's work is checked by a criterion, whose failures go back to the researcher, and then by a reviewer that is a program instead of a model.

<!-- guide: every field -->
```json
{
  "format": 1,
  "name": "example",
  "version": "1.0.0",
  "description": "What goals this pack takes, in words an orchestrator can route on.",
  "roles": [
    {
      "name": "planner",
      "subscribes": ["goal.submitted"],
      "plans": true,
      "model": "planner-model",
      "instructions_file": "roles/planner.md",
      "output_schema": { "type": "object", "properties": { "path": { "type": "string" } } }
    },
    {
      "name": "researcher",
      "model": "doer-model",
      "instructions_file": "roles/researcher.md",
      "output_schema": { "type": "object", "properties": { "summary": { "type": "string" }, "sources": { "type": "array" } }, "required": ["summary"] },
      "tools": ["workspace.read"],
      "clock": true
    },
    {
      "name": "writer",
      "model": "doer-model",
      "instructions": "Write the item of the plan that is your task from the research before it, then hand in what you wrote.",
      "output_schema": { "type": "object", "properties": { "summary": { "type": "string" } }, "required": ["summary"] },
      "tools": ["workspace.write"],
      "tool_arguments": { "workspace.write": { "type": "object", "properties": { "path": { "type": "string", "pattern": "^out/" } } } },
      "skills": ["house-style"]
    },
    {
      "name": "reviewer",
      "checks": "writer",
      "handler": "handlers/review.exe"
    }
  ],
  "criteria": {
    "writer": [
      { "name": "size", "tool": "house-style.size", "arguments": { "max_words": 300 }, "on_fail": { "rework": "researcher" } }
    ]
  },
  "limits": { "threshold": 1, "budget.actions": 20, "rate.workspace.write": 10 },
  "tool_classes": { "workspace.write": 2 },
  "max_attempts": 2,
  "max_invocations_per_goal": 12,
  "max_failed_checks": 2,
  "deadlines": { "invocation_s": 300, "action_s": 120, "escalation_s": 3600, "need_s": 3600 },
  "final_review": true
}
```

- **`format`**: 1.
- **`name`**: unique among the installation's packs. Every event of the pack's goals carries it.
- **`version`**: yours to set. The kernel logs it with `pack.loaded`, again whenever the version or the default limits change. Raise it with every change you share.
- **`description`**: what goals the pack takes. The orchestrator routes goals on it, and `byleave` shows it.
- **`final_review`**: `true` has a person review the goal's result before it completes.

Role names need only be unique within the pack.

## Trying a pack without a model

The scripted model adapter answers from rules instead of calling a model, so a pack can be run end to end for nothing:

```json
"adapters": { "scripted": { "command": "byleave-model-scripted", "network": [] } },
"models": {
  "planner": {
    "adapter": "scripted",
    "settings": { "model": "scripted", "rules": [
      { "when_contains": "Outcome:", "text": "{\"work\": {\"summary\": \"done\"}}" },
      { "text": "{\"action\": {\"tool\": \"workspace.write\", \"arguments\": {\"path\": \"out/a.md\", \"content\": \"hello\"}}}" }
    ] },
    "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
  }
}
```

The first rule whose `when_contains` text occurs in the request answers; a rule without one always matches. `examples/scripted.json` is a whole configuration.

Then:

```
byleave run --data .\try --config try.json --goal "Write a note on the backlog" --until-idle
byleave events --data .\try --goal <goal id>
byleave tree --data .\try <goal id>
byleave verify --data .\try
```

- **`--simulate`** runs the goal against the tools' simulators, where they have one; an action whose tool has none is refused.
- **`byleave escalations`** and **`byleave answer`** play the person.
- **A fresh data folder** per try keeps one run's history out of the next.

## Before you share it

- Every role is woken by something, and every tool, skill and model it names is listed for whoever installs the pack.
- What code can check is a criterion, not a sentence in the checker's instructions.
- Every rule that matters is a grant, a `tool_arguments` schema, a class or a limit, not only an instruction.
- The limits fit the goals: a runaway goal stops at the budget, not at the installation's daily one.
- The pack ran end to end with the scripted adapter, and its log verifies.
