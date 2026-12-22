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

## The phone and the private network (stage C part 4)

The dashboard reaches your phone over a private network of your own, a mesh, and nowhere else (D-103 to D-106). The parts:

- **Headscale**, the mesh's coordination server, with its own relay, on a small server you rent.
- **The Tailscale client** on the desktop and on the phone.
- **A second dashboard server** on the desktop, listening only on its mesh address.

Nothing at home is open to the internet. Follow the steps once, in order. Every name, address and key below is a placeholder: put in your own, and keep them out of anything you share.

| Placeholder | What it is |
|---|---|
| `headscale.example.net` | The rented server's public name, pointing at its address. |
| `mesh.internal` | The mesh's own domain. It must not contain the server's name. |
| `desk` | The desktop's name on the mesh. Its full name is `desk.mesh.internal`. |
| `100.64.0.7` | The desktop's mesh address, from `tailscale ip -4`. |
| `8123` | The network dashboard's port. |
| `D:\byleave\data` | The kernel's data folder. |

### 1. Headscale on the rented server

Any small Linux server with a public IPv4 address will do. The commands are for Debian or Ubuntu.

1. **Open only what Headscale needs:**
   - 443/TCP, for the clients and the relay;
   - 80/TCP, for its certificate;
   - 3478/UDP, for STUN;
   - your SSH port.

   ```sh
   sudo ufw allow 22/tcp && sudo ufw allow 80/tcp && sudo ufw allow 443/tcp && sudo ufw allow 3478/udp
   sudo ufw enable
   ```

   `ufw` may not be on a fresh server image: `sudo apt install ufw unattended-upgrades` first.

2. **Install Headscale** from the `.deb` on its latest stable release (github.com/juanfont/headscale/releases, not an alpha, beta or rc), checking the file against the release's checksums:

   ```sh
   wget https://github.com/juanfont/headscale/releases/download/v<VERSION>/headscale_<VERSION>_linux_amd64.deb
   wget https://github.com/juanfont/headscale/releases/download/v<VERSION>/checksums.txt
   sha256sum --ignore-missing -c checksums.txt     # must print "...deb: OK"
   sudo apt install ./headscale_<VERSION>_linux_amd64.deb
   ```

3. **Configure it** in `/etc/headscale/config.yaml`. The shipped file already has every key below: change each where it is rather than adding a second copy, and leave the rest as shipped. Then run `sudo systemctl restart headscale`:

   ```yaml
   server_url: https://headscale.example.net
   listen_addr: 0.0.0.0:443
   tls_letsencrypt_hostname: headscale.example.net
   tls_letsencrypt_challenge_type: HTTP-01
   tls_letsencrypt_listen: ":http"
   derp:
     server:
       enabled: true            # the relay runs here
       region_id: 999
       region_code: "own"
       region_name: "Own relay"
       stun_listen_addr: "0.0.0.0:3478"
       automatically_add_embedded_derp_region: true
       ipv4: 203.0.113.10       # the server's public IPv4
       # ipv6: ...              # only if the server's name has an AAAA record
     urls: []                   # Tailscale's relays off
     paths: []
   dns:
     magic_dns: true
     base_domain: mesh.internal
   ```

   - With `derp.urls` empty, the clients use only your relay. No vendor is in the path. In the shipped file, `urls:` is followed by a line naming Tailscale's map: comment that line out too.
   - The shipped `derp.server.ipv4` and `ipv6` are live example addresses, not comments. Left as they are, the clients are told the relay is somewhere it is not.
   - **To check the file before starting**, run the check as Headscale's own user: `sudo -u headscale headscale configtest`. Run as root, it creates the relay's key file owned by root, and the service then stops at start with "reading private key file: … permission denied". If that happened: `sudo chown -R headscale:headscale /var/lib/headscale`, then restart.
   - **It works when** `https://headscale.example.net/health` answers `{"status":"pass"}` from outside. The log shows "listening and serving HTTP on: 0.0.0.0:443", and the certificate comes from Let's Encrypt on the first HTTPS request. Headscale renews it by itself through port 80.

4. **Make the one user** the devices belong to:

   ```sh
   sudo headscale users create owner
   sudo headscale users list
   ```

   Note the user's ID; recent releases take the ID where older ones took the name.

**What the server sees, and what it does not.**
- **Sees:** which devices are on the mesh, their names and mesh addresses, the public addresses they connect from, and when.
- **Does not see:** the traffic itself. Your devices' private keys never leave them, and the relay carries only WireGuard's ciphertext.
- **Can do:** whoever controls the server can add a device to the mesh. That is why being on the mesh does not open the dashboard: a pairing does (D-104).

**Keep it patched.** Turn on the system's security updates, and update Headscale when it releases a fix: install the new `.deb` the same way, then restart.

```sh
sudo apt install unattended-upgrades
sudo dpkg-reconfigure -plow unattended-upgrades
```

### 2. The desktop and the phone join the mesh

