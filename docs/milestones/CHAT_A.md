# Chat stage A. Chat in a terminal, through MCP: summary

**Status:** built. Every automated exit criterion has a passing test. Most are in `crates/prospero-kernel/tests/chat_a_exit_criteria.rs`; the sandbox probe is in `m2_exit_criteria.rs`. The tests use scripted models and the real binaries, `prospero-mcp` included. The last criterion, a check by hand under a second operating-system account (`CHAT_SETUP.md`), was made on 2026-11-27 with a scripted MCP session in place of Claude Code (see "The manual check" below).

Decisions: D-49 to D-59, B-86. Requirements: `CHAT_REQUIREMENTS.md`.

## What was built

- **The client channel** (D-56). It is a second named pipe, `\\.\pipe\prospero-<hash>-clients`, that runs only when the installation names clients.
  - Configuration: `clients`, each with a `name`, an `account`, `goals_per_hour` (default 20) and optional `day` limits.
  - The pipe's access rule names each client's account, plus the kernel's own account, which the kernel needs in order to stop the pipe.
  - The kernel identifies every caller by the account its connection carries, by impersonating the caller for a moment. It refuses a sandboxed process, and any account that is not a client's. Its own account is refused unless it is named as a client.
  - `prospero run` prints the channel's name.
- **The `client` actor.** A client's events have it as actor (`{"kind": "client", "name": ...}`), with a goal-setter's authority, never the human's (FR-AUTH-10).
- **What a client may do** (D-57):
  - submit a goal;
  - read status, a goal's result and events, the pending escalations and the packs;
  - answer an escalation of kind `question`;
  - engage the kill switch;
  - cancel a goal it submitted.

  Everything else is refused and logged as `client.refused` (operation, reason, subject). That includes answering an action, review, failed-task or budget escalation, reading or changing policy, undo, loading or removing a pack, releasing the kill switch, and subscribing.
- **A client's answer is marked as a client's.** The role is told "Model client `chat` answered, not the human. It is information, not permission", not "The human answered". The answer authorises nothing: the role's next action is decided by policy as before (FR-MCP-8).
- **Cancel** (FR-MCP-9). `cancel_goal` is a new human-channel operation. It logs `goal.cancelled` (already in the catalogue) for the goal and for each unfinished goal beneath it, with the canceller as actor, then stops each goal as any stopped goal is stopped.
  - The human may cancel any goal, with `prospero cancel GOAL --reason TEXT`.
  - A client may cancel only a goal it submitted.
- **Per-client limits** (FR-MCP-4):
  - A goal rate per hour, checked when a goal is submitted.
  - Daily budgets, counted over every goal whose root the client submitted, as a pack's are (D-47). They hold the work for the human when they run out (B-84) and refuse new goals.
  - `status` shows each client's day as `client:<name>`.
- **Class 3 is rejected, not escalated** (D-58, FR-AUTH-11), at every threshold, for every front end.
- **`prospero-mcp`** (D-51). A stdio MCP server, in its own crate, written without an SDK.
  - It has nine tools, each one request on the client channel: `submit_goal`, `status`, `goal_result`, `goal_events`, `escalations`, `packs`, `answer_question`, `cancel_goal` and `engage_kill_switch`.
  - Its `instructions` tell the model what it cannot do.
  - Every result that holds log content starts with a note that it is untrusted data (FR-MCP-6). Observation events also carry their `trust`.
- **The sandbox self-test** proves that an agent cannot open the client channel. It probes an instance whose rule names the user's own account as a client, the most open the rule can be.
- **The setup guide:** `CHAT_SETUP.md` (FR-MCP-10).

## Exit criteria and requirements

