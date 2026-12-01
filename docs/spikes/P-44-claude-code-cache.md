# Spike P-44: does headless Claude Code read a role's history from the cache?

**Date:** 2026-12-01. **Question:** the Claude Code adapter starts `claude -p` once for each call and gives it the whole input as one text. Measured on the private distribution, the cache then served the system prompt alone, and the whole history was written to it again on every call. Can the adapter send the input so that the history is read from the cache, and what does it cost to find out? The answer led to D-87.

**Set-up.**
- Claude Code 2.1.333 on Windows 11, signed in with the product owner's account. Model: Claude Haiku 5.5, whose minimum cacheable length is 512 tokens, as for Opus 5.5 and Sonnet 5.5. Every part of the input below is well over it.
- The script is `P-44-claude-code-cache.py`, beside this record. Each call is a fresh process with no session (invariant 4):
  `claude -p --input-format stream-json --output-format stream-json --verbose --tools "" --strict-mcp-config --disable-slash-commands --no-session-persistence --model claude-haiku-5-5 --system-prompt-file <file> --json-schema <schema>`.
- The input plays one line of work as the agent lays it out (B-73): a steady part (a goal and a skill, about 10,000 tokens), then a history that grows by one step of about 1,820 tokens on each call, then a short tail that changes on every call. Call *n* carries *n* − 1 steps.
- Three ways of sending it, six calls each:
  - **one text:** the whole input as one text, as the adapter sends it today;
  - **blocks:** one text block for each part, split at the agent's breaks;
  - **marked:** as blocks, with `cache_control: {"type": "ephemeral", "ttl": "1h"}` on the last block before the tail, where the Anthropic adapter puts its breakpoint (B-73).
- Each run's input starts with a tag of its own, so that no run reads another's cache. The first runs had no tag; see "The first runs" below.
- Read from Claude Code's streamed output: each model request's usage (one per message identifier), and the final result's usage, `num_turns` and cost.

## Results

Tokens per call, from the final result. *Read* is read from the cache, *written* is written to it (all with the one-hour lifetime); fresh input was 2 tokens on every call.

**One text** (the adapter today):

| Call | Read | Written | Output | Cost (USD) |
|---|---|---|---|---|
| 1 | 13,638 | 0 | 54 | 0.00016 |
| 2 | 3,275 | 12,183 | 513 | 0.00273 |
| 3 | 3,275 | 14,003 | 236 | 0.00295 |
| 4 | 3,275 | 15,823 | 362 | 0.00338 |
| 5 | 3,275 | 17,643 | 661 | 0.00389 |
| 6 | 3,275 | 19,463 | 384 | 0.00412 |

Call 1 read what a single test call with the same input had written a minute before. From call 2, each call read the system prompt alone, 3,275 tokens, and wrote the whole input again.

**Blocks, no marker of ours** (tagged run):

| Call | Read | Written | Output | Cost (USD) |
|---|---|---|---|---|
| 1 | 3,275 | 10,373 | 54 | 0.00213 |
| 2 | 3,275 | 12,193 | 576 | 0.00276 |
| 3 | 3,275 | 14,013 | 340 | 0.00301 |
| 4 | 3,275 | 15,833 | 313 | 0.00336 |
| 5 | 3,275 | 17,653 | 689 | 0.00391 |
| 6 | 3,275 | 19,473 | 281 | 0.00407 |

The same as one text. Claude Code's only marker in the message is on its last block, so each call's cache entry ends at a tail the next call does not share.

**Marked** (tagged run):

| Call | Read | Written | Output | Cost (USD) |
|---|---|---|---|---|
| 1 | 3,275 | 10,372 | 225 | 0.00222 |
| 2 | 13,082 | 2,385 | 516 | 0.00087 |
| 3 | 14,902 | 2,385 | 306 | 0.00078 |
| 4 | 16,722 | 2,385 | 369 | 0.00083 |
| 5 | 18,542 | 2,385 | 704 | 0.00101 |
| 6 | 20,362 | 2,385 | 372 | 0.00087 |

From call 2, the whole history was read from the cache, and each call wrote only the new step and the tail. By call 6 a call cost about a quarter of the one-text call, and the gap grows with the history.

## Limits found

- **The marker must have the one-hour lifetime.** Claude Code marks the last block with a one-hour lifetime, and the API refuses a one-hour marker after a five-minute one. A marker with no `ttl` defaults to five minutes, and every call of the first marked run was refused: Claude Code exited 1, its result had `is_error: true` (with `subtype: "success"`) and cost 0, and its message read `API Error: 400 messages.1.content.0.cache_control.ttl: a ttl='1h' cache_control block must not come after a ttl='5m' cache_control block…`. A refused call spent no tokens.
- **Three markers of the four the API allows,** so the adapter can place one more at most. The count is inferred, since the request Claude Code sends cannot be seen: the steady read of 3,275 tokens implies a marker at the end of the system prompt, and the one-hour writes and the refusal's wording imply the one on the last block. With ours, every call succeeded.
- **Where Claude Code puts its markers, and with what lifetime, is not documented** and can change with any version. Hence the fallback in D-87 (2).

