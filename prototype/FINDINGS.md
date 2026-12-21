# Prototype findings: can headless Vibe 3.2.7 be a restricted, stateless model adapter?

## Question

Can one bounded headless Mistral Vibe 3.2.7 call map `AdapterCall`/`AdapterReply` while preserving the role's prompt, keeping user configuration and tools out, avoiding saved sessions, and enforcing the approved token and price bounds?

## What was tried

- `prototype/vibe_spike.py` drives the installed `vibe` 3.2.7 executable with an isolated `VIBE_HOME`, home/profile directories, environment, and empty external working directory. It plants configuration, instruction, hook, skill, plugin, and MCP canaries; disables MCP, connectors, subagents, background processes, telemetry, updates, experiments, and auto-approval; and supplies a nonexistent enabled-tool/skill name plus `disabled_tools = ["*"]`.
- Revised dummy-key runs exit 1 with `outcome=config_error`, `error.code=invalid_api_key`, zero usage and cost, `repository_root=null`, and `checkout_root=null`. An earlier in-repo run discovered the parent repository; the external empty workdir removed that leak. No canary marker, canary change, work file, or credential occurrence was found in the revised runs.
- One user-approved real call used `mistral-large-4-0`, thinking off, one turn, `--max-price 0.05`, `--max-tokens 2000`, and a 120-second limit. Its final answer parsed against the test schema. **No further real call was made.**
- A final dummy-key run added `include_commit_signature = false` and verified that Vibe's checkpoint system text then contained only the supplied custom prompt.
- The export, stdout, journal, session metadata, context breakdown, and installed Vibe source were inspected. A loopback wire-capture harness was written but the tool-approval request timed out; it never ran, made no request, and was removed.

Raw evidence is under the ignored `prototype/.run/` directory. It is not committed because it contains local paths and session metadata.

## Result

### Output mapping works, but prompt and schema control are limited

- The real call exited 0 with `outcome=finished`, `stop_reason=null`, and `steps=1`.
- Stdout is a JSON entry array containing user, reasoning, and assistant entries. The final committed assistant entry's text content was exactly `{"answer":"42","source":"computed"}` and validated against a schema with `additionalProperties:false`.
- `output/export.json` carries outcome, error, usage, cost, steps, effective config, limits, and exit code. `output/session/meta.json` carries `config.model_name`. The journal completion records `finish_reason="stop"`, `cache_write_tokens=0`, and `reasoning_tokens=9`.
- The first real run's checkpoint system text was the supplied prompt plus Vibe's commit-signature instructions (511 characters). Setting `include_commit_signature = false` removed that suffix in the final dummy-key run.
- This still does **not** make the actual provider prompt exact: the real model input contained 8,005 system characters, not 511. Installed `_runtime.py` composes stock guidance and core capability sections after the supplied base prompt.
- No native JSON-schema enforcement was demonstrated. The schema was carried in the user prompt; the kernel must remain the final validator. Root `anyOf`, malformed output, and schema mismatch remain stand-in/test cases, not proven real-model behavior.

### Restricted isolation fails at the actual model-input boundary

The revised runs found no canary markers or changes, no work files, no credential occurrences, and null repository/checkout roots. The export showed no configured tools, MCP servers, or connectors; the checkpoint listed no agent types, skills, or tool groups. Only Vibe's built-in `vibe` and `vibe-cli` plugins and its built-in `agents_md` hook remained.

Those signals are not sufficient to prove tool absence. The real run's `output/session/context-breakdown.json` records the assembled **actual model input**:

```json
{"system": 8005, "tools": 11573, "skills": 0, "conversation": 269}
```

`_context_breakdown.py` defines these as character counts from the assembled system prompt, messages, and tool catalog. Thus the call sent 11,573 characters of tool definitions and about 7,494 more system characters than the 511-character checkpoint base. No tool call occurred and the canaries stayed untouched, but the claim “tools are disabled or absent” is false at the provider boundary.

Installed `_runtime.py` explains why: its headless core config hardcodes `prompts.guidance="stock"`, `model_wait=RustEnabledModelWait()`, enabled programmatic settings, `file_system=FILE_SYSTEM`, a command environment, and filesystem large-output handling. `--enabled-tools` and `--disabled-tools` filter the app server's own tool groups; they do not remove these core capabilities. Agent profiles can narrow tool permissions and filter tool names, but do not expose these core mode settings.

