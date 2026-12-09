# /// script
# requires-python = ">=3.11"
# ///
"""Check a repo's TLA+ models: every config gives the result models.toml expects.

    python check_models.py                  check every model
    python check_models.py --base origin/main
                                            check only if a modeled file, a model
                                            or this runner changed since <base>
    python check_models.py --model NAME     check one model
    python check_models.py --translate      rewrite each model's PlusCal
                                            translation in place, then check
    python check_models.py --covering FILE...
                                            name the models that cover FILE(s)
                                            and exit (for a pipeline stage)

Reads models/models.toml at the repo root (the git top level). Downloads the
pinned tla2tools.jar into models/.tlc/ (or uses $TLA2TOOLS_JAR) and checks its
SHA-256. Needs Java 11+ on PATH and Python 3.11+. Standard library only.

Exit status: 0 every config as expected, 1 a mismatch, 2 a setup error.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
from pathlib import Path

MAP = Path("models/models.toml")
URL = "https://github.com/tlaplus/tlaplus/releases/download/{version}/tla2tools.jar"


def fail(message: str) -> None:
    print(f"error: {message}", file=sys.stderr)
    sys.exit(2)


def repo_root() -> Path:
    out = subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    if out.returncode != 0:
        fail("not in a git repository")
    return Path(out.stdout.strip())


def load(root: Path) -> dict:
    path = root / MAP
    if not path.exists():
        fail(f"{MAP} not found: this repo has no models yet")
    with path.open("rb") as f:
        data = tomllib.load(f)
    for key in ("version", "sha256"):
        if key not in data.get("tlc", {}):
            fail(f"{MAP}: [tlc] needs {key}")
    for m in data.get("model", []):
        for key in ("name", "file", "covers", "config"):
            if key not in m:
                fail(f"{MAP}: model {m.get('name', '?')} needs {key}")
        for c in m["config"]:
            if "file" not in c or "expect" not in c:
                fail(f"{MAP}: every config of {m['name']} needs file and expect")
    return data


def jar(root: Path, tlc: dict) -> Path:
    override = os.environ.get("TLA2TOOLS_JAR")
    path = Path(override) if override else root / "models/.tlc" / f"tla2tools-{tlc['version']}.jar"
    if not path.exists():
        if override:
            fail(f"$TLA2TOOLS_JAR {path} does not exist")
        path.parent.mkdir(parents=True, exist_ok=True)
        url = URL.format(version=tlc["version"])
        print(f"downloading {url}")
        part = path.with_suffix(".part")
        with urllib.request.urlopen(url, timeout=60) as r, part.open("wb") as f:
            shutil.copyfileobj(r, f)
        part.replace(path)
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if digest != tlc["sha256"].lower():
        fail(f"{path} has SHA-256 {digest}, {MAP} pins {tlc['sha256']}")
    return path


def java() -> str:
    exe = shutil.which("java")
    if not exe:
        fail("java not found on PATH (TLC needs Java 11 or later)")
    return exe


def changed_since(base: str) -> list[str]:
    out = subprocess.run(
        ["git", "diff", "--name-only", f"{base}...HEAD"], capture_output=True, text=True
    )
    if out.returncode != 0:
        fail(f"git diff against {base} failed: {out.stderr.strip()}")
    return [line for line in out.stdout.splitlines() if line]


def covers(model: dict, path: str) -> bool:
    path = path.replace("\\", "/")
    for pattern in model["covers"]:
        p = pattern.rstrip("/")
        if path == p or path.startswith(p + "/"):
            return True
    return False


def touches(model: dict, path: str) -> bool:
    """A change to this file needs the model checked again."""
    own = {model["file"], *(c["file"] for c in model["config"])}
    return covers(model, path) or path in own


def translation(text: str) -> str:
    """The generated block between the BEGIN and END TRANSLATION markers."""
    m = re.search(r"\\\* BEGIN TRANSLATION.*?\\\* END TRANSLATION", text, re.S)
    return m.group(0) if m else ""


def translate(java_exe: str, jar_path: Path, root: Path, model: dict, write: bool) -> str | None:
    """Translate the model's PlusCal in a scratch copy. Returns a problem, or None."""
    src = root / model["file"]
    if not re.search(r"--(fair )?algorithm", src.read_text(encoding="utf-8")):
        return None  # plain TLA+, nothing to translate
    with tempfile.TemporaryDirectory() as tmp:
        copy = Path(tmp) / src.name
        shutil.copyfile(src, copy)
        out = subprocess.run(
            [java_exe, "-cp", str(jar_path), "pcal.trans", "-nocfg", copy.name],
            cwd=tmp, capture_output=True, text=True,
        )
        if out.returncode != 0 or "Translation completed" not in out.stdout:
            return "PlusCal translation failed:\n" + (out.stdout + out.stderr).strip()
        fresh = copy.read_text(encoding="utf-8")
    if write:
        if fresh != src.read_text(encoding="utf-8"):
            src.write_text(fresh, encoding="utf-8", newline="\n")
            print(f"  rewrote the translation in {model['file']}")
        return None
    if translation(fresh) != translation(src.read_text(encoding="utf-8")):
        return (f"the TLA+ translation in {model['file']} is stale: the PlusCal changed "
                "without it. Run with --translate and commit the result.")
    return None