**The desktop.**

1. Install the Tailscale client for Windows from tailscale.com.
2. On the server, make a key that works once, for an hour:

   ```sh
   sudo headscale preauthkeys create --user <USER-ID> --expiration 1h
   ```

3. In PowerShell on the desktop, join with it:

   ```powershell
   tailscale up --login-server https://headscale.example.net --authkey <KEY> --hostname desk
   tailscale ip -4
   ```

   The last line prints the desktop's mesh address, such as `100.64.0.7`.

4. Stop Tailscale asking your home router to forward a port (D-117). Left on, it uses UPnP to open a UDP port at home for direct connections. In an administrator PowerShell:

   ```powershell
   Set-Content -Path "C:\ProgramData\Tailscale\tailscaled-env.txt" -Value "TS_DISABLE_UPNP=true" -Encoding ascii
   Restart-Service Tailscale
   ```

   - If `Restart-Service` stays on "Waiting for service 'Tailscale' to stop", press Ctrl+C, stop the `tailscaled.exe` processes by their ids (`tasklist | findstr tailscaled`, then `Stop-Process -Id <ID>,<ID> -Force`), and `Start-Service Tailscale`.
   - Check on your router's pages that its list of UPnP rules has none for this machine. An old rule can take a few minutes to expire.
   - Connections that cannot be made directly, as from a phone on mobile data, then go through your server's relay. They stay encrypted end to end.

**The phone (Android, no Google components).**

1. Install Tailscale from F-Droid, package `com.tailscale.ipn`: F-Droid builds it from Tailscale's source.
2. In the app, before signing in, choose the alternate server and enter `https://headscale.example.net`. The item's place changes between releases; in recent ones it is under the settings icon (top right) › **Accounts** › **⋮** › **Use an alternate server**.
3. The app opens a page on your server with the command that registers the phone. Run it on the server with `sudo` in front and your user's ID. Recent releases (0.29) give:

   ```sh
   sudo headscale auth register --auth-id <ID-FROM-THE-PAGE> --user <USER-ID>
   ```

   Older ones gave `headscale nodes register --user <USER-ID> --key <KEY>`. Without `sudo` it fails with "permission denied" on `headscale.sock`.
4. Check both devices are listed with `sudo headscale nodes list`.

If the phone does not connect:
- **Android's VPN settings** (Settings › Network & internet › VPN): another VPN app connected, or **Block connections without VPN** turned on, keeps Tailscale from reaching the server to sign in. Leave the block off for Tailscale: it carries only the mesh's traffic.
- **The app says "Not connected" while the status bar shows the VPN key:** force-stop the app (Settings › Apps › Tailscale › Force stop) and open it again.

### 3. The network dashboard

This is a second server, beside the one `byleave dashboard` starts. It listens only on the mesh address and answers only that address and the names you give it:

```powershell
byleave-dashboard --data D:\byleave\data --listen 100.64.0.7:8123 --host desk.mesh.internal --host desk
```

- **Its link:** it writes `dashboard-network.json` into the data folder. The desktop dashboard reads its link from there to pair a phone.
- **When the mesh is not up:** the address is not yet the machine's, so it exits with an error naming the address. Start it again once the mesh is up; the sign-in task below does this for you.

Let it through Windows' firewall, from the mesh only. In an administrator PowerShell:

```powershell
New-NetFirewallRule -DisplayName "By Your Leave network dashboard" -Direction Inbound -Action Allow `
  -Program "$env:USERPROFILE\.cargo\bin\byleave-dashboard.exe" -Protocol TCP -LocalPort 8123 `
  -LocalAddress 100.64.0.0/10 -RemoteAddress 100.64.0.0/10
```

If Windows Security names another firewall product (Settings › Privacy & security › Windows Security › Firewall & network protection), make the same rule there too.

