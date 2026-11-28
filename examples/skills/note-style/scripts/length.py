"""A check criterion shipped inside a skill (FR-TOOL-4): it runs only as the
registered tool `note-style.length`, through By Your Leave's action gateway.

Speaks By Your Leave's tool protocol: one JSON request line on stdin, one reply
line on stdout. It reads nothing else and changes nothing.
"""

import json
import sys


def reply(r):
    print(json.dumps(r))
    sys.exit(0)


call = json.loads(sys.stdin.readline())
if call.get("protocol") != 1:
    reply({"status": "error", "message": "protocol version not supported"})
if call.get("op") != "execute":
    reply({"status": "error", "message": f"unknown operation `{call.get('op')}`"})

args = call.get("arguments", {})
field = args.get("field", "text")
work = args.get("work") or {}
text = work.get(field) if isinstance(work, dict) else None
if not isinstance(text, str):
    reply({"status": "executed",
           "result": {"passed": False, "reasons": [f"the work has no text in `{field}`"]}})

words = len(text.split())
low, high = args.get("min_words", 0), args["max_words"]
reasons = []
if words < low:
    reasons.append(f"the note has {words} words; it needs at least {low}")
if words > high:
    reasons.append(f"the note has {words} words; the most is {high}")
reply({"status": "executed", "result": {"passed": not reasons, "reasons": reasons}})
