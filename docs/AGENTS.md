# Instructions for the coding agent

You are building **By Your Leave**: a domain-independent runtime in which groups of LLM agents complete tasks under an auditable, human-governed control loop.

## Read first, in this order

1. `REQUIREMENTS.md`: what the system must do. Every requirement has an ID.
2. `ARCHITECTURE.md`: how it is put together. Start with sections 1, 2 and 4. The glossary is at the end.
3. `ROADMAP.md`: the eight milestones and their exit criteria.
4. `DECISIONS.md`: what is settled, what is only proposed, and what is open.

## How to work

- **One milestone at a time, in order.** Find the current milestone in `ROADMAP.md`. Build only what it lists. Do not start the next until every exit criterion passes.
- **Turn the exit criteria into tests first.** Each criterion becomes at least one automated test. Then build until they pass.
- **Trace everything to a requirement.** Each change should name the requirement IDs it implements. If you are writing something no requirement asks for, stop and ask.
- **Build the smallest thing that meets the criteria.** No features for later milestones, no speculative generality. The second pack (M6) is where generality gets tested.
- **Keep the documents true.** If the build shows that a document is wrong, say so and propose the change. Do not let code and documents drift apart silently.
- **Record decisions.** Any choice not already in `DECISIONS.md` (a library, a storage detail, a naming convention) goes in its build log with the reason.

## Invariants

These hold in every milestone from the one in which they first apply. A change that breaks one is wrong, however convenient. Each has a test, and the test must stay.

1. **The log is append-only.** No update, no delete, no rewrite, including in migrations and tests of the real store.
2. **Only the kernel writes the log.** Agent processes have no route to it.
3. **Roles return proposals.** Nothing a role outputs has any effect until the kernel has validated and logged it.
4. **Roles are stateless.** No memory between invocations except what the kernel assembles from the log and the skill library.
5. **Every model call goes through the model gateway and is logged in full.**
6. **Every effect on the outside world, and every read from it, goes through the action gateway.**
7. **The irreversibility class comes from the tool declaration and the arguments.** Never from the agent. Undeclared means class 3.
8. **Policy decisions are deterministic code.** No model call inside the policy engine.
9. **Only a human changes policy,** and every change is logged.
10. **Observations are untrusted.** Content from the environment is data and never gains the authority of an instruction.
11. **Nothing polls.** Components run on events. Time arrives as timer events from the clock.
12. **The kernel knows no domain.** No kernel code may name a pack, a tool or a domain concept. If a pack seems to need that, the abstraction is wrong: stop and raise it.
13. **Credentials stay in tool adapters.** They never appear in a prompt, a log payload, or anything an agent can read.

## Stop and ask the product owner when

- A requirement is ambiguous, or two requirements conflict.
- A milestone needs something marked **Proposed** or **Open** in `DECISIONS.md` that has not been confirmed.
- An exit criterion cannot be met without breaking an invariant.
- The second pack forces a change to the kernel. Describe the change and why before making it.
- You want to add a dependency that the kernel would rely on.
- You find a way an agent process could reach the log, the policy store, or a credential.

Asking is cheaper than rebuilding. The event envelope and the process boundaries in particular are expensive to change once work depends on them.

## Do not

- Do not let a prompt carry a guarantee the system should enforce. "The agent is told not to write to the database" is not isolation.
- Do not use a model where code will do: routing, classification, validation and policy are code.
- Do not give a role a tool directly, even temporarily, even in a test fixture that could be mistaken for the real path.
- Do not add a scheduler or a loop that wakes components to check for work.
- Do not put tool implementations inside a pack, or tool grants inside a skill.
- Do not let one pack reference another.
- Do not mark a milestone complete with a failing or skipped test.

## Definition of done for a milestone

- Every exit criterion in `ROADMAP.md` has a passing automated test.
- Every invariant that applies so far still has its passing test.
- The requirement IDs listed for the milestone are each covered by a test, and the mapping is written down.
- `DECISIONS.md` has an entry for each choice made.
- The documents match what was built.
- A short written summary states what was built, what was deferred, and any risk found.

## Testing notes

