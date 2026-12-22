# By Your Leave

A runtime in which groups of LLM agents carry out work under a human-governed control loop. A pack, the domain-specific part, declares the roles, their tools and their limits. By Your Leave runs the agents, decides what each proposed action may do, asks a person when it must, and records everything.

This page takes you from nothing to a kernel that runs on your machine and that you leave running:
- installing it;
- choosing models, local or hosted;
- adding packs;
- the kinds of agents it runs;
- the dashboard;
- deciding what the agents ask.

By Your Leave was called Prospero until `v0.12.1`. To move an installation, see [`docs/MIGRATING.md`](docs/MIGRATING.md).

## How it differs from an agent framework

Many tools coordinate agents: they route messages between models, keep a plan and call tools on the agents' behalf. By Your Leave assumes an agent may be wrong, misled or hostile, and builds the control loop around that:

- **Agents run sandboxed.** Each role runs in its own process, in a Windows AppContainer with no network, no access to the log and no credentials. A role returns proposals; nothing it outputs has any effect until the kernel has checked and logged it. A tool that runs code a role wrote runs in a Linux container with no network. The kernel proves from inside each sandbox that every route out is closed before it runs anything there.
- **Every action is gated by how irreversible it is.** Each tool declares a class, from 0 (reading) to 3 (cannot be undone); an undeclared tool is class 3. The class comes from the declaration and the arguments, never from the agent. Actions at or above a threshold wait for you. A class 3 action needs an approval you sign with Windows Hello, then waits out a delay during which you can withdraw it. Budgets, rate limits and a kill switch apply to all of them.
- **The log is tamper-evident.** Every event is appended to one log: each model call in full, each proposal, decision, action and observation. It is never updated or deleted. Each event is chained to the one before by its hash, and each decision you sign names the head of the log, so a rewrite shows. `byleave verify` checks the chain and every signature.

The kernel knows no domain: it names no pack, tool or business concept. One kernel runs several packs of different domains at once, each under its own grants and policy.

## How the work runs

You give a goal, at the dashboard, in the chat or on the command line. The pack's roles take it from there, on their own, with no one watching:
- **Most actions run straight away.** Reading, and changes that can be undone inside the system, such as a file edit kept under git (class 0 and 1), run as soon as the kernel has checked them against the role's grants and the limits. A small share of them, 5% unless you set otherwise, is shown to you afterwards for review.
- **Some wait for you.** An action at the threshold, class 2 unless a pack sets it lower, waits for your answer: approve, reject, or stop the goal. A class 3 action needs an approval you sign, then a delay during which you can withdraw it.
- **The work also stops for you** when:
  - a budget or a rate limit is reached;
  - work keeps failing its checks;
  - a role asks a question only you can answer;
  - a pack asks for a final review before a goal completes.

Everything, whether it ran or waited, is in the log.

## What you need

- **Windows 11.** It runs on Windows only for now (D-26).
- **Rust**, stable, to build it.
- **git**, for the workspace tool, which keeps every file it writes under version control.
- **Windows Hello** (a PIN is enough), to sign your decisions.
- **A model:**
  - an Anthropic API key;
  - a Claude subscription with Claude Code;
  - or a model on your own machine, served by llama.cpp, Ollama, LM Studio or anything else that offers an OpenAI-style chat API.
- **Docker Desktop** with Linux containers, only for tools that run code a role wrote. Nothing in this guide needs it.

## 1. Install

1. **Get the repository.** It holds the programs' source, and also the example configurations, the example packs and the workspace tool's declaration, which you need either way:

   ```powershell
   git clone https://github.com/mbragagnolo/by-your-leave C:\byleave\by-your-leave
   cd C:\byleave\by-your-leave
   ```

2. **Build it:**

   ```powershell
   cargo build --release
   ```

   Every program lands in `target\release`: `byleave.exe`, the command you use, and the programs it starts. The kernel looks for the agent and the adapters in the folder `byleave.exe` runs from, so keep them together. You can also install them from crates.io instead: `cargo install byleave by-your-leave-agent by-your-leave-dashboard by-your-leave-tool-workspace`, plus the model adapters you use (section 3). They then land together in Cargo's `bin` folder.

3. **Close the agents' network,** once, from a terminal run as administrator:

   ```powershell
   target\release\byleave.exe sandbox install
   ```

4. **Check the sandbox from inside.** Every route should be `closed`, apart from the known limits listed in [`ARCHITECTURE.md`](docs/ARCHITECTURE.md), section 13:

   ```powershell
   target\release\byleave.exe sandbox check --data C:\byleave\data
   ```

