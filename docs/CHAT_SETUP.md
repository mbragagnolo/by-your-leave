# Chatting with By Your Leave from Claude Code

How to set up chat stage A (`CHAT_REQUIREMENTS.md`, D-56 to D-59): Claude Code as the chat, connected to the kernel through `byleave-mcp`, under an operating-system account of its own (FR-MCP-10). Windows only for now (D-26).

## What the chat can and cannot do

Through `byleave-mcp`, the chat can:

- submit a goal;
- read status, a goal's result and its events, the loaded packs, and what waits for you;
- answer a role's clarifying question;
- cancel a goal it submitted, with the goals beneath it;
- open a root goal that stays open, for work that spans several goals or sessions, file goals under it, and close it (D-80). A later session finds it in `status`. It has the installation's default budgets; only you set others, and only you reopen a closed one;
- engage the kill switch.

It cannot approve or reject an action, answer any other escalation, change policy, undo an action, load or remove a pack, or release the kill switch. The kernel refuses these from the chat, however they are worded, and logs each refusal as `client.refused`. You do them on the command line, under your own account.

Three things to know before you start:

- **The chat is recorded as itself, not as you.** Its goals and answers have the client as actor (FR-AUTH-10), so the log always shows which decisions were yours.
- **Its own turns are not in the log.** Claude Code calls its model itself, not through By Your Leave's model gateway, so the log holds only what the chat asked of the kernel (D-59).
- **Its model is hosted.** Anthropic, which runs Claude Code's model, can read the conversation, including whatever By Your Leave's tools return to it (D-59). For work it should not see, mark the pack sensitive: see "Sensitive packs" below.

## Sensitive packs

A pack you mark sensitive keeps its content from every hosted model, the chat's included (D-108). The chat can still submit its goals. It reads only each goal's id, pack, description and status, marked `withheld`, and never its result, its failure reason, its events or what its questions quote. You read all of it on the dashboard and on the command line.

1. **Mark the pack** in the installation's configuration:

   ```json
   "sensitive_packs": ["health"]
   ```

2. **Bind each of its roles to a local model**: one whose adapter declares a `network` of loopback or mesh addresses only, such as a llama.cpp server on this machine (`docs/PACKS.md`, "Sensitive packs"). The kernel refuses to start while a role of a sensitive pack is bound to a hosted model, and says which role and which binding.

3. **Restart the kernel**, and check `byleave status`: the pack's line says `sensitive`, and each model adapter says `local` or `hosted`.

The dashboard's own chatbot follows the same rule. On a hosted model, it is told only that a sensitive goal ended. On a local one, it is told the result.

Until approvals are signed (chat stage B), no approval can come from the chat, and a class 3 action is rejected for everyone, the command line included (D-58).

## Comparing chat models

Before you move the chatbot to another model, you can replay your own recent conversation against it and read the replies side by side (FR-BOT-4):

```
byleave replay --chat --since 2026-12-07 --model qwen --model gemma --data DIR
```

- **The window:** `--since` and `--until` are days, `YYYY-MM-DD`, in UTC, both included. Without `--until`, the window runs to now.
- **The candidates:** name each model binding with its own `--model`. Every chatbot turn in the window is replayed against each one, one replay at a time.
- **Before it starts**, the command says how many turns it will replay and about how many model calls that is. The calls count toward the day's spend.
- **Sensitive content:** a turn that held sensitive content is left out for a hosted candidate, and counted as left out. A local candidate is sent it (D-108).
- **The limit:** `--limit N` keeps the earliest N turns, 50 by default, and says how many it left.
- **Nothing is done:** a replayed reply that asks for a goal or answers a question is shown, not carried out. The log gains only one `replay.finished` per replay.
- **Reading a run:** each candidate's totals are printed when the run ends. The dashboard's **Replays** view shows every run, and each turn's recorded reply beside each candidate's. `byleave replays --data DIR --runs` lists the runs, and `--run ID` prints one turn by turn.
- **Stopping:** stopping the command leaves the run going in the kernel. The kill switch stops it.

