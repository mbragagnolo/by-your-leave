# Moving an installation from Prospero to By Your Leave

The project was renamed By Your Leave in D-72. `v0.12.1` was the last release under the first name, Prospero. This guide moves an installation made under that name, on Windows. It takes about ten minutes, and two of its steps need a terminal run as administrator.

## What changes and what does not

**Stays as it is:**
- **The data folder.** Leave it where it is. Its path names its pipes and its devices' keys, through a hash.
- **The log.** No event is rewritten. `byleave verify` checks a log written by Prospero, its chain and its signatures, as before.
- **Owner devices.** A device enrolled with Windows Hello under Prospero needs no new enrolment. Windows cannot rename a Hello key, so By Your Leave looks for the key under the name it was made with, `prospero-<hash>-<device>`. A device enrolled from now on gets a `byleave-` name.
- **Protocol versions** and the human channel's requests.

**Changes:**

| What | Prospero | By Your Leave |
|---|---|---|
| Command and programs | `prospero.exe`, `prospero-agent.exe`, `prospero-mcp.exe`, `prospero-model-*.exe`, `prospero-tool-*.exe` | `byleave.exe`, `byleave-agent.exe`, `byleave-mcp.exe`, `byleave-model-*.exe`, `byleave-tool-*.exe` |
| Human channel | `\\.\pipe\prospero-<hash>` | `\\.\pipe\byleave-<hash>` |
| Client channel | `\\.\pipe\prospero-<hash>-clients` | `\\.\pipe\byleave-<hash>-clients` |
| Agent sandbox profile | `prospero.agent` | `byleave.agent` |
| Stored credentials | `prospero/<name>` | `byleave/<name>` |
| Claude Code adapter's home | `%LOCALAPPDATA%\prospero\claude-code` | `%LOCALAPPDATA%\byleave\claude-code` |
| Tool sandbox | label `prospero.kernel`, volumes `prospero-<tag>-…` | label `byleave.kernel`, volumes `byleave-<tag>-…` |
| Project lock | `.git\prospero-project.lock` | `.git\byleave-project.lock` |

## Steps

1. **Stop everything that runs under the old name:** the kernel (`prospero run`), any Claude Code session using `prospero-mcp`, and any scheduled task that starts either.

2. **Install the By Your Leave programs.** Build them (`cargo build --release`) and put them where the Prospero ones were, or anywhere else. The old programs can stay until you are done.

3. **See what the migration would do.** Nothing changes yet:

   ```
   byleave-migrate --data D:\prospero\data --config D:\prospero\prospero.json
   ```

   It refuses while a kernel of either name is running. It shows:
   - each enrolled device, and whether its key is found. A log no kernel has opened since an older store format (before v0.10) cannot be read yet: the step says so and the others go on. It only reports, and the key is found under its old name either way, so carry on; run the dry run again after the kernel's first start if you want the list;
   - the stored credentials it would move;
   - the Claude Code adapter's home it would move;
   - the old sandbox profile it would delete;
   - this kernel's old Docker volumes;
   - each line of the configuration that still names Prospero: a credential, a program, or the Claude Code adapter's old home. A folder of yours whose name only contains the word, such as a clone named after the project, did not change and is not listed.

4. **Apply it**, in an ordinary terminal, as the owner:

   ```
   byleave-migrate --data D:\prospero\data --config D:\prospero\prospero.json --apply
   ```

   - **Credentials.** Each one is copied to its new name, read back and compared, and only then deleted. The secret is never shown. A credential whose new name is already taken is left as it is, and the output says so.
   - **Docker volumes.** Add `--remove-old-volumes` to delete this kernel's old ones as well. They hold working clones only: each project's own repository is the authority, and By Your Leave makes new clones.

5. **Install the agent sandbox's network block for the new profile**, in a terminal run as administrator:

   ```
   byleave sandbox install
   ```

   It blocks the network for `byleave.agent`. Prospero's block, for `prospero.agent`, has identifiers of its own and stays, so the old kernel is not left open while you move. Without this step the new kernel refuses to start: its self-test finds the network open.

6. **Edit the configuration** at the lines step 3 listed:
   - adapter commands `prospero-model-…` become `byleave-model-…`;
   - an `api_key_credential` of `prospero/…` becomes `byleave/…`;
   - a Claude Code binding whose settings name a `home` keeps that folder.

   You may rename the file itself too: the command takes it from `--config`.

7. **Register the MCP server again**, as each client account (`CHAT_SETUP.md`), in Claude Code:

   ```
   claude mcp remove prospero
   claude mcp add byleave -- "C:\Program Files\By Your Leave\byleave-mcp.exe" --pipe "\\.\pipe\byleave-<hash>-clients"
   ```

   `byleave-migrate` prints the exact pipe. `byleave run` prints it too, when the configuration names clients.

8. **Check**, then start:

   ```
   byleave sandbox check --data D:\prospero\data
   byleave verify --data D:\prospero\data
   byleave run --data D:\prospero\data --config D:\prospero\prospero.json
   ```

   With a device enrolled, sign one harmless change, such as setting a policy to its current value. Windows Hello should ask as before.

9. **Tidy up**, when nothing old runs any more:
   - delete the Prospero programs;
   - in a terminal run as administrator, `byleave sandbox remove-old`: it removes the network block Prospero installed;
   - delete each project's `.git\prospero-project.lock`;
   - point shortcuts and scripts at `byleave`.

## Going back

The old programs still read the same data folder and log. To go back:
- if you ran `byleave sandbox remove-old`, run `prospero sandbox install` as administrator;
- move the credentials back by hand;
- register `prospero-mcp` again in each client account.

Events By Your Leave logged meanwhile stay in the log. Prospero `v0.12.1` was never tried on a log holding the event types added since it, such as `tool_sandbox.changed`, so try it on a copy first.
