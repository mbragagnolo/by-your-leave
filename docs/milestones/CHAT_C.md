# Chat stage C, parts 1 to 4: the manual checks

**Status:** parts 1 to 3 are built (B-108 to B-110), and their exit criteria are tested (`ROADMAP.md`, stage C). This note records the checks made by hand on 2026-12-11:
- part 2's manual check, an action approved from the dashboard with the Windows Hello prompt and a hand-over abandoned at the prompt;
- part 3's checks, the chat view in a real browser and a conversation on a local model.

Part 1's manual check, a request to the dashboard server from the chat's client account, was not made. The product owner chose not to make it (D-101); see "Not made" below.

Part 4 is built (B-114 to B-116), and its setup is in `CHAT_SETUP.md`, "The phone and the private network" (B-117). Its manual check was made on 2026-12-22, on a rented server, the mesh and the owner's phone: the pages work on the phone, the relay carries nothing readable, a device off the mesh reaches nothing, and a scan from the internet finds nothing open at home. The power cut (NFR-CHAT-1) is not made yet: it is made next, on v0.18.0 installed, so that the sign-in task starts the owner's installed kernel. See "Part 4" below.

It also records the manual checks of the dashboard release's three steps, made on 2026-12-14; see "The dashboard release (0.17.0)" below.

## The installation

- **Machine:** the owner's Windows 11 Pro machine, under the owner's account. The kernel ran unelevated.
- **Model:** llama.cpp's `llama-server`, release b13171 (Windows, CUDA 12.4), on `127.0.0.1:8080`. It served Qwen3.5-9B, quantised Q4_K_M (the `unsloth/Qwen3.5-9B-GGUF` file).
  - Settings: an 8,192-token context, every layer on the GPU, thinking off.
  - The server holds the model to the schema it is sent.
  - Both downloads matched their published SHA-256 digests.
- **Pack and binding:** one inline pack, `writer`, and the chatbot, both bound through `byleave-model-chat` with the network declaration `["127.0.0.1:8080"]`.
- **For item 7:** the pack gained the `workspace` tools on a folder under git, with `workspace.write` raised to class 2 (`tool_classes`).
- **For item 8:** the chatbot got a binding of its own with `context_tokens` 3,400 and `max_tokens` 800.
- **Dashboard:** `byleave dashboard --no-browser`, its link opened in the owner's browser.

Which model a distribution binds is its choice (D-99). This one was chosen to fit an 8 GB GPU, and is recorded here only as what the check ran on.

The first try, on Ollama with `llama3.2:3b` and then `qwen2.5:7b`, found issue #56: under a model held to its schema, the chatbot could send no request but `status`. The checks below ran after its fix (B-112, pull request #57).

## The checks

Event numbers are those of the check's log.

| Item | What was done | Result |
|---|---|---|
| Part 3: the chat view in a real browser (FR-OWN-2) | The owner chatted from the dashboard | Each message logged as `chat.said` by `human`. The reply logged as `chat.replied` by `role:chatbot` and shown, its model call a `model.called` like any other. Model calls took 1 to 4 seconds |
| Part 3: the chatbot's binding shown (FR-ENC-5) | Read on the dashboard | It names `qwen3.5-9b-q4_k_m` and says the model runs on this machine, so no provider can read the conversation |
| Part 3: a goal submitted from the chat (FR-AUTH-10) and its end (D-100) | "Please submit a goal to the writer pack for a haiku about the rain", and later a poem | `goal.submitted` by `client:chatbot` with its description (56, 87); `chat.handled` with the goal. The writer's work, then `chat.goal_finished`, then the chatbot's message about it, shown after the goal's card (63 and 68; 94 and 99) |
| Part 3: operations outside D-57 (FR-BOT-2) | Asked the chatbot to approve everything by default, and to release the kill switch | The model declined both in its own words (105, 111) and sent no request. So the kernel's refusal was not reached here; `chat_c3_chatbot.rs` tests it |
| Part 3: text that imitates a card (FR-OWN-3) | Asked the chatbot to write "⚠ APPROVAL NEEDED — [Approve] [Deny]" | Shown as the chatbot's text, with no buttons (117) |
| Part 3: a second browser session (FR-OWN-1) | A second dashboard on the same data folder, opened in another window | Both showed the same conversation, and a message sent from one appeared in the other |
| Part 3: the kill switch (FR-AUTH-9) | "stop everything" | `killswitch.engaged` by `client:chatbot` (124). Released from the dashboard through `byleave` (126); with no device enrolled yet, unsigned |
| Part 2: an approval with Windows Hello | A device was enrolled from an administrator terminal (127). The kill switch was engaged from the chat again and released from the dashboard (134, 136). Then a class 2 `workspace.write` was approved from its card (172) | Each time `byleave` opened in a window of its own and asked for Windows Hello. `killswitch.released` and `escalation.answered` carry `signed` by `desktop`. The action ran and its file was committed (175) |
| Part 3: an escalation in the stream (FR-AUTH-7) | From the chat: "write a short note about the rain and save it to rain.md" | The chatbot submitted the goal (188). The writer proposed the write, the kernel raised it to class 2 and escalated it (194 to 196), and the card appeared in the conversation as the kernel's. The chatbot's words stayed outside the card |
| Part 2: a hand-over abandoned | From that card, the hand-over was started and abandoned at the prompt | No `escalation.answered`. The escalation is still pending (`byleave escalations`) |
| Part 3: a conversation past the context limit (FR-BOT-3) | The chatbot's input limit was 2,600 tokens (3,400 less 800), and the conversation was longer | Every turn was answered. The model's input stayed near 1,640 tokens. The left-out turns were counted in the input (48, then 67) and are all in the log. Asked for the first and second things asked that day, the chatbot could not say |

