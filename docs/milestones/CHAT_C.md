# Chat stage C, parts 1 to 4: the manual checks

**Status:** parts 1 to 3 are built (B-108 to B-110), and their exit criteria are tested (`ROADMAP.md`, stage C). This note records the checks made by hand on 2026-12-11:
- part 2's manual check, an action approved from the dashboard with the Windows Hello prompt and a hand-over abandoned at the prompt;
- part 3's checks, the chat view in a real browser and a conversation on a local model.

Part 1's manual check, a request to the dashboard server from the chat's client account, was not made. The product owner chose not to make it (D-101); see "Not made" below.

Part 4 is built (B-114 to B-116), and its setup is in `CHAT_SETUP.md`, "The phone and the private network" (B-117). Its manual check is not made yet: it needs the rented server, the mesh and the owner's phone. See "Part 4" below.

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

## Part 4

The manual check from `ROADMAP.md`, part 4, on the owner's machine and phone. None of its items is made yet: each needs the rented server with Headscale, the desktop and the phone on the mesh, and the owner. They are made when those are available, following `CHAT_SETUP.md`.

- **The pages on the owner's Android phone, without Google components (NFR-CHAT-2):** not made yet. To record: the browser and its version, each view (chat, status, goals, the log, an approval shown read-only), and anything that does not work.
- **Traffic on the rented server's relay is unreadable (FR-ENC-1):** not made yet. To record: a capture on the server's relay port while the phone uses the dashboard, and that it holds no readable request.
- **A device the mesh does not know cannot reach the kernel's machine; the phone reaches it by its name on the mesh (FR-ENC-2, FR-ENC-3):** not made yet.
- **A scan from the internet finds nothing open at home (FR-ENC-4):** not made yet. To record: the scan, from outside the home network, of the home's public address.
- **The power is cut (NFR-CHAT-1):** not made yet. To record: the machine back signed in and locked, the dashboard back on the phone, and pending work resumed.

What the tests cover meanwhile:
- `part4_exit_criteria.rs` and `part4_command_and_pages.rs`: the network dashboard, against a stand-in kernel.
- `part4_pairing_exit_criteria.rs`: pairing from the desktop.
- `chat_c4_phones.rs` and `chat_c4_network.rs`: the kernel's pairings, and the network dashboard against the real kernel.

They stand in for the mesh's address with `127.0.0.2`.

## Not made

- **Part 1's manual check:** from the chat's client account, a request to the dashboard server is refused. The product owner chose not to make it (D-101).
  - The server refuses any request without the session its one-time link starts. `part1_exit_criteria.rs` tests this, in `a_request_with_no_session_or_a_wrong_one_is_refused` and `the_link_works_once`, and it listens on the loopback address only.
  - What stays unchecked is the same from another Windows account on the same machine.
