# Prototype findings: can Vibe's embeddable utility completion be a restricted one-shot adapter?

## Question

Can `execute_utility_completion` provide a restricted, stateless one-shot model call with the exact role messages, zero tools, explicit dedicated credentials, usable output/usage/error mapping, and a truthful outer budget design, proven entirely against stand-ins and a loopback provider?

## What was tried

- Called the installed Vibe 3.2.7 `mistralai_vibe_local_harness.vibe.execute_utility_completion` directly with explicit `RustMessage` values, `LocalRuntimeAdapterConfig`, `LocalModelRoute`, and a hardcoded dummy `ProviderCredentialSnapshot`. No CLI, agent session, saved session, plugin, skill, hook, MCP, connector, or subagent was involved.
- Used the real Mistral SDK and generic OpenAI-compatible provider adapters against a loopback SSE server. The request capture records only path and JSON body, never authorization headers. Redirects were disabled and the only configured provider URL was loopback.
- Used the `complete` injection point for a no-network stand-in. Ran success, authentication, HTTP status, usage limit, transport, malformed response, refusal, length, schema mismatch, and two-call budget cases against both backends.
- Removed ambient `MISTRAL_API_KEY` and proxy variables, used an empty command environment and disabled process authority, planted canary config/instructions/hooks/skills/plugins, hashed the canary tree, and installed an audit hook for Python socket/DNS connections, child processes, and canary-file access.
- Final matrix: **23 cases; all 20 required cases passed; all 11 generic-backend cases passed**. Three exploratory cases are reported separately: two retry-hazard demonstrations passed and the Mistral-SDK refusal comparison failed. Zero dummy-credential occurrences, canary changes, canary accesses, or child-process attempts were found. **No real credential or real-model call was used and no money was spent.**

Raw evidence is under ignored `prototype/embeddable/.run/`; `summary.json` there is the final full-matrix result.

## Result

### Wire mapping and output are feasible with the generic backend

The final generic success evidence is `success-generic-kbj0q_0l`. Its captured request to `/v1/chat/completions` contained exactly:

```json
{
  "model": "mistral-large-4-0",
  "messages": [
    {"role": "system", "content": "Return only JSON."},
    {"role": "user", "content": "Compute six times seven."},
    {"role": "assistant", "content": "I will compute it."},
    {"role": "user", "content": "Use answer 42 and source computed."}
  ],
  "temperature": 0.2,
  "max_tokens": 64,
  "stream": true,
  "stream_options": {"include_usage": true, "stream_tool_calls": true}
}
```

There is **no `tools` key and no tool definition**. `stream_tool_calls:true` is only a stream option. The generic backend preserved the four role messages exactly. The Mistral SDK backend also omitted tools but added `"prefix":false` to the assistant message.

The canned reply mapped as follows:

| Vibe `UtilityReply` | Adapter mapping |
|---|---|
| `text='{"answer":"42","source":"computed"}'` | `ModelResponse.text`; the test schema validated successfully. |
| `finish_reason="stop"` | Successful stop reason. `length` remained `length` in both backends. |
| `usage.input_tokens=20`, `output_tokens=5`, `total_tokens=25` | Corresponding `ModelResponse` usage fields; one utility call means `model_requests=1`. |
| `cached_input_tokens=4`, `cache_write_tokens=0`, `reasoning_tokens=1` | Cache-read/cache-write fields and provider evidence; reasoning tokens are additional evidence, not added to output tokens. |
| `finish_reason="content_filter"` | `AdapterError.kind="refusal"` with the generic backend. |
| Schema-mismatch reply `not-json` | Schema check failed; map to `bad_response` or leave final validation to the kernel. |

No native output-schema field appeared in the request. The kernel remains the final schema validator.

**Model identity is not returned by `UtilityReply`.** The raw SSE chunks contained `model="mistral-large-4-0"`, but the utility result discarded it. A production adapter must either capture the raw provider chunk or explicitly use the existing chat adapter's requested-model fallback; it must not claim that the requested alias is provider-reported identity.

### The Mistral SDK backend loses refusal detail; the generic backend preserves it

The exploratory Mistral-SDK refusal case (`refusal-pqtw0bb6`) returned `finish_reason="other"` for a provider `content_filter`. Installed `completion_profile/formats.py` has no Mistral `content_filter` entry, so the raw reason is lost before `UtilityReply` is returned.

The generic case (`refusal-generic-26_8op1y`) returned `finish_reason="content_filter"`. This is why the generic OpenAI-compatible backend is the candidate, not the Mistral SDK backend.

### Observed generic error mapping

