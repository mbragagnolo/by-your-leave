"""P-44 spike harness: does headless Claude Code read a role's history from
the prompt cache when the input is sent as several content blocks?

It plays one line of work: a steady part (goal, plan, a skill) and then a
history that grows by one step per call, as the agent lays it out (B-73).
Each call is a fresh `claude -p` with no session (invariant 4). Three modes:

  one     the whole input as one text, as the adapter sends it today
  blocks  the input as one text block per part, split at the agent's breaks
  marked  as `blocks`, with `cache_control` on the last block before the
          part that changes (the Anthropic adapter's breakpoint, B-73)

For each call it records, from Claude Code's streamed output: the turns,
and each turn's input, cache-read and cache-write tokens.

  python -I P-44-claude-code-cache.py --dry-run --out DIR
                      print what would be sent; no call
  python -I P-44-claude-code-cache.py --run --out DIR --tag T         --model M --calls N --modes one,blocks,marked
                      real calls: spends money; only with the product
                      owner's approved budget

`--run` uses the `claude` on PATH and its own login. `--tag` starts each
run's input, so that runs do not read each other's cache: give every run its
own. Output, in `--out` (default: the current folder, never this one): the
system prompt file, and one JSON line per call in results-<mode>[-<tag>].jsonl.
The record of the spike is P-44-claude-code-cache.md, beside this file.
"""

import argparse
import json
import os
import subprocess
import sys
import time


# Big enough that each part is well over the minimum cacheable size.
SYSTEM = "You are a role in a test of prompt caching. " + ("Follow the steps. " * 400)
STEADY = "Goal:\nWrite the release notes.\n\n" + "<skill>\n" + ("A rule of style. " * 1500) + "\n</skill>\n\n"
STEP = "Step {n}: the tool read file {n} and returned:\n" + ("data line. " * 600) + "\n"
TAIL = "This is attempt 1. Reply with {{\"summary\": \"call {n}\"}}.\n"
SCHEMA = {"type": "object", "properties": {"summary": {"type": "string"}},
          "required": ["summary"], "additionalProperties": False}


def parts(n, tag=""):
    """The input of call `n` (from 1) as the agent's parts: the steady part,
    one part per earlier step, then the part that is new each time. `tag`
    starts the steady part, so that runs do not read each other's cache."""
    return ([f"Run {tag}.\n" + STEADY] + [STEP.format(n=i) for i in range(1, n)]
            + [TAIL.format(n=n)])


def message(n, mode, tag=""):
    ps = parts(n, tag)
    if mode == "one":
        content = "".join(ps)
    else:
        content = [{"type": "text", "text": p} for p in ps]
        if mode == "marked" and len(content) >= 2:
            # 1h: Claude Code marks the last block with a 1h TTL, and a 1h
            # marker may not follow a 5m one (a 400 otherwise).
            content[-2]["cache_control"] = {"type": "ephemeral", "ttl": "1h"}
    return {"type": "user", "message": {"role": "user", "content": content}}


def command(model, system_file):
    return [
        "claude", "-p",
        "--input-format", "stream-json",
        "--output-format", "stream-json", "--verbose",
        "--tools", "",
        "--strict-mcp-config", "--disable-slash-commands",
        "--no-session-persistence",
        "--model", model,
        "--system-prompt-file", system_file,
        "--json-schema", json.dumps(SCHEMA),
    ]


def read_stream(stdout):
    """Each model turn's usage, and the final result's.

    A turn is one model request. Claude Code may stream one request's reply
    as several `assistant` events (one per content block) that share the
    message's `id` and repeat its usage, so turns are counted by distinct
    message id, keeping the last usage seen for each; `events` records how
    many `assistant` events carried that id. The result's `num_turns` is
    kept beside it as Claude Code's own count."""
    turns, by_id, result = [], {}, None
    for line in stdout.splitlines():
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if ev.get("type") == "assistant":
            m = ev.get("message", {})
            u = m.get("usage", {})
            row = {k: u.get(k) for k in (
                "input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens",
                "output_tokens")}
            mid = m.get("id") or f"no-id-{len(turns)}"
            if mid in by_id:
                by_id[mid].update(row, events=by_id[mid]["events"] + 1)
            else:
                by_id[mid] = dict(row, id=mid, events=1)
                turns.append(by_id[mid])
        elif ev.get("type") == "result":
            result = {k: ev.get(k) for k in ("num_turns", "is_error", "subtype", "usage",
                                             "total_cost_usd")}
    return turns, result


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--dry-run", action="store_true")
    a.add_argument("--run", action="store_true")
    a.add_argument("--model", default="claude-haiku-5-5")
    a.add_argument("--calls", type=int, default=6)
    a.add_argument("--modes", default="one,blocks,marked")
    a.add_argument("--tag", default="", help="starts the steady part; give each run its own")
    a.add_argument("--out", default=os.getcwd(), help="where the results go")
    args = a.parse_args()
    if args.run == args.dry_run:
        sys.exit("give exactly one of --dry-run and --run")
    os.makedirs(args.out, exist_ok=True)
    system_file = os.path.join(args.out, "system.txt")
    with open(system_file, "w", encoding="utf-8") as f:
        f.write(SYSTEM)
    for mode in args.modes.split(","):
        tag = f"{args.tag}-{mode}" if args.tag else ""
        out_path = os.path.join(args.out, f"results-{mode}{'-' + args.tag if args.tag else ''}.jsonl")
        for n in range(1, args.calls + 1):
            line = json.dumps(message(n, mode, tag))
            cmd = command(args.model, system_file)
            if args.dry_run:
                blocks = message(n, mode, tag)["message"]["content"]
                shape = "1 text" if isinstance(blocks, str) else f"{len(blocks)} blocks"
                print(f"{mode} call {n}: {shape}, {len(line)} bytes on stdin")
                if n == 1 and mode == args.modes.split(",")[0]:
                    print("  " + " ".join(c if c else '""' for c in cmd))
                continue
            started = time.time()
            p = subprocess.run(cmd, input=line + "\n", capture_output=True, text=True,
                               encoding="utf-8", timeout=600)
            turns, result = read_stream(p.stdout)
            row = {"mode": mode, "call": n, "exit": p.returncode,
                   "seconds": round(time.time() - started, 1), "turns": turns,
                   "result": result, "stderr": p.stderr[-2000:]}
            with open(out_path, "a", encoding="utf-8") as f:
                f.write(json.dumps(row) + "\n")
            print(json.dumps({k: row[k] for k in ("mode", "call", "exit")}), turns)


if __name__ == "__main__":
    main()