5. **Try it without a model.** The scripted adapter answers from rules, so nothing is called and nothing costs money:

   ```powershell
   target\release\byleave.exe run --data C:\byleave\try --config examples\scripted.json --goal "Say hello" --until-idle
   target\release\byleave.exe verify --data C:\byleave\try
   ```

   Delete `C:\byleave\try` afterwards: each data folder keeps its own history.

The rest of this page puts `target\release` on your `PATH`, so it writes `byleave` for `target\release\byleave.exe`.

## 2. Your installation

An installation is two things:

- **A data folder,** such as `C:\byleave\data`. It holds the log and everything the kernel keeps. Each data folder is its own installation, and one kernel runs on it at a time. At every start the kernel closes the folder to every account but yours, `SYSTEM` and `Administrators`.
- **A configuration file,** such as `C:\byleave\config.json`. It says which packs to run, which models they use, which tools exist, and who the chatbot is. Relative paths in it are relative to the file.

Here is a whole configuration. It runs the example pack `errands` on a model on this machine, and a chatbot on Claude Haiku:

```json
{
  "packs": ["errands"],
  "pack_dirs": ["C:/byleave/by-your-leave/examples/packs"],
  "tool_dirs": ["C:/byleave/by-your-leave/tools"],
  "tool_settings": {
    "workspace": { "root": "C:/byleave/workspace" }
  },
  "adapters": {
    "llama": { "command": "byleave-model-chat", "network": ["127.0.0.1:8080"] },
    "anthropic": { "command": "byleave-model-anthropic", "network": ["api.anthropic.com:443"] }
  },
  "models": {
    "lister": {
      "adapter": "llama",
      "settings": { "base_url": "http://127.0.0.1:8080/v1", "model": "qwen3.5-9b", "max_tokens": 4000 },
      "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 }
    },
    "haiku": {
      "adapter": "anthropic",
      "settings": { "model": "claude-haiku-5-5", "max_tokens": 2000 },
      "price": { "input_micros_per_mtok": 100000, "output_micros_per_mtok": 500000 },
      "context_tokens": 32000
    }
  },
  "chatbot": {
    "model": "haiku",
    "instructions": "You are a helpful assistant for the owner of this installation. Keep replies short. When the owner asks for errands to be planned, submit a goal to the errands pack and tell them you did."
  },
  "sensitive_packs": ["errands"]
}
```

- **`packs` and `pack_dirs`:** the packs to run, found by name in those folders (section 4).
- **`tool_dirs` and `tool_settings`:** where the tool declarations are, and each tool adapter's settings. The workspace tool's `root` is a folder under git: run `git init` in it, then `git commit --allow-empty -m start`.
- **`adapters`:** the programs that call models, each with the network destinations it reaches (section 3).
- **`models`:** the bindings the packs name. Each says which adapter, which model and its price.
- **`chatbot`:** the agent you talk to on the dashboard (section 5). Its model must give `context_tokens`.
- **`sensitive_packs`:** packs whose content must reach no hosted model (section 3).
- **`pack_projects`** (optional): the project a pack's goals work in when they name none, such as `{ "errands": "home" }`. A goal that names a project keeps its own. Since 0.17.2: an earlier kernel refuses the key and does not start.

Write the file as UTF-8 without a byte-order mark. PowerShell 5's `Set-Content -Encoding utf8` adds one, and the kernel then refuses the file.

Then start the kernel:

```powershell
byleave run --data C:\byleave\data --config C:\byleave\config.json
```

It runs until you stop it with Ctrl+C. In another terminal, `byleave status --data C:\byleave\data` shows the packs, the adapters, the day's spend and what waits for you. The kernel refuses to start, and says why, when something in the configuration does not hold together.

## 3. Models: local or hosted

A model adapter is a program the kernel starts for each model call. These come with By Your Leave:

