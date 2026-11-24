# Kiln inventory (preliminary)

**Status: draft, built from kiln's README only.** The product owner has said the README may be out of date. Before milestone 5 migrates anything, the coding agent must check every row against the kiln repository itself (`manifest.json`, each `SKILL.md`, each `scripts/` folder), correct this file, and get the product owner's agreement.

This file sorts kiln into Prospero's shapes, as `ROADMAP.md` M5 requires.

## 1. What kiln is

- Twenty-three Claude Code skills, organised as the departments of a game studio: design, art, audio, code, QA, production. One of the twenty-three, `studio-core`, is a shared Python package that the art skills import, not a studio job.
- Each skill has the same shape: `SKILL.md` (contract and workflow), `scripts/` (Python), `templates/` (data files), `reference/` (lessons learned).
- Skills hand off through files. One skill's output file is the next one's input. `manifest.json` records what each skill takes from and hands to.
- A project's own values live in the project's `bible/`, never in a skill.
- The `game-factory` skill runs the chain. It tracks each step's state by hashing what the step read and wrote, runs the mechanical steps itself, hands the rest to the model with a brief, and stops at a failed check, a stub, or the one human gate (a QA session).
- It targets Godot, scaffolds a project with `tools/new_project.py`, and uses GUT for tests.

## 2. Vocabulary

Kiln and Prospero use two words differently. Use the Prospero meaning in all Prospero documents.

| Word | In kiln | In Prospero |
|---|---|---|
| Skill | A whole unit: instructions, scripts, templates and lessons, acting as one studio job | Knowledge only: instructions and reference material. Scripts are tools |
| Role | A studio job, such as level artist | A kernel function: planner, doer, checker, learner |

So one kiln skill splits into up to four Prospero parts: a skill, some tools, some check criteria, and a role configuration that binds them.

## 3. Where kiln already agrees with Prospero

These are worth keeping exactly as they are.

| Kiln rule | Prospero equivalent |
|---|---|
| Data in, data out. Every hand-off is a file a person can diff | `work.produced` events that reference files by content hash |
| The judge is a measurement, taste comes after | Check criteria, deterministic first (FR-PACK-5) |
| Project-agnostic skills, values in the bible | Packs and skills hold no project data |
| Nothing advances past a failed check | A hook on `check.passed` gates the next step |
| One human gate, the QA session | An escalation to the goal-setter |
| The reference folder is where mistakes are written down | The learner's knowledge updates, reviewed and versioned |
| `manifest.json` as the roster and dependency data | The pack's hook wiring between steps |

## 4. Where kiln conflicts with Prospero

Each of these needs a decision or a change. They are tracked in `DECISIONS.md`.