The exact wire-level tool names were not captured because the loopback check was denied. This remains an evidence gap, but the nonempty actual tool catalog and hardcoded core settings are already enough to fail the restricted-isolation requirement.

### The token bound was exceeded; the price bound held

The real export recorded `limits.max_tokens=2000` but `usage.total_tokens=5000`: an overshoot of 3,000 tokens (the result was 250% of the bound). Cost was `$0.00320824`, below the `$0.05` price bound.

The cost independently matches the export's prices and usage:

```text
(4,978 - 512) / 1,000,000 × $0.70
+ 512 / 1,000,000 × $0.07
+ 22 / 1,000,000 × $2.10
= $0.00320824
```

`SharedCompletionBudget` in `mistralai_vibe_local_harness/vibe/_completion_budget.py` checks admission **before** a completion using previously recorded usage, then adds measured usage **after** the call. The first call is therefore admitted at zero spend; provider retries run to completion, and already-admitted sibling calls can also overshoot. `--max-tokens` and `--max-price` are cumulative stop-before-the-next-call controls, not hard ceilings on the current call.

This was one approved real run, not a performance benchmark, so no run-to-run spread is claimed. The exact API input was 4,978 tokens. The 19,847 recorded input characters give 3.987 characters per input token; character shares were 40.33% system, 58.31% tools, 1.36% conversation, and 0% skills. Vibe applies those character ratios to exact API usage for its category estimate, so the category token split is approximate while total usage and cost are exact.

### Error mapping evidence

| Vibe evidence | Adapter mapping recommendation | Proof |
|---|---|---|
| `config_error`, `error.code=invalid_api_key`, exit 1 | `credential` | Observed with a dummy key |
| Other `usage_error`/`config_error` | `settings` | Export taxonomy; stand-in test needed |
| `infrastructure_failure`, `aborted`, `deadline` | `transport` | Export taxonomy; stand-in test needed |
| `refusal` | `refusal` | Export taxonomy; stand-in test needed |
| Provider `usage_limit` | `usage_limit`; never retry | Error-code taxonomy; stand-in test needed |
| Local `token_limit`/`price_limit` | Requires an explicit decision; these are not provider reset limits | Source inspection and observed overshoot |
| `length` | Preserve `max_tokens` as stop reason when final text exists; otherwise `bad_response` | Export taxonomy; stand-in test needed |
| Malformed stdout/export/final answer | `bad_response`; kernel still validates schema | Stand-in test needed |

## Recommendation

**No-go for a production restricted one-shot adapter on headless Vibe 3.2.7 under the current requirements.** Final-answer extraction is feasible, but the actual prompt is not exclusively the role's, core tools remain in the model input, and Vibe's token/price flags cannot enforce a hard spend ceiling.

Do not create the production crate yet. `#117` needs a product-owner decision among:

1. Keep the existing prompt, tool-authority, logging, and hard-budget requirements and choose a different provider implementation path. A direct Mistral API adapter would be a new integration decision, not silently the same feature.
2. Redesign those requirements for a full or strongly sandboxed Vibe agent, with every tool effect inside the kernel's authority and logging boundary.
3. Authorize a new spike of Vibe's embeddable/session API with all core capabilities disabled and loopback wire-level proof. The CLI spike did not establish that this is possible.

Any future real-model call needs fresh authorization and an outer hard enforcement mechanism; Vibe's flags alone are insufficient. `#118` should record the completed evidence and the failed token/isolation constraints. Production decomposition remains blocked until `#117` settles the path.

### Principles applied

- **Prove It Works:** the actual model-input context breakdown overturned the earlier proxy-based conclusion that the tool catalog was empty.
- **Explain the Number:** recorded the independent cost calculation, token overshoot, one-run limit, and character-versus-token evidence.
- **Redesign from First Principles:** stopped the production shape rather than bolting an adapter onto requirements Vibe violates.
- **Subtract Before You Add:** removed the unrun capture harness and added no production code.
- **Model the Domain:** separated effective config, checkpoint capabilities, actual model input, and local budgets from provider usage limits.
- **Sequence Verifiable Units:** commit the scratch findings before refine; do not start production units on a failed isolation requirement.
- **Never Block on the Human:** completed the offline investigation and documented the no-go; only the product-owner path decision remains.