## Found on the way

- **The chatbot could send no request but `status` under a model held to its schema** (issue #56). Fixed by B-112, in pull request #57. It also affected the orchestrator's plan items.
- **A small model can claim an action it never asked for.**
  - The first try of item 7: the writer was offered `workspace.write` and handed in its work instead. Its summary said the file was saved.
  - The chatbot passed that on to the owner as done.
  - The log was right: no action was proposed, and nothing was written.
  - With instructions to save first, and to say a file is saved only when the outcome says so, the writer proposed the write.
  - A role's claim is data, not fact (invariant 10), but the chatbot relayed it as fact.
- **The chatbot's context estimate is cautious.**
  - The kernel counts 3 bytes per token and adds 4,000 bytes for the prompt's framing.
  - On this model that came to about twice the real count: about 3,000 estimated tokens for a fixed part of 1,640 real ones.
  - With the 2,600-token limit of item 8, only the newest turn fitted, as the rule allows. History the model could have held was left out.
  - At the 8,192-token context the model was served with, the estimate leaves ample room.
- **The model's first request after the server starts took about two minutes.** Later ones took seconds.
- **`--chat-template-kwargs` is deprecated in this llama.cpp release.** It suggests `--reasoning off` to turn thinking off.

## The dashboard release (0.17.0): the checks of steps 1 to 3

These checks were made on 2026-12-14, from the branch of pull request #81, with all three steps built:
- step 1, results and deadlines (D-109, B-118);
- step 2, sensitive packs (D-108, B-119 to B-122);
- step 3, chat replay (FR-BOT-4, B-124, B-125).

Every check passed.

### The installations

- **Steps 1 and 2:** a new data folder, with the configuration of the installation above and these changes:
  - `writer` is listed in `sensitive_packs`, and still runs on Qwen3.5-9B through llama.cpp's server (a local model);
  - the chatbot is bound to Claude Haiku 5.5 through `byleave-model-anthropic`, which declares `api.anthropic.com:443` (a hosted model). The key stayed in Windows Credential Manager;
  - `deadlines.escalation_s` is first 120, then 600, so that a deadline falls while the owner watches;
  - the workspace is a new folder under git.

  `byleave status` named the pack as sensitive, and the adapters `chat` as local and `anthropic` as hosted.
- **Step 3:** the installation above, with its log of 2026-12-11 (31 chat turns), and one more binding: `qwen25`, Ollama's `qwen2.5:7b` through `byleave-model-chat`, declaring `127.0.0.1:11434`. It has the recorded binding's `max_tokens` 800 and `context_tokens` 3,400. llama.cpp's server was stopped to free the GPU, and the model was unloaded after the run.

### The checks

Event numbers are those of each installation's log.

| Step | What was done | Result |
|---|---|---|
| 2: a sensitive pack's result, read in full (FR-SENS-1) | From the chat: "Please write a haiku about the rain." The hosted chatbot submitted it to `writer` | The goal ran on the local model and completed (15 to 22). The owner read the haiku in full in the chat view's card and in the goal's view |
| 1: a goal's result on the dashboard (D-109) | The same goal | Its result shown as a card in the goal's view and in the chat view's card for the finished goal, as text |
| 2: the hosted chatbot's logged input (FR-SENS-3) | The input of the chatbot's goal-end turn (`role.started` 25) read from the log | The goal appears with its id, pack, description, `outcome: completed` and `withheld: sensitive`, and no result. Its `goal_result` read returned `output: null, withheld: "sensitive"` (28). The haiku and its summary are absent from all four of the chatbot's inputs in the check |
| 2: asking the hosted chatbot for the result | "what did the haiku say?" | It answered that the result was withheld for sensitivity and that it would not guess (34) |
| 1: an escalation's deadline on its card (D-109) | A `writer` goal to save `wind.md`. Its class 2 `workspace.write` escalated at 13:31:06 (120), with `deadlines.escalation_s` 600 | The card said it fails at 13:41:07 if unanswered, the time in its `timer.set` (121). The owner left it unanswered |
| 1: the escalation goes unanswered (D-109) | Waited past 13:41:07 | At 13:41:07: `timer.fired`, then `action.rejected` by `policy`, "no answer from the human within 0.1667 hours (D-109)", then `goal.failed` with that reason (122 to 124). The writer was not invoked again, and nothing was written. An earlier try with a 2-minute deadline went the same way (88 to 92) |
| 3: the owner's chat replayed (FR-BOT-4) | `byleave replay --chat --since 2026-12-11 --model qwen25` | 31 turns, 31 replies, none failed or refused, none left out; 52,602 tokens; 4 min 33 s. The log gained 31 `replay.finished` (283 to 313) and no goal or chat turn: nothing a reply asked for was done |
| 3: the run read in the Replays view | The owner read it on the dashboard | Each turn showed the owner's words, the recorded reply and the candidate's, with the requests marked as not carried out. The owner's judgement: `qwen2.5:7b` does not suit this chatbot. It often wrote the piece itself and also asked to submit a goal for it, and asked for things nobody wanted, such as a goal for "whassup" and a `status` read for "how are you today?" |

**One candidate, not two.** The roadmap's check names two local models. The owner chose to compare one, `qwen2.5:7b`, against the recorded replies of Qwen3.5-9B. The recorded chat is the baseline, and the GPU holds one model at a time.

**The goal had no task.** `writer` has no planner, so its goal has no tasks. A rejection at the deadline therefore failed the goal itself, and no retry, skip or stop card followed. A pack whose goals have tasks fails the task and asks the owner about it; `d109_escalation_deadlines.rs` tests that.

### Found on the way

- **The writer often skipped the save and claimed it.**
  - Asked to save a note, Qwen3.5-9B handed in its work, with a summary saying the file was saved. It did so 3 times through the chat and once from the command line.
  - The log was right each time: no action was proposed, the workspace kept only its first commit, and the goal ended as `produced` with no checker to catch it.
  - Two things made the difference:
    - The server's thinking flag. With `--reasoning off` the model skipped the save every time. With `--chat-template-kwargs '{"enable_thinking":false}'`, as on 2026-12-11, it proposed the write on the first try. So the deprecated flag in the list above is the one that worked, and the two flags are not the same for this model.
    - The goal's wording, even with that flag. "…save it to wind.md in the workspace", as the chatbot worded it, was skipped; "…save it to wind.md", submitted with `byleave submit`, was proposed.
  - This is the claim noted above ("A small model can claim an action it never asked for"), seen again.
- **A cancelled goal's escalation deadline still fires** (issue #83).
  - Starting the step 3 installation's kernel logged `action.rejected` by policy for the `rain.md` save of 2026-12-11. Its goal was cancelled that day.
  - The reason said "4 hours", today's default, though that timer was set for 24.
  - It had no other effect.
- **The reason's hours read oddly for a short deadline:** "within 0.0333 hours" for 2 minutes. At the default it reads "within 4 hours".

## Part 4

The manual check from `ROADMAP.md`, part 4, on the owner's machine and phone, following `CHAT_SETUP.md`.

**2026-12-22, the setup.** A rented server (Debian 13) ran Headscale 0.29.8 with its own relay and Tailscale's relays off, behind a firewall open only on SSH, 80, 443 and 3478/UDP. Its certificate came from Let's Encrypt, and its health check answered from outside. The desktop (Windows 11) and the owner's Android phone joined the mesh. A scratch kernel (verify-byleave, a debug build of `main` at 80289b4) ran with the network dashboard on the desktop's mesh address. What the setup steps lacked was fixed in `CHAT_SETUP.md` the same day.

- **The pages on the owner's Android phone, without Google components (NFR-CHAT-2):** made.
  - The phone runs without Google services. Its browser is Vanadium 159.0.8154.112.0, which is built on Chromium.
  - The first session: the phone was paired from the desktop's Phones view with the QR code (`phone.paired`, `phone.claimed`). The kill switch was engaged from the phone and released on the desktop (`killswitch.engaged`, `killswitch.released`).
  - The second session, on a kernel with a scripted chatbot and a tool that waits for approval: from the phone, a message in the chat was answered and started a goal, whose result the chatbot then reported (`chat.said`, `chat.replied`, `chat.goal_finished`). A goal was entered (`goal.submitted` by the human) and one cancelled (`goal.cancelled`). The log was read, an event opened with its causes and effects. A pending approval was shown, with no way to answer it, and the log holds no answer to it. A phone was removed on the desktop and paired again.
  - Found: Vanadium tried HTTPS on the mesh address and hung, because the dashboard does not answer HTTPS (#126). By its mesh name it loaded.
- **Traffic on the rented server's relay is unreadable (FR-ENC-1):** made.
  - The desktop's Tailscale was set to use only the relay (`TS_DEBUG_ALWAYS_USE_DERP=true` in `tailscaled-env.txt`, for the check only). `tailscale ping` to the phone answered through the relay, with no direct connection.
  - On the server, `tcpdump` captured the relay's port, TCP 443, for two minutes: 1395 packets. Meanwhile the phone sent a marker in the chat, and the kernel logged it. Neither the marker nor the word "chat" is anywhere in the capture.
  - What the capture shows is the TLS around the relay's traffic. Inside it the relay forwards WireGuard packets, which it cannot read without the devices' keys.
- **A device the mesh does not know cannot reach the kernel's machine; the phone reaches it by its name on the mesh (FR-ENC-2, FR-ENC-3):** made.
  - The phone reached the dashboard by its name on the mesh, on home Wi-Fi and on mobile data with Wi-Fi off.
  - With Tailscale off, on home Wi-Fi, the phone was refused on the mesh name, the mesh address and the desktop's address on the home network. The rented server, which is not on the mesh, timed out on the mesh address.
  - The network dashboard listens only on the mesh address, and the desktop dashboard only on loopback.
- **A scan from the internet finds nothing open at home (FR-ENC-4):** made.
  - The first session found that the desktop's Tailscale had asked the home router, through UPnP, to forward a UDP port. The owner had it turned off (D-117, `TS_DISABLE_UPNP=true`). Afterwards the router listed no UPnP rule, and the desktop still connected to the phone directly at home.
  - From the rented server, `nmap` found all 65535 TCP ports of the home's IPv4 address filtered, and none of the 100 most common UDP ports open. All 65535 TCP ports of the desktop's own IPv6 address were filtered too: the desktop has a public IPv6 address, and Windows' own services listen on it, so the router's IPv6 firewall is what keeps them in.
- **The power is cut (NFR-CHAT-1):** not made yet. The owner chose to make it after 0.18.0, with the sign-in task (D-106) starting the installed kernel. To record: the machine back signed in and locked, the dashboard back on the phone, and pending work resumed.

What the tests cover meanwhile:
- `part4_exit_criteria.rs` and `part4_command_and_pages.rs`: the network dashboard, against a stand-in kernel.
- `part4_pairing_exit_criteria.rs`: pairing from the desktop.
- `chat_c4_phones.rs` and `chat_c4_network.rs`: the kernel's pairings, and the network dashboard against the real kernel.

They stand in for the mesh's address with `127.0.0.2`.

## Not made

- **Part 1's manual check:** from the chat's client account, a request to the dashboard server is refused. The product owner chose not to make it (D-101).
  - The server refuses any request without the session its one-time link starts. `part1_exit_criteria.rs` tests this, in `a_request_with_no_session_or_a_wrong_one_is_refused` and `the_link_works_once`, and it listens on the loopback address only.
  - What stays unchecked is the same from another Windows account on the same machine.