| Loopback evidence | Proposed adapter kind |
|---|---|
| `UtilityCompletionError`, status 401, `rejection=http_unauthorized` | `credential` |
| Status 500 | `http_status` |
| Status 429 with `explanation="Weekly usage limit reached."` | `usage_limit`; do not retry. A plain rate-limit 429 needs distinct classification rather than treating every 429 as an account limit. |
| `cause_type=ConnectError`, status `None` | `transport` |
| `cause_type=EmptyProviderResponse` for malformed stream | `bad_response` |
| `finish_reason="content_filter"` | `refusal` |
| `finish_reason="length"` | Successful reply with `stop_reason="length"`; kernel still validates the text. |
| Final text invalid for the role schema | `bad_response` or kernel schema rejection |
| `cause_type=CompletionBudgetDenied`, message `Token limit` | Local budget semantics must be decided explicitly; this is not a provider usage-reset limit. |

### Budget numbers show what is and is not guaranteed

- `config.max_tokens=64` appeared as `max_tokens:64` on the wire. This is a **per-request output cap**.
- With `SharedCompletionBudget(max_total_tokens=10)`, the first call was admitted and returned 25 total tokens: 15 over the bound, or 250% of it. The second call failed with `Token limit` / `CompletionBudgetDenied`, and only one HTTP request was captured. Both backends behaved the same (`budget-generic-zgapeff5`).
- Therefore the utility API can stop a **subsequent** call and measure the **completed** call, but cannot guarantee a hard cumulative ceiling for the first call. Input usage is unknown before the response, and admitted retries run to completion. A hard guarantee needs a trusted provider-side limit or a conservative, trusted input estimate plus an output cap and controlled retries; otherwise the possible overshoot must be explicit.
- With a two-second retry budget, the final exploratory runs sent **3 requests** with the Mistral backend and **2** with the generic backend for the same weekly-limit 429. Earlier runs produced 2 and 3 respectively, so jitter makes the exact count unstable; the proven fact is **more than one request**. `_provider_failure.py` classifies 429 as retryable. Production must default `retry_max_elapsed_time_s=0` or classify limits outside Vibe's retry loop.

### Isolation evidence and its limit

- Across the final matrix: zero canary accesses, zero canary-tree changes, zero child-process attempts, and zero dummy-key occurrences after redaction checks.
- The audit hook was configured to fail closed on external Python socket/DNS destinations, child processes, and canary-file opens; no external-block event was recorded. A recorded loopback connection in the stand-in case was traced to Windows asyncio's internal `socketpair()` wakeup pipe and classified separately; it was not provider traffic.
- **Evidence limitation:** the native HTTP transports did not emit Python socket audit events even while making loopback HTTP requests. The audit hook is therefore defense in depth, not proof that every native transport was mediated. The no-external-provider-call conclusion rests on the explicit loopback-only `base_url`, disabled redirects, captured loopback request, and installed-source path from `execute_utility_completion` to one provider adapter using that URL. A production verification skill should retain loopback proof and add OS-level egress containment if a stronger guarantee is required.

## Recommendation

**Conditional go to `refine`: use `execute_utility_completion` with `backend="generic"` and `api_style="openai"` for the production candidate.** Do not use the headless CLI, the Mistral SDK backend's lossy refusal mapping, or a full session/agent API.

`#117` and `#120` should record:

1. **Settled by this spike:** exact role messages and zero tools are feasible on the wire; the call is stateless; generic output/usage/finish/error mapping is viable; stand-in and loopback verification work without spending.
2. **Production default to refine:** a separate adapter-process boundary with a pinned Vibe harness dependency and a small embeddable helper rather than the CLI. Exact Rust/Python process shape and credential delivery remain for the production brief. Use explicit `ProviderCredentialSnapshot`, empty command environment, disabled process authority, disabled redirects, and zero retry budget by default.
3. **Still blocking any real-model call:** the outer hard-budget design and model-identity mapping. No real-model verification is authorized by this spike.
4. **Verification plan:** stand-in tests for every mapping plus real generic-adapter loopback contract tests for wire shape, SSE usage, errors, refusal, and budget denial. Keep the native-transport audit limitation explicit.

### Principles applied

- **Prove It Works:** captured the actual provider request and reply instead of trusting configuration proxies; traced the stand-in socket to asyncio before changing its classification.
- **Explain the Number:** reported the 25-versus-10 overshoot, per-request cap, unstable retry counts with jitter, and the exact final matrix counts.
- **Subtract Before You Add:** used the one-completion API and removed the need for a CLI, full session, agent loop, or tool framework.
- **Model the Domain:** separated per-request output caps, cumulative admission budgets, provider usage limits, and local budget-denial errors.
- **Redesign from First Principles:** selected the generic backend from observed contract requirements rather than bolting refusal handling onto the lossy SDK result.
- **Sequence Verifiable Units:** proved one loopback success, refactored, then expanded the matrix and reran all cases after the final edit.
- **Never Block on the Human:** completed the no-spend investigation and isolated the two decisions only a product owner can settle: hard-budget semantics and production shape.