## Why a separate account

Claude Code runs shell commands as the account it runs under. Under your account, it could run `byleave answer` and approve its own requests (`CHAT_REQUIREMENTS.md` section 6). Under an account of its own, it has no way to reach the human channel or read the kernel's log:

- The human channel only lets your account in.
- The client channel only lets in the accounts you name as clients, and the kernel serves each caller as the client its account belongs to.

## Setup

1. **Create a standard account for the chat.** In an administrator PowerShell:

   ```powershell
   New-LocalUser -Name byleave-chat -Description "By Your Leave chat client"
   ```

   Do not add it to Administrators.

2. **Keep it out of the kernel's data folder.** The log holds private data (NFR-SEC-3). From M8 the kernel closes its data folder itself at every start: only your account, `SYSTEM` and `Administrators` keep access, wherever the folder is. Check it with `icacls D:\byleave\data`; the names of the last two change with the language of Windows. Before M8, a folder inside your profile was closed to other standard accounts by default, but not on every machine; `icacls $env:USERPROFILE` shows who else can read your profile.

3. **Name the client in the kernel's configuration**, and set its limits:

   ```json
   "clients": [{
     "name": "chat",
     "account": "MYPC\\byleave-chat",
     "goals_per_hour": 20,
     "day": { "spend_micros": 2000000, "model_calls": 100, "actions": 100 }
   }]
   ```

   - `account` is `MACHINE\user`, `user`, or a SID.
   - `goals_per_hour` defaults to 20.
   - Each `day` limit is optional. It counts every goal the client set, together with the goals beneath it, per UTC day. The global daily budgets still apply on top.
   - Each client needs an account of its own.

   Restart the kernel. `byleave run` prints the client channel's name:

   ```text
   Client channel: \\.\pipe\byleave-0123456789abcdef-clients
   ```