| Adapter | What it calls | Credential |
|---|---|---|
| `byleave-model-chat` | any server with the OpenAI-style chat API: llama.cpp's `llama-server`, Ollama, LM Studio, vLLM, and hosted providers that offer it | none for a server of your own. For a hosted one, its API key, stored once: run `byleave-model-chat set-key byleave/<name>` (for example `byleave/openrouter`), paste the key, then Ctrl+Z and Enter. The binding's `api_key_credential` names the same entry |
| `byleave-model-anthropic` | Anthropic's Messages API | your API key, stored once: run `byleave-model-anthropic set-key`, paste the key, then Ctrl+Z and Enter. It is kept in Windows Credential Manager as `byleave/anthropic` |
| `byleave-model-claude-code` | headless Claude Code, on your Claude subscription | a token: make it with `claude setup-token`, then store it with `byleave-model-claude-code set-token` |
| `byleave-model-vibe` | Mistral's API (api.mistral.ai) through Vibe's embeddable Python harness, one fresh helper process per call | your Mistral API key, stored once: run `byleave-model-vibe set-key` (it takes no target argument; the entry is fixed), paste the key, then Ctrl+Z and Enter. It is kept in Windows Credential Manager as `byleave/vibe`, and the binding's `api_key_credential` names the same entry |
| `byleave-model-scripted` | nothing: it answers from rules, for trying a pack | none |

An adapter holds its own credential. The kernel never sees it, and neither does any agent.