**Open it by its mesh name, not its address:** `http://desk.mesh.internal:8123`. Chrome on Android tries HTTPS first for mesh addresses (`100.x.y.z`), and the dashboard does not answer HTTPS, so the page hangs until it times out (#126). It does not do this for `.internal` names. The name needs **Use Tailscale DNS** on in the phone's Tailscale app. The pairing code already uses the name.

What a paired phone can and cannot do (D-105):
- **Can:** read the dashboard, chat, enter and cancel goals, answer a role's question, and engage the kill switch.
- **Cannot:** decide anything. An approval shows as pending, with "Decide on the desktop", and releasing the kill switch stays on the desktop.

### 4. Pairing a phone, and removing one

1. On the desktop, open the dashboard (`byleave dashboard --data D:\byleave\data`) and choose **Phones**.
2. Under **Add a phone**, give the phone a name and press the button. `byleave` opens in a window of its own; with a device enrolled, Windows Hello asks you to confirm the pairing.
3. Once you confirm, the page shows a QR code and a link, valid for 10 minutes. Scan it with the phone, with Tailscale connected: the dashboard opens there, and the list shows the phone as in use.
   - If you close the window without confirming, no pairing is made and the code expires unused.
4. **To remove a phone,** press **Remove** beside it: there is no prompt. Its open pages lose their stream, and its next request is refused with "This phone is no longer paired".

A phone left unused for longer than `phone_idle_days` (30 by default) is removed by itself. To change the limit:

```powershell
byleave policy --data D:\byleave\data set phone_idle_days 14 --global
```

### 5. Coming back by itself after a restart (D-106)

After a reboot or a power cut, the machine signs you in by itself and locks at once. One task at sign-in then starts the kernel, the model server and the network dashboard.

1. **Automatic sign-in.** Use Sysinternals Autologon (learn.microsoft.com/sysinternals), run as administrator:
   - enter your account and its password (for a Microsoft account, that account's password);
   - Autologon stores the password encrypted, as an LSA secret, not in plain text in the registry, but anyone with administrator rights on the machine can read it;
   - if Settings › Accounts › Sign-in options has "only allow Windows Hello sign-in" on, turn it off first, or the automatic sign-in is ignored.

   That stored password is the price of coming back unattended (D-106).

2. **The start script.** Save this as `C:\byleave\start.ps1`, with your paths and your model server's arguments:

   ```powershell
   # Lock first: the session is signed in, never left open.
   rundll32.exe user32.dll,LockWorkStation
   $bin  = "$env:USERPROFILE\.cargo\bin"
   $data = 'D:\byleave\data'
   Start-Process -WindowStyle Minimized 'C:\llama.cpp\llama-server.exe' `
     -ArgumentList '-m','C:\models\model.gguf','--host','127.0.0.1','--port','8080'
   Start-Process -WindowStyle Minimized "$bin\byleave.exe" `
     -ArgumentList 'run','--data',$data,'--config','C:\byleave\config.json'
   # The network dashboard exits while the mesh is not up: start it again.
   while ($true) {
     & "$bin\byleave-dashboard.exe" --data $data --listen 100.64.0.7:8123 --host desk.mesh.internal --host desk
     Start-Sleep -Seconds 30
   }
   ```

3. **The task at sign-in**, in PowerShell as yourself:

   ```powershell
   $action   = New-ScheduledTaskAction -Execute powershell.exe `
     -Argument '-NoProfile -WindowStyle Hidden -ExecutionPolicy RemoteSigned -File C:\byleave\start.ps1'
   $trigger  = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
   $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) `
     -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
   Register-ScheduledTask -TaskName 'By Your Leave' -Action $action -Trigger $trigger -Settings $settings
   ```

4. **Sleep off,** on mains power:

   ```powershell
   powercfg /change standby-timeout-ac 0
   powercfg /change hibernate-timeout-ac 0
   ```

5. **Power on after a power cut.** This is in the firmware, not in Windows. Open the firmware's setup at boot and set the option for AC power loss to power on. It is often named "Restore on AC Power Loss" or "After Power Failure".

The kernel needs no setting for this: it resumes pending work from its log, as after any stop.

### Known limits

- **No Tailnet Lock.** As far as was found, Headscale has nothing like it. Whoever controls the rented server can add a device to the mesh. Such a device still cannot use the dashboard without a pairing, which only you make, on the desktop (D-103).
- **A break-in runs as you.** Someone who breaks into the network dashboard runs as your account. They can do what you can do without a signature, and read your files, as any program of yours could. Once a device is enrolled, every decision still needs Windows Hello on the desktop (D-105).
- **Idle time restarts with the server.** The network dashboard counts a phone's idle time from its last request, and from the server's own start after a restart. A restart gives every paired phone its full `phone_idle_days` again.
- **The password is stored.** Automatic sign-in keeps your password on the machine (D-106).
- **IPv6 is not behind NAT.** If your provider gives IPv6, the machine has a public address of its own, and Windows' own services (file sharing on 445, RPC on 135) listen on it. What keeps them in is the router's IPv6 firewall, not the mesh. Scan from outside both the home's IPv4 address and the machine's IPv6 address, for example from the rented server: `sudo nmap -Pn -sS -p- <ADDRESS>`, with `-6` for IPv6. Nothing should be open.

## Troubleshooting

- **"no By Your Leave kernel serves ...":** the kernel is not running, or the pipe name is from another data folder.
- **"cannot open ...: Access is denied":** the account is not named in `clients`, or the kernel has not been restarted since it was.
- **"this account is not one of the installation's clients":** the pipe let the account in, but no client has it. This is your own account, if you try `byleave-mcp` as yourself.
- **"... must be signed by an enrolled device":** a device is enrolled, and this machine has none of their keys, or the command came from something other than `byleave`.
- **"Windows Hello is not set up for this account":** set up a PIN (step 1 of the stage B setup).
- **"the first device, and a recovery, are enrolled only from an elevated `byleave`":** run the terminal as administrator.
- **"User Account Control elevates without asking":** see step 2 of the stage B setup.