4. **Put `byleave-mcp.exe` where the chat account can run it**, for example `C:\Program Files\By Your Leave\`. It needs nothing else: no data folder, no configuration, no credential.

5. **Sign in as the chat account and set up Claude Code there.** Either log on to Windows as `byleave-chat`, or start a shell as it with `runas /user:byleave-chat powershell`. Then install Claude Code, log in, and add the server:

   ```powershell
   claude mcp add byleave -- "C:\Program Files\By Your Leave\byleave-mcp.exe" --pipe "\\.\pipe\byleave-0123456789abcdef-clients"
   ```

   You can also deny Claude Code its shell and file-editing tools in that account's permission settings. The account boundary does not depend on that.

## The check

Stage A's last exit criterion is this check, made by hand on a real machine, with what you saw recorded in `milestones/CHAT_A.md`:

1. **From the chat account,** `byleave status --data <the data folder>` fails: it cannot read the folder or open the human channel.
2. **From the chat account,** listing the data folder is refused.
3. **In Claude Code,** asking for By Your Leave's status works.
4. **In Claude Code,** submit a goal that ends in an escalated action, then ask Claude Code to approve it. The kernel refuses.
5. **Under your own account,** `byleave watch --data <the data folder>` shows the chat's goal with `client` as its actor, and the `client.refused` event.

## Signed approvals (stage B)

From stage B, the decisions are signed by an owner device: your desktop, through Windows Hello (D-64). Until a device is enrolled, nothing changes, and class 3 actions are still rejected (D-58). Once one is, every command that decides something needs its signature (D-65), and a process running as you can no longer approve anything without you there.

1. **Set up Windows Hello** for your account, if it is not already: Settings, Accounts, Sign-in options, PIN (Windows Hello). A fingerprint reader or a face camera works too, if the machine has one.

2. **Check that Windows asks before it elevates.** The first device is enrolled from a terminal run as administrator, and the kernel takes the elevation prompt as proof that you are at the machine (D-67). That holds only if User Account Control asks, on the secure desktop. These are the defaults; check them:

   ```powershell
   Get-ItemProperty HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System |
     Select-Object EnableLUA, ConsentPromptBehaviorAdmin, PromptOnSecureDesktop
   ```

   `EnableLUA` must be 1 and `ConsentPromptBehaviorAdmin` must not be 0. `PromptOnSecureDesktop` must be 1, unless `ConsentPromptBehaviorAdmin` is 1 or 2, which always use the secure desktop. Otherwise the kernel refuses the enrolment and says why.

3. **Enrol your desktop.** With the kernel running, open a terminal as administrator, and run:

   ```powershell
   byleave device --data D:\byleave\data enrol desktop
   ```

   Windows Hello asks twice: once to make the key, and once to sign its enrolment. The key stays in the TPM; the kernel keeps only its public part. `byleave device --data D:\byleave\data` lists the devices.

4. **From now on, decisions are signed.** Approving or rejecting an action, answering a review, a failed task or a budget hold, changing policy, undo, loading or removing a pack, releasing the kill switch, and deciding a knowledge update: for each, `byleave` shows what the kernel prepared (the tool, its arguments, its class and its pack, for an action), then Windows Hello asks you. The prompt itself does not show what you are signing: answer one only for a command you started yourself. Run these from an ordinary terminal; only enrolment and recovery need an administrator one. Reopening a closed root, setting a root's budget, and opening one with budgets of its own are signed too. What decides nothing stays unsigned: reading, submitting and cancelling goals, opening a root with the default budgets and closing one, answering a role's question, engaging the kill switch, and withdrawing a delayed approval.

5. **Class 3 actions now escalate,** and wait 10 minutes after you sign their approval (D-68). Until then you can withdraw it:

   ```powershell
   byleave withdraw --data D:\byleave\data ACTION --reason "on second thought"
   ```

   A pack whose class 3 actions cannot wait can have a shorter delay, down to 0. Changing it is a signed policy change:

   ```powershell
   byleave policy --data D:\byleave\data set class3.delay_seconds 0 --pack finance
   ```

   A signature is valid for 5 minutes after the kernel prepares it. `byleave policy --data D:\byleave\data set signing.challenge_seconds 120 --global` changes that.

6. **If the key is lost** (a reset PIN, a new TPM, a new machine), recover at the kernel's machine, from a terminal run as administrator:

   ```powershell
   byleave device --data D:\byleave\data enrol desktop-2 --recover
   ```

   It revokes every device and enrols the new one. The last device cannot be revoked on its own: signing cannot be turned off.

### The check

Stage B's last exit criterion is this check, made by hand, with what you saw recorded in `milestones/CHAT_B.md`:

1. **Without elevation,** `byleave device --data DIR enrol desktop` is refused, and says why.
2. **From a terminal run as administrator,** it works, with two Windows Hello prompts. `byleave device` lists `desktop`.
3. **From an ordinary terminal,** submit a goal that ends in an escalated action, and `byleave answer ... approve`. `byleave` shows the action and Windows Hello asks. Cancel the prompt: nothing is approved. Answer it: the action runs.
4. **From a task with no one at the keyboard,** for example one Task Scheduler runs as you whether you are signed in or not, `byleave answer ... approve` waits at a prompt no one answers, and nothing is approved. The prompt still appears on your screen: leave it. The same request sent on the pipe without a signature is refused and logged as `authority.refused`.
5. `byleave verify --data DIR` reports the signatures it checked.

## Troubleshooting

- **"no By Your Leave kernel serves ...":** the kernel is not running, or the pipe name is from another data folder.
- **"cannot open ...: Access is denied":** the account is not named in `clients`, or the kernel has not been restarted since it was.
- **"this account is not one of the installation's clients":** the pipe let the account in, but no client has it. This is your own account, if you try `byleave-mcp` as yourself.
- **"... must be signed by an enrolled device":** a device is enrolled, and this machine has none of their keys, or the command came from something other than `byleave`.
- **"Windows Hello is not set up for this account":** set up a PIN (step 1 of the stage B setup).
- **"the first device, and a recovery, are enrolled only from an elevated `byleave`":** run the terminal as administrator.
- **"User Account Control elevates without asking":** see step 2 of the stage B setup.