| Conflict | Why it matters | Direction |
|---|---|---|
| `game-factory` is itself an orchestrator with its own state ledger | Two sources of truth. Steps run inside it would not appear in the event log | Dissolve the chain into hooks. Do not wrap the chain runner as one tool. The hash ledger is replaced by the log's content-addressed payloads |
| Scripts are run directly by the model's host | Bypasses the action gateway | Every script becomes a registered tool with a declared class |
| Skills are discovered through Claude Code (`link.ps1` junctions into the user's skills folder) | Ties kiln to one model host, against HR-4 | Prospero's skill library loads them. `link.ps1` is not used by Prospero |
| Skill instructions were written for and tested with one model family | Other models may follow them less well | Measure with replay once a second model is bound. Do not assume parity |
| Mechanical steps need no judgement | Calling a model for them wastes tokens | See `DECISIONS.md` P-12: a role bound to a deterministic handler |
| Setup is Windows-shaped (PowerShell, junctions) | Portability of Prospero | Tool adapters must not assume an operating system. See Q-17 |
| The README says the scaffold is written for Godot 4.7 and that the pinned GUT needs it. The product owner says kiln runs mostly on Godot 4.6 | The engine skill and adapter must be pinned to one true version | Open. See Q-15 |

## 5. The skills, sorted

Role type is the Prospero role the kiln skill's judgement maps to. "Checks" lists the measurements the README describes, which become check criteria. Every `scripts/` folder becomes one or more tools. Engine column: N means engine-neutral, G means it depends on Godot.

| Kiln skill | Role type | Becomes: skill | Becomes: tools | Becomes: checks | Engine |
|---|---|---|---|---|---|
| game-designer | Doer (planning work) | Yes | Cross-checking scripts | Pillars, loop and room list consistent with each other and the level | N |
| level-designer | Doer | Yes | Room spec and solver scripts | Every gap against reach, every room solvable, district walkable | N |
| narrative-designer | Doer | Yes | String measuring and export | Every string fits its box | N, export G |
| systems-designer | Doer | Yes | Simulator, table checks | Targets judged, numbers match the engine | N, check G |
| character-designer | Doer | Yes | Pixel bake, sheet tools | Clip set complete | N |
| concept-artist | Doer | Yes | World sheet, blockout board, optional diffusion | Cut lists fit the level grid | N |
| environment-artist | Doer | Yes | Background and autotile bake | Pixel scale matches characters | N |
| prop-artist | Doer | Yes | Prop bake | Kit complete against the world sheet | N |
| sheet-artist | Doer | Yes | Hosted image model call, snap, cut, pack | Anchor and pieces measured on one grid | N |
| level-artist | Doer | Yes | Room dressing, in-engine shot | Shot measured against a budget | G |
| ui-artist | Doer | Yes | Theme and palette tools, lint | No typed colours, screens measured in tiles | N, lint G |
| vfx-artist | Doer | Yes | Effect bake | Clip tables valid | N |
| sound-designer | Doer | Yes | Synth, mastering | Loudness per class, true-peak ceiling | N |
| composer | Doer | Yes | Stem render, mastering | Integrated loudness, seams verified | N |
| enemy-designer | Doer | Yes | State machine tools | Every attack answerable in frames | N, adapter G |
| godot-integrator | Doer | Yes | Resource writers | Resources load in the engine | G |
| art-director | Checker | Yes | Measuring and board tools | Asset against the bible as numbers | N |
| game-feel | Checker | Yes | Headless measuring fixtures | Windows in frames, reach in tiles, against targets | G |
| autoplayer | Checker | Yes | Headless bot | Exits, deaths, stuck points per room, diff against last run | G |
| producer | Planner support | Yes | Acceptance check runner, status | Milestone acceptance checks | N |
| shipper | Doer | Yes | Gates, tag, export, trailer, page, zip | Pack read back to prove contents | G |
| game-factory | Replaced | Brief and steering text only | None kept | None | N |
| studio-core | Not a role | No | Shared Python library the art tools import | Its own proving script | N |

Other parts of the repository:

| Part | Becomes |
|---|---|
| `manifest.json` | Source for the pack's hook wiring and capability descriptor |
| `tools/new_project.py` and `tools/project_template/` | A tool: scaffold a project workspace. The template stays as data |
| `tools/new_skill.py` | Stays in kiln as an authoring aid. Not part of the pack |
| `link.ps1` | Not used by Prospero |
| `bible/` templates | Project data. Lives in the project workspace |
| Each skill's `templates/` | Travel with the Prospero skill as reference material |
| Each skill's `reference/` | Travel with the Prospero skill. New entries arrive as reviewed knowledge updates |

## 6. Irreversibility of kiln's actions (first pass)

To be confirmed tool by tool. The class is declared by the adapter.

| Action | Class | Note |
|---|---|---|
| Read project files, run measurements | 0 | |
| Write or bake files inside a versioned project workspace | 1 | Requires every write to be committed |
| Run the engine headless, run the test suite, run the bot | 0 or 1 | 1 if it writes into the workspace |
| Scaffold a new project | 1 | New folder, removable |
| Download a pinned dependency (the test runner) | 1 | Network access. Digest checked |
| Call a hosted image model | 2 | Spends money, cannot be unspent |
| Local diffusion on a GPU | 1 | Costs time and power only |
| Create a release tag, export a build, make a zip | 1 | Local and removable |
| Publish a page or upload a build anywhere | 3 | Leaves the system. Always escalates |

## 7. A project is not a pack

Kiln separates the skills from the game being made. Prospero needs the same separation: a **project** is a versioned workspace holding the pitch, the bible, the contract files and the game. A goal names the project it applies to. The pack is the same for every project. This is recorded as `DECISIONS.md` P-14.

## 8. More engines and tools

The product owner plans to add Unreal, Unity and Blender.

- **What is already engine-neutral:** most design, art and audio work, marked N above.
- **What is tied to Godot:** project scaffolding, integration, in-engine shots, feel measurement, the bot, export, and the skeleton game code.
- **Blender is not an engine.** It is a content tool, so it arrives as a tool adapter and skills, alongside the existing art tools.
- **Kiln's contract files describe 2D games.** Unreal and Unity support will test whether those contracts are engine-neutral or Godot-shaped. Expect some of them to change.
- **Do not build an engine abstraction now.** Keep the Godot-specific parts behind a clear seam (their own adapters and their own version-pinned skills) and design the shared contract when the second engine is actually added. This is the same rule as the second pack: generality is tested by the second case, not guessed from the first.

## 9. Suggested migration order within milestone 5

Twenty-three skills is too many to move at once. Migrate one thin chain end to end first, then widen.

1. Project scaffold tool, the engine adapter (headless run and tests), and the workspace with commits.
2. One design step, one build step and one check: for example game-designer, level-designer, godot-integrator, autoplayer. This proves hand-offs as events, tools through the gateway, and a measured check.
3. The human gate, as an escalation.
4. One art skill and the art-director as its checker, to prove a doer and checker pair on different models.
5. The sheet-artist, to prove a class 2 action under a spend budget.
6. The remaining skills, in the order `manifest.json` gives.
7. The shipper last, because it holds the only actions that can leave the system.

## 10. Questions this draft could not answer

- Which skills call a model, and which are purely scripted?
- Does any script call a model or a network service on its own?
- How does a steering note from the QA session find the file that owns the change?
- How large are the hand-off files, and are any binary?
- Is `manifest.json` complete enough to generate the hook wiring, or does `game-factory` hold ordering knowledge that is not in it?