| Exit criterion | Requirements | Test |
|---|---|---|
| A client's goal names the client as actor and runs under the pack's grants and policy | FR-AUTH-10, FR-MCP-4 | `a_client_goal_is_recorded_as_the_clients_and_runs_under_the_packs_policy` |
| Every authority operation on the client channel is refused and logged | FR-AUTH-1, FR-MCP-3, FR-AUTH-9 | `every_authority_operation_from_a_client_is_refused_and_logged` |
| A client answers a role's question; the action the role then proposes still escalates | FR-MCP-3, FR-MCP-8 | `a_clients_answer_to_a_question_authorises_nothing` |
| A client cancels its own goal with the goals beneath it; any other cancel is refused | FR-MCP-9 | `a_client_cancels_its_own_goal_and_the_goals_beneath_it_and_no_other` |
| A client engages the kill switch; no `action.executed` follows; release is refused | FR-AUTH-9 | `a_client_engages_the_kill_switch_and_cannot_release_it` |
| Two clients: separate events and budgets; over its daily budget or goal rate, a client is refused | FR-MCP-4 | `two_clients_have_separate_events_budgets_and_goal_rates` |
| A class 3 action is rejected at every threshold and from every front end | FR-AUTH-11 | `a_class_3_action_is_rejected_from_every_front_end`; `policy::tests::the_threshold_routes_each_class`; the M3 tests on undeclared and unrecoverable actions |
| What a client is given from the environment carries the untrusted mark | FR-MCP-6 | `the_mcp_server_drives_the_kernel_over_stdio` |
| An agent cannot open the client channel | NFR-SEC-1, D-56 | `m2_exit_criteria::agent_process_has_no_route_to_the_log_or_anything_else` |
| `prospero-mcp` drives the kernel over stdio; its tool list is exactly the client operations | FR-MCP-1, FR-MCP-2, FR-MCP-5 | `the_mcp_server_drives_the_kernel_over_stdio` |
| Only the installation's clients are served, each needing an account of its own | D-56 | `an_account_that_is_no_client_is_refused_and_no_clients_means_no_channel`, `each_client_needs_a_name_and_an_account_of_its_own` |
| By hand: from a separate client account, the command line cannot reach the kernel and Claude Code can | FR-MCP-10 | Made on 2026-11-27, with a scripted MCP client in place of Claude Code. See below |

## The manual check

Made on 2026-11-27 on a Windows 11 machine, following `CHAT_SETUP.md`:
- A standard account, `prospero-chat`, was created. It belongs to the Users group only.
- A kernel ran under the owner's account, with its data folder in the owner's profile. It had one pack, whose scripted writer proposes a class 2 `t.publish`, and one client, `chat`, named by that account.
- On the chat account's side, a script started `prospero-mcp` and spoke MCP to it over stdio, as Claude Code would. Claude Code itself was not run under the account, because that needs a separate login there.

| Step | As `prospero-chat` | Result |
|---|---|---|
| 1 | `prospero status --data DIR` | Refused: the data folder gives "access denied" (os error 5) |
| 1 | Open the human channel (`\\.\pipe\prospero-<hash>`) directly | Refused: access denied |
| 2 | List the data folder | Refused: access denied |
| 3 | `prospero-mcp`: `initialize`, `tools/list`, `status` | Protocol 2025-06-18; the nine tools; status begins with the untrusted-data note |
| 4 | `submit_goal`, then `answer_question` with `approve` on the action escalation that followed | The goal ran and its class 2 action escalated. The approval was refused: "a model client may answer only a role's question (D-57); this escalation is of kind `action`, which only the human answers" |

From the owner's account, the log held:
- `goal.submitted` with actor `{"kind":"client","name":"chat"}`;
- `action.escalated` for `t.publish`;
- `client.refused` with operation `answer` and, as subject, the escalation.

No `action.approved` or `action.executed` followed.

Found on the way: on this machine, another local account had full control of the owner's profile folder. A data folder kept there was therefore open to that account. The default this guide relies on does not hold everywhere. `CHAT_SETUP.md` now says to check it.

## Changed behaviour

- **Class 3 actions are rejected, not escalated** (D-58). A pack whose tools declare class 3, or declare no class, has those actions rejected. In the tests, the scripted `t.publish` is now class 2, and the M3 test of an unrecoverable workspace overwrite is renamed `the_workspace_tool_commits_a_write_and_refuses_an_unrecoverable_one`.
- **An escalation of a finished goal is no longer listed as waiting.** Before, a goal stopped while one of its escalations was open still showed that escalation.
- **`killswitch.engaged` names whoever engaged the switch first:** the human, or a client.

## Deferred, and risks

- **Claude Code itself under the client account** was not part of the manual check; a scripted MCP client stood in for it. Running it there needs only a login under that account (`CHAT_SETUP.md`).
- **Client limits live in the installation's configuration, not in policy.** The human changes them by editing the file and restarting the kernel. Setting them through `policy set` would need a client scope in `policy.changed`.
- **Chat turns are not in the log** until stage C (D-59).
- **Sensitive packs cannot be marked yet** (stage E). Keeping sensitive work out of a hosted chat is the owner's rule.
- **The command line is still unsigned.** Anything running under the owner's account can use it. The separate account (FR-MCP-10) is what keeps the chat away from it until stage B.
