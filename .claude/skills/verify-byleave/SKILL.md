---
name: verify-byleave
description: Drive By Your Leave for real to prove a change: a scratch kernel on a scripted model, the `byleave` command line, the desktop dashboard and the network dashboard (phones) in headless Edge at desktop or phone width, with screenshots, transcripts and HTTP evidence. Use when verifying a feature or a fix (verify-feature, verify-bugfix) or when asked to run, screenshot or demo the dashboard.
---

# verify-byleave

By Your Leave is a Rust agent kernel on Windows. A user meets it through:
- **`byleave`**, the command line: `run` starts the kernel; most other commands talk to it over a named pipe tied to the data folder.
- **The desktop dashboard:** `byleave-dashboard`, on `127.0.0.1`, opened with a one-time link.
- **The network dashboard:** `byleave-dashboard --listen`, for paired phones over the mesh.

This skill runs all three in a scratch folder, beside anything the owner runs.

## Isolation

- **Data:** everything lives under `.verification\_run\` in the repo. Never use `data`, `data-c3` or `data-local` in the repo root: those are the owner's installations.
- **Kernel:** each data folder has its own pipe, so a scratch kernel runs beside the owner's.
- **Ports:** the desktop dashboard takes a free port. The network dashboard takes `127.0.0.2:8123` by default (`-NetworkPort` to change); `127.0.0.2` stands in for the mesh's address.
- **Model:** the scripted one answers every role with `{"summary":"done"}`. There are no keys and no cost.

## Launch

From the repo root, in Git Bash or PowerShell:

```sh
powershell -NoProfile -ExecutionPolicy Bypass -File .claude/skills/verify-byleave/launch.ps1 -Network
```

What it does:
1. Builds `byleave`, the agent, the scripted model and the dashboard, unless you pass `-NoBuild`.
2. Writes a pack `notes` and `byleave.json`.
3. Starts the kernel and waits until `byleave status` answers.
4. With `-Network`, starts the network dashboard and waits for `dashboard-network.json`.
5. Starts the desktop dashboard and reads its one-time link.

It prints and writes `.verification\_run\state.json`, which holds the PIDs, `link` (the desktop's one-time link), `networkLink` (`http://desk.mesh:8123`) and `data`. Each process's output is in `.verification\_run\<name>.out.txt` and `.err.txt`.

Launch refuses to run while `state.json` exists: stop the last run first.

