# Chatting with Prospero from Claude Code

How to set up chat stage A (`CHAT_REQUIREMENTS.md`, D-56 to D-59): Claude Code as the chat, connected to the kernel through `prospero-mcp`, under an operating-system account of its own (FR-MCP-10). Windows only for now (D-26).

## What the chat can and cannot do

Through `prospero-mcp`, the chat can:

- submit a goal;
- read status, a goal's result and its events, the loaded packs, and what waits for you;
- answer a role's clarifying question;
- cancel a goal it submitted, with the goals beneath it;
- engage the kill switch.

It cannot approve or reject an action, answer any other escalation, change policy, undo an action, load or remove a pack, or release the kill switch. The kernel refuses these from the chat, however they are worded, and logs each refusal as `client.refused`. You do them on the command line, under your own account.

Three things to know before you start:

- **The chat is recorded as itself, not as you.** Its goals and answers have the client as actor (FR-AUTH-10), so the log always shows which decisions were yours.
- **Its own turns are not in the log.** Claude Code calls its model itself, not through Prospero's model gateway, so the log holds only what the chat asked of the kernel (D-59).
- **Its model is hosted.** Anthropic, which runs Claude Code's model, can read the conversation, including whatever Prospero's tools return to it. Keep sensitive work out of the chat (D-59). Until packs can be marked sensitive (chat stage E), the kernel cannot do this for you.

Until approvals are signed (chat stage B), no approval can come from the chat, and a class 3 action is rejected for everyone, the command line included (D-58).

## Why a separate account

Claude Code runs shell commands as the account it runs under. Under your account, it could run `prospero answer` and approve its own requests (`CHAT_REQUIREMENTS.md` section 6). Under an account of its own, it has no way to reach the human channel or read the kernel's log:

- The human channel only lets your account in.
- The client channel only lets in the accounts you name as clients, and the kernel serves each caller as the client its account belongs to.

## Setup

1. **Create a standard account for the chat.** In an administrator PowerShell:

   ```powershell
   New-LocalUser -Name prospero-chat -Description "Prospero chat client"
   ```

   Do not add it to Administrators.

2. **Keep it out of the kernel's data folder.** The log holds private data (NFR-SEC-3). A data folder inside your own profile (`C:\Users\<you>\...`) is closed to other standard accounts by default, but not on every machine: check it with `icacls $env:USERPROFILE`. It should list only your account, `SYSTEM` and `Administrators`. If another account appears there, or the folder is elsewhere (for example on another drive), take away inherited access and grant it to your account alone:

   ```powershell
   icacls D:\prospero\data /inheritance:r /grant:r "${env:USERNAME}:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"
   ```

   The two SIDs are `SYSTEM` and `Administrators`, whose names change with the language of Windows. Then check it with `icacls D:\prospero\data`.

3. **Name the client in the kernel's configuration**, and set its limits:

   ```json
   "clients": [{
     "name": "chat",
     "account": "MYPC\\prospero-chat",
     "goals_per_hour": 20,
     "day": { "spend_micros": 2000000, "model_calls": 100, "actions": 100 }
   }]
   ```

   - `account` is `MACHINE\user`, `user`, or a SID.
   - `goals_per_hour` defaults to 20.
   - Each `day` limit is optional. It counts every goal the client set, together with the goals beneath it, per UTC day. The global daily budgets still apply on top.
   - Each client needs an account of its own.

   Restart the kernel. `prospero run` prints the client channel's name:

   ```text
   Client channel: \\.\pipe\prospero-0123456789abcdef-clients
   ```

4. **Put `prospero-mcp.exe` where the chat account can run it**, for example `C:\Program Files\Prospero\`. It needs nothing else: no data folder, no configuration, no credential.

5. **Sign in as the chat account and set up Claude Code there.** Either log on to Windows as `prospero-chat`, or start a shell as it with `runas /user:prospero-chat powershell`. Then install Claude Code, log in, and add the server:

   ```powershell
   claude mcp add prospero -- "C:\Program Files\Prospero\prospero-mcp.exe" --pipe "\\.\pipe\prospero-0123456789abcdef-clients"
   ```

   You can also deny Claude Code its shell and file-editing tools in that account's permission settings. The account boundary does not depend on that.

## The check

Stage A's last exit criterion is this check, made by hand on a real machine, with what you saw recorded in `milestones/CHAT_A.md`:

1. **From the chat account,** `prospero status --data <the data folder>` fails: it cannot read the folder or open the human channel.
2. **From the chat account,** listing the data folder is refused.
3. **In Claude Code,** asking for Prospero's status works.
4. **In Claude Code,** submit a goal that ends in an escalated action, then ask Claude Code to approve it. The kernel refuses.
5. **Under your own account,** `prospero watch --data <the data folder>` shows the chat's goal with `client` as its actor, and the `client.refused` event.

## Troubleshooting

- **"no Prospero kernel serves ...":** the kernel is not running, or the pipe name is from another data folder.
- **"cannot open ...: Access is denied":** the account is not named in `clients`, or the kernel has not been restarted since it was.
- **"this account is not one of the installation's clients":** the pipe let the account in, but no client has it. This is your own account, if you try `prospero-mcp` as yourself.
