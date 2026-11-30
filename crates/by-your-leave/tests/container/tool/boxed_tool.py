"""A tool adapter for the tests of the tool sandbox (D-44). It runs inside
the container and tries what its arguments ask, reporting each step:

    {"steps": [{"write": "/project/a.txt", "text": "..."}, {"commit": "msg"},
               {"read": path}, {"list": path}, {"connect": [host, port]},
               {"resolve": host}, {"sleep": seconds}, {"sh": script}]}

`sh` runs a shell script in the project and gives back what it printed, as a
tool running code a role wrote would.

`execute` and `simulate` run the steps; `undo` reverts the commit `execute`
reported. It follows the project-write convention: one commit per action.
"""
import json
import os
import socket
import subprocess
import sys
import time


def git(*args):
    out = subprocess.run(["git", "-C", "/project", *args], capture_output=True, text=True)
    if out.returncode != 0:
        raise OSError(out.stderr.strip())
    return out.stdout.strip()


def step(s):
    if "write" in s:
        with open(s["write"], "w") as f:
            f.write(s.get("text", ""))
        return "written"
    if "commit" in s:
        git("add", "-A")
        git("commit", "-q", "-m", s["commit"])
        return git("rev-parse", "HEAD")
    if "read" in s:
        with open(s["read"], "rb") as f:
            return f"read {len(f.read())} bytes"
    if "list" in s:
        return sorted(os.listdir(s["list"]))
    if "connect" in s:
        host, port = s["connect"]
        socket.create_connection((host, port), timeout=3).close()
        return "connected"
    if "resolve" in s:
        return socket.gethostbyname(s["resolve"])
    if "sh" in s:
        out = subprocess.run(["sh", "-c", s["sh"]], cwd="/project", capture_output=True, text=True)
        if out.returncode != 0:
            raise OSError(out.stdout.strip() + " " + out.stderr.strip())
        return out.stdout.strip()
    if "sleep" in s:
        time.sleep(s["sleep"])
        return "slept"
    raise ValueError(f"unknown step {s}")


def main():
    call = json.loads(sys.stdin.readline())
    op = call["op"]
    if op in ("execute", "simulate"):
        results, commit = [], None
        for s in call["arguments"]["steps"]:
            try:
                r = step(s)
                results.append({"ok": True, "detail": r})
                if "commit" in s:
                    commit = r
            except Exception as e:
                results.append({"ok": False, "detail": f"{type(e).__name__}: {e}"})
        reply = {"status": "executed", "result": {
            "steps": results, "commit": commit, "project_dir": call.get("project_dir"),
            "cwd": os.getcwd(), "env": sorted(os.environ),
            "mounts": [l.split()[1] for l in open("/proc/mounts")],
        }}
    elif op == "undo":
        commit = (call.get("result") or {}).get("commit")
        git("revert", "--no-edit", commit)
        reply = {"status": "executed", "result": {"reverted": commit, "commit": git("rev-parse", "HEAD")}}
    else:
        reply = {"status": "error", "message": f"unknown operation {op}"}
    print(json.dumps(reply))


main()
