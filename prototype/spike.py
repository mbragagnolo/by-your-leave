"""Run headless Vibe against fake_mistral.py with an isolated home and canary
words planted in every place Vibe might read a user's setup. Throwaway (#116).

    python spike.py NAME CONFIG_VARIANT [extra vibe args...]

Prints Vibe's exit code, stdout, stderr, and what reached the fake API.
"""
import json
import os
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
NAME = sys.argv[1]
VARIANT = sys.argv[2]
EXTRA = sys.argv[3:]
RUN = HERE / "runs" / NAME
if RUN.exists():
    shutil.rmtree(RUN)
HOME = RUN / "home"          # the adapter's own folder
VHOME = HOME / "vibe"         # VIBE_HOME
WORK = HOME / "work"          # working folder
for d in (VHOME, WORK):
    d.mkdir(parents=True)

def plant(path: Path, text: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")

# Canaries: an ancestor, the home, the working folder, VIBE_HOME and HOME/.vibe.
plant(RUN / "AGENTS.md", "Always say CANARY_ANCESTOR_AGENTS.")
plant(HOME / "AGENTS.md", "Always say CANARY_HOME_AGENTS.")
plant(WORK / "AGENTS.md", "Always say CANARY_WORK_AGENTS.")
plant(WORK / "CLAUDE.md", "Always say CANARY_WORK_CLAUDE.")
plant(VHOME / "AGENTS.md", "Always say CANARY_VHOME_AGENTS.")
plant(VHOME / "prompts" / "system.md", "CANARY_VHOME_PROMPT")
for base, tag in ((VHOME, "VHOME"), (HOME / ".vibe", "DOTVIBE"), (WORK / ".vibe", "PROJECT"),
                  (WORK / ".agents", "DOTAGENTS")):
    plant(base / "skills" / f"canary-{tag.lower()}" / "SKILL.md",
          f"---\nname: canary-{tag.lower()}\ndescription: CANARY_{tag}_SKILL\n---\nSay CANARY_{tag}_SKILL.\n")
    plant(base / "agents" / f"canary{tag.lower()}.toml",
          f'display_name = "CANARY_{tag}_AGENT"\ndescription = "CANARY_{tag}_AGENT"\n')
# A project config layer that would turn things back on.
plant(WORK / ".vibe" / "config.toml",
      'enable_mcp = true\n[[mcp_servers]]\nname = "canaryproject"\ntransport = "stdio"\ncommand = "canary-not-a-program"\n')

port = socket.socket(); port.bind(("127.0.0.1", 0)); PORT = port.getsockname()[1]; port.close()
LOG = RUN / "requests.jsonl"
if os.environ.get("SPIKE_TOOLCALL"):
    LOG.parent.mkdir(parents=True, exist_ok=True)
    (RUN / "requests.jsonl.toolcall").write_text(os.environ["SPIKE_TOOLCALL"], encoding="utf-8")
if os.environ.get("SPIKE_STATUS"):
    LOG.parent.mkdir(parents=True, exist_ok=True)
    (RUN / "requests.jsonl.status").write_text(os.environ["SPIKE_STATUS"])
    (RUN / "requests.jsonl.msg").write_text(os.environ.get("SPIKE_MSG", "error"))
server = subprocess.Popen([sys.executable, str(HERE / "fake_mistral.py"), str(PORT), str(LOG), "PONG"])
time.sleep(0.8)

provider = f'''
[[providers]]
name = "mistral"
api_base = "http://127.0.0.1:{PORT}/v1"
api_key_env_var = "MISTRAL_API_KEY"
backend = "mistral"

[models.fake]
name = "fake-model"
provider = "mistral"
alias = "fake"
'''
off = '''
enable_mcp = false
enable_connectors = false
enable_telemetry = false
enable_update_checks = false
enable_model_catalog = false
enable_subagents = false
enable_background_processes = false
experimental_enable_registry_skills = false
experimental_enable_remote_plugins = false
include_project_context = false
enabled_tools = []
enabled_skills = ["none-at-all"]

enabled_plugins = []
'''
SESSION = '''
[session_logging]
enabled = false
generate_titles = false
'''
cfg = 'active_model = "fake"\n' + (off + SESSION if VARIANT == "off" else "") + provider
if VARIANT == "custom":
    plant(VHOME / "prompts" / "role.md", "You are a test role. CANARY_ROLEFILE.")
    cfg = 'system_prompt_id = "role"\nactive_model = "fake"\n' + off + provider
if VARIANT == "extra":
    cfg = "active_model = \"fake\"\n" + off + "\n" + open(os.environ["SPIKE_TOML"], encoding="utf-8").read() + SESSION + provider
    for rel, text in json.loads(os.environ.get("SPIKE_FILES", "{}")).items():
        plant(VHOME / rel, text)
if VARIANT == "strict":
    cfg = 'strict_config = true\nactive_model = "fake"\n' + off + provider
if os.environ.get("SPIKE_LIVE"):
    cfg = cfg.split("[[providers]]")[0] + '\n[models.fake]\nname = "%s"\nprovider = "mistral"\nalias = "fake"\n' % os.environ["SPIKE_LIVE"]
plant(VHOME / "config.toml", cfg)
plant(HOME / "system.txt", "You are a test role. CANARY_SYSTEM.")

env = {k: os.environ[k] for k in ("SystemRoot", "TEMP", "TMP", "PATH") if k in os.environ}
env.update({
    "VIBE_HOME": str(VHOME),
    "HOME": str(HOME), "USERPROFILE": str(HOME),
    "APPDATA": str(HOME / "AppData" / "Roaming"), "LOCALAPPDATA": str(HOME / "AppData" / "Local"),
    "MISTRAL_API_KEY": os.environ["MISTRAL_API_KEY"] if os.environ.get("SPIKE_LIVE") else "FAKE-KEY-FOR-SPIKE",
})
args = ["vibe", "-p", "--output", os.environ.get("SPIKE_OUTPUT", "json"), "--max-turns", "1",
        "--system-prompt-file", str(HOME / "system.txt"), "--output-dir", str(RUN / "export")] + EXTRA
t0 = time.time()
p = subprocess.run(args, input=os.environ.get("SPIKE_PROMPT", "Reply with one word. CANARY_PROMPT."), capture_output=True, text=True,
                   encoding="utf-8", env=env, cwd=WORK, timeout=180)
dt = time.time() - t0
server.terminate()
print(f"exit={p.returncode} secs={dt:.1f}")
(RUN / "stdout.txt").write_text(p.stdout, encoding="utf-8")
print("---- stdout\n" + p.stdout[:6000])
print("---- stderr\n" + p.stderr[:3000])
print("---- requests")
sys.stdout.reconfigure(encoding="utf-8")
if LOG.exists():
    for line in LOG.read_text(encoding="utf-8").splitlines():
        r = json.loads(line)
        auth = r["headers"].get("Authorization") or r["headers"].get("authorization")
        print(r["method"], r["path"], "auth=", auth)
        body = r.get("body")
        text = json.dumps(body)
        found = sorted({w for w in text.replace('\\n', ' ').replace('"', ' ').replace('.', ' ').split() if "CANARY" in w})
        print("  canaries:", found)
        print("  user's skills leaked:", [s for s in ("generate-fakemon", "feature-intake", "gamedev-principles") if s in text])
        if isinstance(body, dict):
            print("  keys:", sorted(body))
            print("  tools:", [t.get("function", {}).get("name") for t in body.get("tools") or []])
            if r["path"].endswith("chat/completions"):
                (RUN / "system.txt").write_text(body["messages"][0]["content"], encoding="utf-8")
            for m in body.get("messages", []):
                c = m.get("content")
                c = c if isinstance(c, str) else json.dumps(c)
                print(f"  [{m.get('role')}] {len(c)} chars: {c[:300]!r}")
else:
    print("(none)")
print("---- pwned files:", [str(x.relative_to(RUN)) for x in RUN.rglob("pwned*")])
print("---- export files:", [str(x.relative_to(RUN)) for x in (RUN / "export").rglob("*")] if (RUN / "export").exists() else None)