## Counting model requests

Claude Code's `num_turns` was 2 on every call, though each call made exactly one model request: one message identifier in the streamed output, and one entry in the final result's `usage.iterations`. So `num_turns` does not count model requests. Message identifiers, or `usage.iterations` where it is filled, do; D-87 (3) reports that count.

**Before the spike,** the private distribution had measured the adapter over two trials, one on Opus 5.5 and one on Sonnet 5.5.
- Over the first 41 calls on Opus (1.45M input tokens), the tokens read from the cache were about 4,490 per call and did not grow: the system prompt alone. The history was written to the cache on every call and never read.
- The Sonnet trial read 56% of its input from the cache against 25% on Opus, but that was reuse inside a call, not between calls. A call reported as 2 turns read the system prompt alone in 41 of 42 cases across both trials; every call of 3 turns or more read far more.
- Sonnet took 3 to 9 turns per call, with no tools given, where Opus almost always took 2.

**The recount.** Those trials' stored results (70 calls on Opus, 73 on Sonnet) cannot give an exact count of model requests: `usage.iterations` was empty in that version of Claude Code. Their cache figures bound it. For each call, the cache read beyond the system prompt was divided by what the call itself wrote:
- for calls reported as 2 turns, the median is 0.01 on Opus and 0.02 on Sonnet: the call read nothing it had written, which fits one request (66 of 70 calls on Opus, 5 of 73 on Sonnet);
- for calls of 3 to 7 turns, it is 1.05 to 1.15 on Opus and 1.18 to 1.41 on Sonnet: about one re-read of what the call wrote, which fits a second request, not one per turn (4 of 70 calls on Opus, 68 of 73 on Sonnet). The two 9-turn calls give 2.06, which fits a third.

This reading assumes, and the spike could not check, that the result's usage adds up across a call's requests and that each further request reads the prefix once: every call in the spike made one request. So Sonnet very likely made a second request inside most calls, each sending the whole input again, and none of it reached the log as the kernel's own retries would (FR-ROLE-4, invariant 5). A likely cause, not verified: Claude Code checks the reply against the schema itself (B-74) and asks again when it fails. On Haiku 5.5, with the same `--json-schema`, every call made one request, so a second request is not inherent to the schema. The count D-87 (3) logs will show it in ordinary work.

## The first runs

- The first blocks run had no tag and came straight after the one-text run, which had just written the same text. It read the whole input from the cache and wrote nothing (13,638 rising to 22,738 read). So content sent as blocks matched entries written by the same content as one text. The run says nothing about blocks on their own, and the tagged run above replaces it.
- The first marked run had a marker with no `ttl` and was refused on every call (above).

## Cost

About 450k input tokens in all and about 0.045 USD at the API's prices, within what the product owner approved (330k, then 220k more for the clean rerun). How a subscription's limits count a cache write against a read is not known, and the product owner cannot see it either. That decides how much the saving is worth on a subscription.

## After the build

D-87 was built on 2026-12-01. The same day, the private distribution ran a trial on it: Sonnet 5.5 at medium effort, 9 calls over three goals, each goal one thread. No call had its marker refused, and the provider's usage matched the adapter's figures exactly. Every call had 2 tokens of fresh input.

| Goal | Call | Input | Read | Written |
|---|---|---|---|---|
| A review | 1 | 4,920 | 4,918 | 0 |
| | 2 | 10,457 | 10,455 | 0 |
| | 3 | 19,632 | 10,018 | 9,612 |
| | 4 | 21,772 | 19,190 | 2,580 |
| A correction | 1 | 5,607 | 5,605 | 0 |
| | 2 | 11,250 | 11,248 | 0 |
| | 3 | 12,320 | 10,811 | 1,507 |
| An overdue task | 1 | 5,567 | 5,565 | 0 |
| | 2 | 11,230 | 11,228 | 0 |

- **What it shows:** in the later calls of the review and the correction, each call read about the previous call's input from the cache and wrote only the new step (a tool's output, then a check's answer), as in the spike's marked run.
- **What it does not show:** a cold start. The first two calls of each goal wrote nothing because an earlier run of the same trial, less than an hour before, had cached the same prefixes: the same goal text and the same project. So no row is a first call on an empty cache.
- **Model requests:** the count D-87 logs was 1 on all 9 calls. On these roles and this sample, Claude Code made no second request inside a call. That neither confirms nor rules out the earlier inference of a likely second request in 68 of 73 Sonnet calls: that rested on the assumption that the result's usage adds up across a call's requests, and nine calls on other roles did not reproduce it. The count, now logged on every call, will settle it in ordinary work.

## Running it again

`python -I P-44-claude-code-cache.py --dry-run --out <folder>` prints what each call would send. A real run spends money and needs the product owner's approved budget: `--run --out <folder> --tag <new tag> --model <model> --calls 6 --modes one,blocks,marked`. A run of six calls in each of the three ways sends about 330k input tokens. Give every run a new tag.