- Use recorded or stubbed model responses for most tests so that they are fast, free and repeatable. Keep a small set of tests that call real models, run on request.
- Test isolation from the inside: run the attempt to reach the log **from an agent process** and assert that it fails.
- Test crash recovery by killing the kernel at each step of a task.
- Tests that need an environment use the simulator mode once it exists (M5), and a throwaway workspace before that.
- **The tool sandbox's tests need Docker with Linux containers** (D-44). They are marked `#[ignore]` and run on request:

  ```
  cargo test -p by-your-leave --test k1_sandboxed_tools -- --include-ignored
  ```

  Run them before you change `container.rs`, `gateway.rs` or the sandbox. CI cannot run them.

- **The Vibe adapter's real-harness loopback tests are on-request** (#123 and #124, parts 5 and 6 of #117). They are marked `#[ignore]` and need the pinned interpreter that a binding's `settings.python` names, created once per machine by the documented setup step — the exact commands are named in the header of `crates/by-your-leave/tests/issue123_vibe_loopback.rs` (a venv at `%LOCALAPPDATA%\byleave\vibe-pin` from the lock `crates/by-your-leave-model-vibe/python/requirements.lock`, with the shim-replacement copy). Run them with:

  ```
  cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored
  cargo test -p by-your-leave --test issue124_vibe_kernel -- --ignored
  ```

  Loopback `127.0.0.1` only, with the dummy credential; no real key, no external host, no spend. CI never installs the pin and never runs these tests.

- **The concurrent code has TLA+ models** (B-111). `models/models.toml` lists which files each model covers. Before changing one of them, change the model with it, then run `python tools/check-models.py` (Java 11+ and Python 3.11+; `--translate` after editing a model's PlusCal). Every config must give the result `models.toml` expects. A mutant config that stops failing means the model can no longer find that bug: fix the model, never the expectation. A new model or config goes into `models.toml` in the same change.
- **CI on Windows is opt-in** (B-76). Pull requests run only the Linux jobs (format, clippy, tests). Windows minutes cost twice as much, and the Windows job (the sandbox and the integration tests) repeats what you run locally, so:
  - before every push, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` on Windows, and the tool sandbox's tests when you touched what they cover;
  - on any pull request the private distribution will build, which is most of them, and on every release's, add the `windows-ci` label (`gh pr edit <n> --add-label windows-ci`) and merge only when that job passes too (D-85);
  - to run it on any branch by hand: `gh workflow run CI --ref <branch>`.
- **Not every merge is tagged** (D-85). A pull request merges to `main` untagged, and the private distribution builds from that commit. A tag comes only for a release the product owner says is worth publishing, and for a security fix. A security fix is cut from the last tag, on a branch of its own with the next patch number, and the same fix also merges into `main`. Between tags, the workspace's version is the next release's.
- **A `v*` tag publishes to crates.io** (D-75), once the product owner approves the run. Before pushing one, check that the `crates-io` environment still asks for that approval: `gh api repos/{owner}/{repo}/environments/crates-io` lists a `required_reviewers` rule. An environment GitHub creates by itself has none, and the job would publish unasked.
- **A crate that is not on crates.io yet is published by hand, before the tag** (B-107, B-126). The publish job signs in with Trusted Publishing, and crates.io refuses it for a new crate ("Trusted Publishing tokens do not support creating new crates"): the job stops there, after publishing the crates before it in dependency order. So when a release adds a crate, the product owner, before the tag is pushed, publishes that one crate from `main` (`cargo publish -p <crate>`, with a token of theirs that may publish new crates) and adds its trusted publisher on crates.io: this repository, workflow `publish.yml`, environment `crates-io`. The job then skips it as published already. If a tag was pushed first, do the same, then rerun the failed job (`gh run rerun <run> --failed`).

## Known issues

- **Intermittent sandbox start failures in full test runs: issue #6.** A full `cargo test --workspace` sometimes fails one or two M2 to M4 tests with `CreateProcessW in AppContainer: The system cannot find the file specified`. It predates M5 and is not caused by the change you are making. Rerun the suite; if it then passes, carry on. Do not try to fix it outside issue #6, and do not add retries, waits or workarounds for it in the kernel or the tests. If you learn something new about it, add it to the issue.