def properties(cfg_text: str) -> list[str]:
    """The temporal properties a config checks (PROPERTY / PROPERTIES lines)."""
    names: list[str] = []
    for line in cfg_text.splitlines():
        m = re.match(r"\s*PROPERT(?:Y|IES)\s+(.*)", line)
        if m:
            names += re.findall(r"\w+", m.group(1).split("\\*")[0])
    return names


def outcome(output: str, cfg_text: str) -> str:
    if "Model checking completed. No error has been found." in output:
        return "pass"
    m = re.search(r"Error: Invariant (\w+) is violated", output)
    if m:
        return f"violates {m.group(1)}"
    m = re.search(r"Error: Temporal property (\w+) was violated", output)
    if m:
        return f"violates {m.group(1)}"
    if "Error: Temporal properties were violated" in output:
        # TLC 1.7 does not name the property: name it when the config has one.
        props = properties(cfg_text)
        return f"violates {props[0]}" if len(props) == 1 else "violates a temporal property"
    if "Error: Deadlock reached" in output:
        return "deadlock"
    return "error"


def check_config(java_exe: str, jar_path: Path, root: Path, model: dict, config: dict) -> tuple[bool, str]:
    spec = root / model["file"]
    cfg = root / config["file"]
    if not cfg.exists():
        return False, f"{config['file']} does not exist"
    with tempfile.TemporaryDirectory() as tmp:
        out = subprocess.run(
            [java_exe, "-XX:+UseParallelGC", "-cp", str(jar_path), "tlc2.TLC",
             "-config", str(cfg), "-workers", "auto", "-metadir", tmp, "-cleanup",
             spec.stem],
            cwd=spec.parent, capture_output=True, text=True,
        )
    text = out.stdout + out.stderr
    got = outcome(text, cfg.read_text(encoding="utf-8"))
    states = re.findall(r"([\d,]+) distinct states found", text)
    size = f", {states[-1]} states" if states else ""
    ok = got == config["expect"]
    detail = f"{got}{size}"
    if not ok:
        tail = "\n".join(text.strip().splitlines()[-40:])
        detail += f" (expected {config['expect']})\n{tail}"
    return ok, detail


def assumption_tests(root: Path, model: dict) -> list[str]:
    """Every assumption names a test; each must still exist in the repo."""
    missing = []
    for name in model.get("assumptions", []):
        out = subprocess.run(
            ["git", "grep", "-q", "-E", rf"fn {re.escape(name)}\b|def {re.escape(name)}\b|test\(['\"]{re.escape(name)}"],
            cwd=root, capture_output=True,
        )
        if out.returncode != 0:
            missing.append(name)
    return missing


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--base", help="check only if something modeled changed since this ref")
    parser.add_argument("--model", help="check only this model")
    parser.add_argument("--translate", action="store_true", help="rewrite stale translations in place")
    parser.add_argument("--covering", nargs="+", metavar="FILE", help="list the models covering these files")
    args = parser.parse_args()

    root = repo_root()
    data = load(root)
    models = data.get("model", [])

    if args.covering:
        hits = sorted({m["name"] for m in models for f in args.covering if covers(m, f)})
        print("\n".join(hits) if hits else "none")
        return 0

    if args.model:
        models = [m for m in models if m["name"] == args.model]
        if not models:
            fail(f"no model named {args.model} in {MAP}")

    if args.base:
        changed = changed_since(args.base)
        me = Path(__file__).resolve()
        runner = me.relative_to(root.resolve()).as_posix() if me.is_relative_to(root.resolve()) else None
        if not any(f in (MAP.as_posix(), runner) for f in changed):
            models = [m for m in models if any(touches(m, f) for f in changed)]
        if not models:
            print(f"no modeled file changed since {args.base}: nothing to check")
            return 0

    java_exe = java()
    jar_path = jar(root, data["tlc"])
    bad = 0
    for model in models:
        print(f"{model['name']} ({model['file']})")
        problem = translate(java_exe, jar_path, root, model, args.translate)
        if problem:
            print(f"  FAIL {problem}")
            bad += 1
            continue
        for name in assumption_tests(root, model):
            print(f"  FAIL assumption test {name} not found: the model relies on what it pinned")
            bad += 1
        for config in model["config"]:
            ok, detail = check_config(java_exe, jar_path, root, model, config)
            note = f"  ({config['why']})" if config.get("why") else ""
            print(f"  {'ok  ' if ok else 'FAIL'} {Path(config['file']).name}: {detail}{note if ok else ''}")
            bad += not ok
    print("all models as expected" if not bad else f"{bad} problem(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
