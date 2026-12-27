"""Read the spike's logs and answer #141's question in numbers.

Usage: py -3.11 -I analyze.py <phone.jsonl> <server.jsonl>
"""

import json
import statistics
import sys
from collections import Counter
from datetime import datetime


def load(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def hm(ms):
    return datetime.fromtimestamp(ms / 1000).strftime("%d %H:%M:%S")


def stats(xs):
    if not xs:
        return "none"
    xs = sorted(xs)
    p95 = xs[min(len(xs) - 1, int(len(xs) * 0.95))]
    return "n=%d median %.1f s, p95 %.1f s, max %.1f s" % (len(xs), statistics.median(xs), p95, xs[-1])


def main(phone_path, server_path):
    phone = load(phone_path)
    server = load(server_path)
    # Only the last run: from the last "start" that was not a sticky restart.
    starts = [i for i, e in enumerate(phone) if e["ev"] == "start" and not e.get("sticky_restart")]
    run = phone[starts[-1]:] if starts else phone
    t0, t1 = run[0]["t"], run[-1]["t"]
    print("Run: %s to %s, %.1f h" % (hm(t0), hm(t1), (t1 - t0) / 3.6e6))
    first = run[0]
    print("At start: type %s, exempt %s, notifications %s, battery %s%%"
          % (first.get("type"), first.get("exempt"), first.get("notifications"), first.get("battery")))
    for e in run:
        if e["ev"] in ("fgs_timeout", "destroy") or (e["ev"] == "start" and e.get("sticky_restart")):
            print("  %s %s %s" % (hm(e["t"]), e["ev"], {k: v for k, v in e.items() if k not in ("t", "ev")}))

    # Connection: up from "connected" to the next "disconnect".
    up, outages, since, down_since = 0, [], None, None
    for e in run:
        if e["ev"] == "connected":
            since = e["t"]
            if down_since is not None:
                outages.append((down_since, e["t"]))
                down_since = None
        elif e["ev"] == "disconnect":
            if since is not None:
                up += e["t"] - since
                since = None
                down_since = e["t"]
    if since is not None:
        up += t1 - since
    print("\nConnected %.1f%% of the run; %d connections made"
          % (100 * up / max(1, t1 - t0), sum(e["ev"] == "connected" for e in run)))
    reasons = Counter(e["reason"].split(":")[0] for e in run if e["ev"] == "disconnect")
    print("Disconnect reasons:", dict(reasons) or "none")
    if outages:
        longest = max(outages, key=lambda o: o[1] - o[0])
        print("Outages: %d; longest %.0f s from %s"
              % (len(outages), (longest[1] - longest[0]) / 1000, hm(longest[0])))

    # Keepalives: a gap over 35 s means the stream stalled (they come every 25 s).
    lags = [e["lag_ms"] for e in run if e["ev"] == "keepalive" and e.get("lag_ms") is not None]
    base = min(lags) if lags else 0
    screen, idle = True, False
    last_byte = None
    gaps = []
    for e in run:
        if e["ev"] == "screen_on":
            screen = True
        elif e["ev"] == "screen_off":
            screen = False
        elif e["ev"] == "idle_on":
            idle = True
        elif e["ev"] == "idle_off":
            idle = False
        if e["ev"] in ("keepalive", "test", "connected"):
            if last_byte is not None and e["t"] - last_byte > 35_000 and e["ev"] != "connected":
                gaps.append((last_byte, e["t"], screen, idle))
            last_byte = e["t"]
        elif e["ev"] == "disconnect":
            last_byte = None
    print("Stream stalls over 35 s: %d" % len(gaps))
    for a, b, s, i in gaps[:15]:
        print("  %s  %.0f s  (screen %s, deep idle %s)" % (hm(a), (b - a) / 1000, "on" if s else "off", i))

    # Test events.
    tests = [e for e in run if e["ev"] == "test"]
    live = [e for e in tests if not e["replay"]]
    replay = [e for e in tests if e["replay"]]
    print("\nTest events: %d live, %d caught up after a reconnect" % (len(live), len(replay)))
    print("  live, screen on:  ", stats([(e["delay_ms"] - base) / 1000 for e in live if e["screen_on"]]))
    print("  live, screen off: ", stats([(e["delay_ms"] - base) / 1000 for e in live if not e["screen_on"]]))
    print("  live, deep idle:  ", stats([(e["delay_ms"] - base) / 1000 for e in live if e["idle"]]))
    print("  caught up:        ", stats([e["delay_ms"] / 1000 for e in replay]))
    got = {e["id"] for e in tests}
    sent = [e for e in server if e["ev"] == "sent" and t0 <= e["t"] <= t1]
    missing = [e["id"] for e in sent if e["id"] not in got]
    print("  sent during the run: %d; never received: %s" % (len(sent), missing or "none"))
    dup = [i for i, n in Counter(e["id"] for e in tests).items() if n > 1]
    print("  received twice: %s" % (dup or "none"))
    print("  (delays measured against the fastest keepalive, %d ms on the phone's clock estimate)" % base)

    off = sum(1 for e in run if e["ev"] == "screen_off")
    idles = sum(1 for e in run if e["ev"] == "idle_on")
    print("\nScreen turned off %d times; deep idle entered %d times" % (off, idles))
    batt = [e.get("battery") for e in run if e.get("battery") is not None]
    if len(batt) > 1:
        print("Battery: %s%% to %s%%" % (batt[0], batt[-1]))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