**A binding** names an adapter and passes it `settings`:
- `byleave-model-chat`: `base_url` and `model`, and optionally `max_tokens`, `temperature`, `structured` (how the reply's format is asked for: `json_schema`, `json_object` or `none`), `timeout_s` and `connect_wait_s` (how long a call waits, 30 s by default, for a server that is not listening yet or still loading its model);
- `byleave-model-anthropic`: `model`, `max_tokens`, and optionally `effort` and `fallbacks`;
- `byleave-model-claude-code`: `model` and `effort`;
- `byleave-model-vibe`: `model`, `max_tokens` (required, an output cap), `python` (the absolute path of the pinned interpreter, see below) and `timeout_s` (how long a call waits, 120 s by default); the binding also records `api_key_credential: byleave/vibe`, the fixed credential entry named in the table above.

`price` is in millionths of a US dollar per million tokens, from your provider's price list, and is what the budgets count. A model of your own costs 0.

**Local or hosted.** A model is local when its adapter's `network` lists only addresses on this machine (`127.0.0.1`, `localhost`, `[::1]`) or on a private mesh (`100.64.0.0/10`). Anything else, or no `network` at all, makes it hosted. The kernel judges by the declaration, and `byleave status` shows each adapter as local or hosted. Anthropic and Claude Code are hosted: their provider can read what is sent.

**Sensitive packs.** List a pack in `sensitive_packs` when its work should reach no hosted model, such as health or finances. Its roles must then be bound to local models, or the kernel refuses to start. Its results still reach you in full. A hosted model, the chatbot's included, is told only that its goals ended. Only you mark a pack sensitive; a pack cannot mark itself.

**A model server the kernel starts.** An adapter can name a background program it `needs`, and the kernel starts that program with itself and stops it with itself. `examples/local.json` starts Ollama this way:

```json
"adapters": {
  "chat": { "command": "byleave-model-chat", "network": ["localhost:11434"], "needs": ["ollama"] }
},
"services": {
  "ollama": { "command": "ollama", "args": ["serve"] }
}
```

The kernel gives the program a small environment of its own and writes its output to `services\<name>.log` in the data folder. A llama.cpp server started this way answers "Loading model" until its model is loaded. A call made meanwhile waits for it, up to the binding's `connect_wait_s` (30 s by default). A first load from disk can take a minute: if a role's first attempt fails with `HTTP 503: Loading model`, raise `connect_wait_s`, or start `llama-server` from the same sign-in task as the kernel (section 8), a little before it.

`examples/models.json` has a binding of each kind.

**Choosing a local model.** A small model follows its instructions less reliably than a hosted one. It may skip an action it was asked for and say it was done. The log shows what really happened, and nothing happens without a proposal the kernel checked. Before you move the chatbot to another model, you can replay your own recent conversation against it and read the replies side by side: see "Comparing chat models" in [`CHAT_SETUP.md`](docs/CHAT_SETUP.md).

**The Vibe adapter.** `byleave-model-vibe` (#117) drives Mistral's API through Vibe's embeddable Python harness: each model call starts one fresh helper process under a pinned interpreter, and nothing carries over between calls. The Vibe adapter is **hosted**: its `network` declaration names `api.mistral.ai:443`, so the kernel classifies it as hosted and `byleave status` shows it so — the declaration is recorded, not enforced (D-77), and a pack listed in `sensitive_packs` cannot be bound to it.

**Installing the pinned Python and harness (once per machine).** The binding's `settings.python` names the absolute path of a pinned interpreter created from the lock `crates/by-your-leave-model-vibe/python/requirements.lock`, installed beforehand, never at call time:

```powershell
"%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python.exe" -m venv "%LOCALAPPDATA%\byleave\vibe-pin"
copy /y "%APPDATA%\uv\python\cpython-3.12-windows-x86_64-none\python*" "%LOCALAPPDATA%\byleave\vibe-pin\Scripts\"
"%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe" -m pip install -r crates/by-your-leave-model-vibe/python/requirements.lock
```

(The copy replaces the uv-managed interpreter's two-process launcher shim with the real interpreter binary, so the helper runs as one process.) In `examples/models.json` the `python` setting writes that path with a `<you>` placeholder: replace it with your Windows user name, that is, `%LOCALAPPDATA%\byleave\vibe-pin\Scripts\python.exe`.

**What the adapter does and does not do.** The Vibe adapter retries nothing itself (retry zero): one call means one helper launch and one provider request, and a usage-limit answer holds the goal for you instead of retrying. Because `max_tokens` is only an output cap, a first call can overshoot a small budget before the kernel's stop-before-next-call budget denies the next one. The harness does not report the provider's model identity back, so the logged evidence falls back to the requested model and labels it `model_version_source="requested"`, never provider-reported. No real-model call is authorized yet: the hard cumulative budget ceiling is still open (#117).

**Its tests run on request, against a loopback provider only.** The real-harness tests are marked ignored and need the pinned interpreter above (the exact setup commands are also named in the header of `crates/by-your-leave/tests/issue123_vibe_loopback.rs`):

```
cargo test -p by-your-leave --test issue123_vibe_loopback -- --ignored
cargo test -p by-your-leave --test issue124_vibe_kernel -- --ignored
```

No real credential, no external host, no spend; CI never installs the pin.

## 4. Packs

A pack is a folder: a `pack.json` and the files it names, such as each role's instructions. It holds no code. It says which roles work on a goal, what each may do and what "done" means.

- **To add one,** put its folder in one of your `pack_dirs` and its name in `packs`, and give the installation what the pack names: a binding for each model, and the tools and skills it uses. A pack that names something missing does not load, and the error says what.
- **While the kernel runs,** load, replace or remove a pack without stopping the others: `byleave pack --data C:\byleave\data load errands`, or `remove errands`. `byleave pack --data C:\byleave\data` lists them. A pack with goals still open is not removed.
- **The examples:**
  - `examples/packs/errands` plans a day of errands as a checklist, and every write waits for you;
  - `examples/packs/notes` writes short notes with a planner, writers and a checker.
- **Several packs** run on one kernel, each under its own limits: see `examples/two-packs.json`.
- **A pack can only make things stricter for itself:** tighter limits, a higher class for a tool, lower caps. Only you loosen policy.

To write your own, see [`PACKS.md`](docs/PACKS.md). It walks through `notes` and lists every field.

**Tools** belong to the installation, not to a pack: a pack only grants them to its roles. The workspace tool (`tools/workspace`) reads, lists, writes and deletes files in one folder under git, and commits every change, so a change can be undone. A tool is an adapter with a `tool.json` that declares each tool's class.

## 5. The agents

Every agent runs in the agent sandbox: no network, no files, no log, no credential. It is given its instructions and what it needs from the log, and returns one proposal. It cannot call a tool: it proposes an action, and the kernel decides. These are the kinds of agent there are:

- **A pack's roles,** each answered by a model or by a program (a `handler`):
  - most roles do the work;
  - a **planner** splits a goal into tasks for the other roles;
  - a **checker** judges another role's work before it is accepted.
- **The orchestrator** (`orchestrator` in the configuration): routes goals between packs by their descriptions, and turns a role's need for something outside its pack into a goal for another. See `examples/orchestrated.json`.
- **The learner** (`learner`): after repeated failed checks, it proposes a better text for a skill. Its proposal waits for you.
- **The chatbot** (`chatbot`): the agent you talk with on the dashboard. It can submit goals, read status and results, answer a role's question for you, cancel its own goals and engage the kill switch. It cannot approve or reject an action, change policy, or release the kill switch, however it is asked. Its goals are recorded as its own, not as yours, with limits of their own (`goals_per_hour`, `turns_per_hour`, `day`).
- **An outside chat client** such as Claude Code, through `byleave-mcp`, under a Windows account of its own. It has the chatbot's rights and no more. See [`CHAT_SETUP.md`](docs/CHAT_SETUP.md).

They work on their own within what their pack grants them (see "How the work runs"). What none of them can do is make your decisions: approve what waits for you, change policy or release the kill switch. Those are yours, at the dashboard or the command line.

## 6. The dashboard

```powershell
byleave dashboard --data C:\byleave\data
```

It opens in your browser, on this computer only. The link it opens works once: it starts a session that your browser keeps, so that no other program or account on the machine can take it over. While that dashboard runs, reopening its address in the same browser gets you back in. Each `byleave dashboard` starts a new one, at a new address, with a new link. Stop it with Ctrl+C; the kernel keeps running.

- **Overview:** the goals and their state, the open roots and their spend, the day's use against the limits, the kill switch, and what waits for you.
- **A goal's view:** its tree, its tasks, its events and its result.
- **Chat:** your conversation with the chatbot. It says which model the chatbot runs on, and whether that model's provider can read the conversation. A goal the chatbot submitted shows its result as a card when it ends.
- **New goal:** enter a goal directly, for a pack, or under an open root.
- **Log:** every event, and from any event, its causes and its effects.
- **Replays:** chat replays, to compare models.
- **Phones:** pair a phone. "Add a phone", a name, and once `byleave` has signed the pairing the page shows a QR code and a link, valid for 10 minutes, that open the dashboard on the phone over your private network. The phone reads, enters goals, engages the kill switch and chats, and decides nothing; "Remove" takes it out at once. This needs the network dashboard running: see [`CHAT_SETUP.md`](docs/CHAT_SETUP.md), "The phone and the private network".

Text a model or the outside world wrote is always shown as text: it cannot draw a button or a card.

## 7. Deciding

An action at or above its class threshold (2 unless a pack sets less) waits for you, as a card on the dashboard and in `byleave escalations`. You approve it, reject it, or stop its goal.

**Enrol your desktop once,** so that your decisions are signed with Windows Hello and nothing running as you can approve anything without you there. From a terminal run as administrator, with the kernel running:

```powershell
byleave device --data C:\byleave\data enrol desktop
```

From then on, choosing an option on a card opens `byleave` in a window of its own. It shows what you are deciding, then Windows Hello asks. Until a device is enrolled, class 3 actions are rejected. The steps, and what to check before you enrol, are in [`CHAT_SETUP.md`](docs/CHAT_SETUP.md), "Signed approvals".

**An unanswered card does not wait forever.** After 4 hours an action is rejected and its task fails, so that nothing runs once you have stopped looking (D-109). If you check in less often, set a longer wait in the configuration, in seconds:

```json
"deadlines": { "escalation_s": 86400 }
```

**The kill switch** stops every action at once, and nothing runs until you release it: `byleave kill --data C:\byleave\data --reason "..."`, or the button on the dashboard. The chatbot can engage it too, never release it. Releasing it is a decision, signed like the others.

## 8. Leaving it running

The kernel is meant to run all the time. Its state is rebuilt from its log, so after any stop, a crash or a restart included, it picks up pending work where it was.

- **Start it when you sign in.** Save a start script as `C:\byleave\start.ps1`, with your own paths. Leave out the model server's lines if you use a hosted model, or Ollama as a service (section 3):

  ```powershell
  $bin = 'C:\byleave\by-your-leave\target\release'
  # The model server first, so that it has loaded the model when the kernel calls it.
  Start-Process -WindowStyle Minimized 'C:\llama.cpp\llama-server.exe' `
    -ArgumentList '-m','C:\models\model.gguf','-ngl','99','-c','8192','--host','127.0.0.1','--port','8080'
  Start-Sleep -Seconds 30
  Start-Process -WindowStyle Minimized "$bin\byleave.exe" `
    -ArgumentList 'run','--data','C:\byleave\data','--config','C:\byleave\config.json'
  ```

  Then register a task that runs it at sign-in, in PowerShell as yourself:

  ```powershell
  $action   = New-ScheduledTaskAction -Execute powershell.exe `
    -Argument '-NoProfile -WindowStyle Hidden -ExecutionPolicy RemoteSigned -File C:\byleave\start.ps1'
  $trigger  = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
  $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
  Register-ScheduledTask -TaskName 'By Your Leave' -Action $action -Trigger $trigger -Settings $settings
  ```

  The kernel and the model server each run in a minimized console window; closing the kernel's window stops it. They run as you, in your session, so Windows Hello and Docker Desktop work as they do at the desk. Do not set the task to run whether you are signed in or not: the kernel has not been tested that way, and Docker Desktop's engine is not there without you.
- **Keep the machine awake** on mains power: `powercfg /change standby-timeout-ac 0`.
- **Set the limits for when you are away.** The day's budgets hold for every pack together: $10 of model spend, 400 model calls and 400 actions per UTC day, until you change them. For example: `byleave policy --data C:\byleave\data set budget.day.spend_micros 5000000 --global`.
- **Check on it** with `byleave status`, the dashboard, or `byleave watch --data C:\byleave\data`, which prints events as they happen.

## Everyday commands

Every command takes `--data` for the data folder. `byleave` with no arguments lists them all.

| Command | What it does |
|---|---|
| `byleave run --config FILE` | starts the kernel |
| `byleave status` | packs, adapters, the day's use, what waits for you |
| `byleave submit [--pack NAME] TEXT` | submits a goal |
| `byleave escalations` / `byleave answer ID ANSWER` | what waits for you, and your answer |
| `byleave result GOAL` / `byleave tree GOAL` / `byleave events --goal ID` | a goal's result, its tree, its events |
| `byleave cancel GOAL --reason TEXT` | cancels a goal and the goals beneath it |
| `byleave kill --reason TEXT` / `byleave release --reason TEXT` | the kill switch |
| `byleave policy [set KEY VALUE] [--pack NAME \| --global]` | reads or changes a limit |
| `byleave pack [load NAME \| remove NAME]` | the packs loaded |
| `byleave dashboard` | the dashboard, in your browser |
| `byleave verify` | checks the log's chain and every signature |

## Known limitations

The agents are sandboxed; you are not. These are the limits that matter most in use. The full list is in [`ARCHITECTURE.md`](docs/ARCHITECTURE.md), section 13.

- **The kernel runs as your own account** (D-69). The agents cannot reach the log or the credentials, but any other program running as you can. Such a program can:
  - write the data folder, and so rewrite the log. The hash chain shows a rewrite of anything before the last decision you signed. It does not show a rewrite of what came after it, or a log cut short.
  - read the credentials stored for your account, the model keys among them;
  - ask Windows Hello to sign. The prompt asks only whether you are there, not what is being signed, so answer a prompt only for a command you started yourself.
- **An agent can see your screen** (D-44). Windows lets any AppContainer open your desktop and copy what is on it. The agents' own windows stay off your screen and the clipboard is closed to them, but this route stays open, and the sandbox's self-test reports it as a known limit. Tools that run code a role wrote run in the tool sandbox, which has no such route.
- **git still runs a repository's filter, merge and diff drivers** (D-76). Every git command on a project turns off the repository's hooks and the settings that start a program, but not the drivers that `.gitattributes` names and the repository's own configuration defines. An agent cannot define one, since no tool writes into `.git` for it. Anyone else who can write the project's `.git` can, and today that is only you.
- **Adapters are trusted, not contained** (D-77). Tool and model adapters run as you, outside every sandbox, with your files and network. Each declares the network destinations it reaches, and `byleave status` shows them, but nothing enforces the declaration. Install only adapters you would run yourself.
- **Sandboxed tools need Docker Desktop, signed in.** Docker Desktop's engine runs only while you are signed in. Without it, a sandboxed action is held for you to retry or stop, and everything else keeps running (D-71).
- **Hardened mode is designed, not built** (P-25). It would run the kernel as a Windows service under an account of its own, so that programs running as you can no longer reach the log or the credentials, and it would close the screen route. Two spikes showed that it works. It is postponed, and the default installation stays as above. See [`ROADMAP.md`](docs/ROADMAP.md), "Possible improvements".

## Documents

The design is in `docs/`:
- [`REQUIREMENTS.md`](docs/REQUIREMENTS.md): what it must do, with an ID for each requirement;
- [`ARCHITECTURE.md`](docs/ARCHITECTURE.md): how it is put together;
- [`ROADMAP.md`](docs/ROADMAP.md): the milestones and their exit criteria;
- [`DECISIONS.md`](docs/DECISIONS.md): what is settled, what is proposed and what is open;
- [`PACKS.md`](docs/PACKS.md): how to write a pack;
- [`CHAT_SETUP.md`](docs/CHAT_SETUP.md): chatting from Claude Code, signed approvals, sensitive packs, comparing chat models, and the phone and the private network;
- [`AGENTS.md`](docs/AGENTS.md): the rules for the coding agent that builds it.

To report a vulnerability, see [`SECURITY.md`](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