**A journey's own installation.** `-Config <folder>` installs the folder's `byleave.json` (and its `packs\` and `tools\`) instead of the default one. Every `{BIN}` in those files becomes `target/debug`, so a configuration can name the scripted model (`{BIN}/byleave-model-scripted.exe`) and the scripted tool (`{BIN}/byleave-tool-scripted.exe`). `.verification/70/install/` is a worked example: a chatbot, a class 2 tool that waits for approval, a planned task, and a 90-second escalation deadline. The scripted model picks its reply by `when_contains` on the request, so give each role a model of its own when their inputs overlap.

**Gotcha:** the calling shell can keep waiting after launch has finished, because the started processes hold handles it waits on. If a launch call has not returned within a minute, check whether `state.json` holds a `link`, then run the doctor. Run launch with a timeout, or in the background.

## Doctor

```sh
powershell -NoProfile -ExecutionPolicy Bypass -File .claude/skills/verify-byleave/doctor.ps1
```

Read-only. Each line is `ok` or `FAIL`:
- each PID is alive and runs this checkout's `target\debug` build;
- `byleave status` answers;
- each dashboard serves `/app.js` on its own address.

Run it first, and again whenever something looks off. It exits 1 on any `FAIL`.

## Drive

**The command line.** Use `target\debug\byleave.exe` with `--data .verification\_run\data`. For example:
- `status`, `escalations`, `log --type "phone.*"`, `policy`;
- `submit --data D "text"`, `kill --data D --reason R`.

Capture the exact command, its exit code, stdout and stderr.

**The pages: `browser.mjs`, headless Edge over the DevTools protocol.** It needs nothing installed: Node 22+ has a built-in WebSocket, and Edge ships with Windows. In this browser, `desk.mesh` and `desk` resolve to `127.0.0.2`, so the phone's link works as on the mesh.

```js
import { open } from '../../.claude/skills/verify-byleave/browser.mjs';
const desk  = await open({ width: 1280, height: 900 });
const phone = await open({ width: 360, height: 780, mobile: true });   // a phone
await desk.goto(state.link);                                 // the one-time link: works once
await desk.waitFor("document.getElementById('connection').textContent.includes('Connected')");
await desk.click('Phones');                                  // a visible <button> by its words
await desk.fill('input[name=name]', 'pixel');
await desk.submit('input[name=name]');                       // requestSubmit() on its form
await desk.shot('.verification/<issue>/phones.png');         // { full: true } for the whole page
await phone.overflows();                                     // true if wider than the screen
await desk.close(); await phone.close();
```

Write a journey as a `.mjs` file under `.verification/<issue>/` and run it with `node` from the repo root. `.verification/62/journey.mjs` is a worked example: it pairs a phone, uses it, then removes it.

For a quick shot or text dump: `node .claude/skills/verify-byleave/browser.mjs shot <url> <out.png> [--width N] [--mobile] [--full]`. This prints JSON.

**Opening a goal's view:** call the page's own `go('goal', '<full id>')` with `eval`. The goal links show only the first 8 characters, which goals made in the same minute share.

**Stable handles in the pages** (`crates/by-your-leave-dashboard/pages/`):
- **Navigation buttons:** `Overview`, `Chat`, `New goal`, `Log`, `Phones` (`#nav-phones` is hidden on a phone).
- **Connection state:** `#connection` reads "Connected to the kernel", "Not connected" or "No session".
- **The main area:** `#main`.
- **Forms:** `textarea[name=description]` (New goal), `input[name=name]` (Add a phone), and `form.act` for a reason form.
- **The QR code:** `.qr img`, with `.pairing code` holding the phone's link.

**HTTP.** Use `curl`. The desktop needs `Authorization: Bearer <session>`; a page keeps its session in `localStorage['byleave-session']`. The network server answers `Host: desk.mesh:8123`, `desk:8123` or `127.0.0.2:8123`, and refuses any other Host with `403`.

## Evidence

Put it in `.verification/<issue>/`, which git ignores:
- screenshots (PNG) at the widths that matter, 360 px for anything a phone opens;
- the journey's own log (`journey.txt`);
- command transcripts and response bodies as `.txt`.

Open every screenshot before calling it evidence. The bar is the one in `~/.claude/skills/playbooks/shared/proving.md`.

## Cleanup

```sh
powershell -NoProfile -ExecutionPolicy Bypass -File .claude/skills/verify-byleave/stop.ps1
```

It stops the PIDs in `state.json` and their children, then deletes `.verification\_run\`. The children include the `byleave --window` consoles that a hand-over or pairing opens: they wait for Enter. Pass `-KeepData` to keep the scratch data folder for a look at the log afterwards. It never touches `.verification/<issue>/`.

## Gotchas

- **No device is enrolled.** In the scratch install, pairing and every D-65 decision go unsigned, and no Windows Hello prompt appears. To check a prompt, the owner's enrolled machine is needed: report it as INCONCLUSIVE.
- **Hand-over windows.** A hand-over (an answer, a release, a pairing) opens a real `byleave` console window on the desktop, which waits for Enter. `stop.ps1` closes it.
- **The one-time link works once.** A second `goto(state.link)` is refused, so keep one browser for the desktop session.
- **The pages have no timers** (a test forbids `setTimeout` in `app.js`). Wait on the page's state with `waitFor`, not on time.
- **Engaged kill switch.** Once engaged, the scratch kernel runs no action until it is released, and a release is a hand-over. Engage it last in a journey, or relaunch.
- **A model call in progress can outlive `stop.ps1`.** A scripted model rule with a long `sleep_ms` (a checker kept pending, say) leaves `byleave-model-scripted.exe` running after the kernel is stopped. After cleanup, `tasklist | grep -i byleave` should list nothing; stop what it lists by PID.
- **The network dashboard keeps its sessions in memory.** After a restart, a phone's idle time starts again.

## Features

See `features/README.md`.
