# Architecture

This document says how By Your Leave is put together and why. `REQUIREMENTS.md` says what it must do. Requirement IDs are given in brackets where a section implements them.

## 1. The idea in one paragraph

A group of agents completing a task is a feedback control loop: a goal, something that acts, something that checks, and a way to learn. By Your Leave fixes that loop in a small **kernel** that is the same for every kind of work, and puts everything specific to one kind of work in a **domain pack**. Agents never act and never write to the record. They **propose**. The kernel validates, records, and decides.

## 2. Governing principles

1. **Agents propose, the kernel disposes.** A role's output is a proposal with no effect of its own.
2. **The log is the truth.** Anything not in the log did not happen. All state is derived from it.
3. **One door out.** Every effect on the world, and every read from it, passes through the action gateway.
4. **Deterministic where it matters.** Routing, classification and policy are code. Models are used only where judgement is needed.
5. **Data is not a command.** What comes from the environment is an observation. Only the goal-setter and accepted skills carry authority.
6. **Isolation is enforced by the system, not requested in a prompt.**
7. **The human sets the envelope.** The human owns goals, thresholds and budgets, and holds the kill switch.

## 3. Control-loop mapping

| Control term | Role in the group | Component |
|---|---|---|
| Reference | Goal-setter | Human or orchestrator, through the upward interface |
| Controller | Planner, arbiter | Planner role in the role runtime |
| Limiter | Safety veto, budget | Action gateway and policy engine |
| Actuators | Doers | Doer roles, acting through tool adapters |
| Plant | The task and the world | Environment or simulator |
| Observer | Checker, memory | Checker roles, and projections of the event log |
| Adaptation | Learner | Learner role, writing to the skill library after review |
| Supervisor | Human | Console: thresholds, approvals, audit, kill switch |

## 4. Components

```
        Orchestrator LLM                    Human console
              |                                   |
     (upward interface)             (approvals, policy, audit)
              |                                   |
  +-----------+-----------------------------------+-----------+
  |                          KERNEL                           |
  |                                                           |
  |   Dispatcher        Event log          Policy engine      |
  |   Role runtime      Model gateway      Action gateway     |
  |   Clock             Projections                           |
  +------+------------------+----------------------+----------+
         |                  |                      |
   Domain packs          Models               Tool registry
   Skill library      (API or local)               |
                                              Environment
                                             (or simulator)
```

### 4.1 Event log  [FR-LOG]

- **Does:** stores every event, append-only, in order. Stores large payloads once, by content hash.
- **Written by:** the kernel only.
- **Read by:** the kernel, projections, the console, replay.
- **Never:** updated, deleted, or reachable from an agent process.
- **Tamper evidence (FR-LOG-6):** each event carries the hash of the one before it, and has its own hash over its content and that link. The kernel checks the whole chain at every start and will not start on a log that fails; `byleave verify` checks it on demand, with or without a running kernel. Events written before M8 carry no hash; the chain begins at the first event after them.
- **Retention (D-60):** events are never removed. The payloads they point to may expire after a period the human sets, unless something still needs them. An expired payload is recorded before it goes.
- **Read access (NFR-SEC-3):** the kernel closes its data folder to every account but the user's, SYSTEM and the Administrators at every start.

### 4.2 Dispatcher  [FR-DSP]

- **Does:** holds the hook registry. When an event is appended, finds the hooks that match its type and pack, and invokes them.
- **Guarantees:** at-least-once delivery. Handlers must tolerate a repeat.
- **Runs work beside it.** Agent processes, model calls and tool runs each run on their own thread and report back to the dispatcher, which stays the only writer of the log. Several roles can therefore work at once, up to `max_parallel` (D-43, B-47).
- **Never:** polls, or wakes anything without an event.

### 4.3 Clock  [FR-DSP-3]

- **Does:** the only source of time. Accepts timer requests and emits `timer.fired` events.
- **Used for:** stalled-task timeouts, undo windows, escalation deadlines.
- **Why it exists:** a stuck agent emits nothing, so a purely reactive system would never notice.

### 4.4 Role runtime  [FR-ROLE]

- **Does:** when a hook fires for a role, assembles the role's context, calls its model through the model gateway, and returns the role's proposal to the kernel.
- **Context assembly:** the triggering event, the relevant projection of the log scoped to the role and its task (its own history, retries and checks), the role's instructions, the skills it has loaded, and in a planned goal the plan, its task's item and the work of the items it comes after. The history holds every step of the task's thread in log order: the role's actions, questions and work (a question with its answer and the note given with it, D-115), each check's verdict, and the action of each check criterion, which the kernel proposes between the work and its verdict. A role counting its own actions must skip those whose tool is a criterion's.
- **Handlers.** A role may be a deterministic program instead of a model (D-39). It runs in the same sandbox, receives the same invocation, returns the same kind of proposal, and makes no model call.
- **Runs:** in a process isolated from the kernel.
- **Never:** keeps state between invocations, holds credentials, or calls tools.

### 4.5 Model gateway  [FR-MOD]

- **Does:** presents one request and response shape to the kernel and translates it for each provider through an adapter. Logs every call in full. Meters cost.
- **Adapters:** at least one hosted API and one local runtime. Each adapter is a separate process holding its own credential. The gateway starts it for a call and exchanges one JSON line each way (D-27).
- **Validates:** that the model's output parses against the role's schema, and retries a bounded number of times.
- **Prompt cache.** The agent marks where the steady part and each step of a role's input end (`breaks`, B-73). The Anthropic adapter puts its cache breakpoint there; the Claude Code adapter sends the input to headless Claude Code as one streamed message of content blocks split at those marks, with a one-hour marker of its own on the last block before the part that changes (D-87). When the API refuses that call as an invalid request, it sends it once more with no marker of ours, and the logged request shows the input sent in the end and that a first attempt was refused; a refusal for another cause is not sent again. It also counts the model requests Claude Code made inside the call, one per message identifier in its streamed output, and the kernel logs the count in `model.called` (version 2, `requests`) when an adapter gives it.

### 4.6 Action gateway  [FR-ACT]

- **Does:** receives `action.proposed`, classifies it, asks the policy engine, then executes through the tool adapter, escalates to the human, or rejects. Records the result as an untrusted observation.
- **Classifying** also measures the action's amount in the tool's own unit, which cumulative limits add up (D-42).
- **Modes:** real, or simulator where the tool provides one. The mode is chosen per goal when it is submitted; in simulator mode an action whose tool has no simulator is refused.
- **Check criteria** are actions the kernel itself proposes on a role's work (FR-PACK-5). They take the same path.
- **Never:** takes the class from the agent.

### 4.7 Policy engine  [FR-POL]

- **Does:** given a classified action and current usage, returns execute, escalate or reject. Holds thresholds, budgets, rate limits, cumulative limits and the kill switch.
- **Is:** deterministic code.
- **Values:** per pack. What the human set for that pack, or else the pack's default, or else the kernel's. A pack's default may only be stricter than the kernel's (FR-POL-6).
- **Changed by:** the human only. Every change is an event.

### 4.8 Projections  [FR-LOG-7]

- **Does:** maintains read-only views built from the log: task trees and their status, budget usage, cumulative exposure, per-role context.
- **Is:** a cache. Can be deleted and rebuilt by replay.
- **This is the group's memory.** Roles are stateless, and remember only through these views.

### 4.9 Tool registry  [FR-TOOL]

- **Does:** holds tool adapters, installed once and shared by all packs. Declarations are files: a `tool.json` per adapter, in the tool folders and in skill folders (FR-TOOL-4).
- **Each adapter declares:** name, input schema, base irreversibility class or the rule for deriving it from arguments, undo operation, undo window, cost estimate, simulator availability, and the network destinations it reaches (D-77), which are recorded and not enforced.
- **Holds:** the credentials for its tool. Nothing else can read them.

### 4.10 Skill library  [FR-SKL]

- **Does:** holds versioned skills. A skill is knowledge: instructions and reference material for doing a kind of work well.
- **Format:** a folder with a `SKILL.md` (front matter with `name` and `description`, then the instructions) and any reference files. Its version is a hash of the folder (D-41).
- **Loading:** on request. A role sees the name and description of each skill its pack lets it load and asks for one, or for one of its files. The kernel logs `skill.loaded` with the version and the exact text, then invokes the role again with it. A request the same role already made on the same thread, for the same skill or file at the same effective version, is rejected as invalid output, since that text is already in its input (D-88); after an update is accepted or reverted, or the folder changes, it is not a repeat.
- **A skill is not a tool.** A tool lets a role act. A skill changes what a role knows. A skill cannot grant a tool. A script inside a skill is a tool and must be registered as one.
- **Written by:** humans. The learner proposes; an update the human accepts lives in the log, not in the folder: the kernel serves its text in place of the file, under a new version, until the human reverts it or changes the folder (D-62).
- **The learner (FR-LRN-1)** is a role the kernel hosts, as it hosts the orchestrator. When one check has failed one role's work a set number of times in a pack, the kernel gives it those failures and the `SKILL.md` of each skill that role may load, and it proposes a change to one of them, as edits or as a whole new text; the kernel logs the text that results (`knowledge.proposed`). Which failures count as alike is code. Only the human accepts, rejects or reverts a proposal, on the authority channel; one built on content from the environment is marked (FR-SKL-4).

### 4.11 Domain pack  [FR-PACK]

A declarative bundle: a folder with a `pack.json` and the files it names, such as role instructions (D-38). It contains no tool code. The model bindings, adapters and the folders of tools and skills belong to the installation, not the pack.

**Several packs on one kernel (M6, B-79).** The configuration names the packs it runs (`packs`), and the human can load, replace or remove one while the others keep running (`byleave pack load|remove`, FR-PACK-2). A goal is submitted to one pack, and every event of it carries that pack's name (FR-PACK-3). The kernel's own hooks serve every loaded pack; a role is woken only by events of its own pack (FR-DSP-4), and is granted only what its own pack grants it. Role names need only be unique within their pack. A replaced pack is checked as at start; an invocation already running finishes under the version it started with, and the next one uses the new version. A pack with open goals is not removed. A pack the configuration leaves out at start is logged as removed, and its events wait in the log until it is loaded again.

| Part | Content |
|---|---|
| Capability descriptor | What goals this pack can take, in terms an orchestrator can route on |
| Roles | For each: subscribed events, model binding or handler, instructions, output schema. A role may be a planner, whose work is a plan, or a checker of another role. A role with `clock` is told when its invocation started, in UTC, from the log (B-80) |
| Tool grants | Which registry tools each role may use, each optionally only for arguments matching a JSON Schema (`tool_arguments`, B-80). A pack may raise a tool's class for itself (`tool_classes`), never lower it: a pack that tries fails to load (FR-POL-6) |
| Skill references | Which library skills each role may load |
| Domain events | Event types specific to the domain, each a subtype of a kernel type |
| Check criteria | What "done" means, deterministic checks first: class 0 tool calls on the work, in order, then the checker role |
| Default limits | Budgets, threshold, rate and cumulative limits for this pack, logged with `pack.loaded`. Also lower caps than the installation's: attempts, invocations per goal, failed checks, deadlines |

Domain event subtypes are not used yet: no pack has needed one. They are left for the second pack (M6).

**Plans and tasks (D-43).** A planner's work is a list of items, each for one role, some after others. The kernel makes a task of each item, runs the items whose predecessors are done in parallel, checks each task's work on its own, and completes the goal when every task is completed, after a final human review if the pack asks for one. A task that fails does not fail the goal: the human is asked whether to retry it, skip it or stop, and a stopped goal's reason says what is missing for it to succeed. A goal may name a **project**, a versioned workspace of its own (D-40); tools receive it with every call.

### 4.12 Upward interface  [FR-UP]

Four operations, the same for every pack: submit a goal, read status, answer an escalation, fetch the result (`submit_goal`, `status`, `answer`, `goal_result`). The orchestrator sees each pack as one capability behind one contract. They are a subset of the human channel's operations (D-32), served over the same channel.

**The orchestrator is a role the kernel hosts (M7, D-46).** The installation configures it (`orchestrator`: a model or a handler, and instructions). It runs in the agent sandbox like any role, so it has no route to the log, the policy store, tools or credentials, and its model calls are logged. Its events are under the reserved scope `orchestrator`. It is woken by a goal submitted to no pack, and by a need. It sees the request or the need, each pack's capability descriptor (the pack's name and `description`) and its own earlier steps, never a pack's work. Its only work is a list of goals, each for one pack; the kernel checks that each pack is loaded, then submits the goals itself, with the orchestrator as actor.

**Model clients use the client channel (chat stage A, D-56, D-57).** A model client is a program outside the kernel that a model drives, such as a chat. The first one is `byleave-mcp`, the MCP server that Claude Code starts. It reaches the kernel through the client channel, a second named pipe that only the operating-system accounts named as clients can open. The kernel identifies each client by its account. The client is the actor on every event it causes, with orchestrator authority and its own budgets and goal rate. On this channel the kernel accepts:

- submitting a goal;
- reading status, results, events, pending escalations and pack descriptors;
- answering a role's clarifying question;
- engaging the kill switch;
- cancelling a goal the same client submitted;
- opening a root goal that stays open, with the default budgets, filing goals under a root it opened, and closing one it opened (D-80).

It refuses every other request and logs the refusal. The refusal is enforced by the kernel, whichever front end sends the request. Conversation and authority are separate channels (D-49): an approval never travels through a model.

**The chatbot (chat stage C part 3, D-90, D-99, D-100)** is a role the kernel hosts, as it hosts the orchestrator. The installation configures it (`chatbot`: a model or a handler, instructions, `day` budgets, `goals_per_hour` and `turns_per_hour`); its model's binding states the model's context limit (`context_tokens`), and which model that is belongs to the distribution (D-99). Its events are under the reserved scope `chatbot`, a name no pack and no model client may take. What the owner says (`say`, on the human channel) is the human's `chat.said`, which wakes it; so does `chat.goal_finished`, which the kernel logs when a goal the chatbot submitted completes or fails (D-100). A turn is an invocation that belongs to no goal, in the agent sandbox, with no tool. Its context is the conversation, built by code from the log: each turn the owner's, the chatbot's or the kernel's, a goal's result marked as untrusted data. When the input would pass the binding's limit, less its `max_tokens`, by the kernel's estimate of three bytes a token, the oldest turns leave it and stay in the log; no model writes a summary. Its work is a reply and a list of requests. The reply is logged as `chat.replied`, with the chatbot's role as actor. Each request then goes through the client channel's filter as the client `chatbot`: what D-57 allows a model client runs, the rest is refused and logged as `client.refused`; `chat.handled` records each outcome, which the chatbot sees on its next turn. Its turns and the goals it submitted count against one daily budget of its own; its goals and its turns each have an hourly limit. A turn a limit refuses is `chat.refused`, and one that ends without a reply is `chat.failed`; neither fails a goal. The status names the chatbot's model and says whether the conversation leaves the machine, from its adapter's declared network (FR-ENC-5).

**Long-running work under one root goal (D-80).** A piece of work that spans several goals, sessions or packs is a root goal opened to stay open (`goal.submitted` version 5). It belongs to no pack: its events are in the kernel's scope, and it wakes no role, the orchestrator included. A later goal is filed under it (`goal.submitted` version 6, with `under`), by the human or by the model client that opened it, for its pack or, with none named, for the orchestrator. A filed goal is a root of its own, so its pack's root-goal limits, the depth limit and every total keyed by the root goal keep their meaning; the open root adds its own budgets, on the total of everything filed under it over its whole life. Those are policy for that root (`policy.changed` version 3, naming it), starting from the installation's `open_root.budget.*` keys; they are checked beside the packs' and the daily ones, and when they run out the work is held for the human as for any budget (B-84). An open root is not completed when its goals finish, and stays open across restarts. The human, or the client that opened it, closes it (`goal.closed`): it takes no new goal, and the goals under it run to their end. Only the human reopens it (`goal.reopened`), setting its budgets again under one signed statement; what it spent before still counts. While it is open, what its goals refer to is kept from expiring (D-60). `status` lists each open root, its goals and its spend.

**Earlier results (D-81, D-86).** A role in a goal filed under an open root is given, in the steady part of its input, the list of the goals filed under that root before its own, oldest first, each followed by the goals the orchestrator routed for it. The list is built by code from the log, with no model call. Each entry has a handle the kernel assigns from its place (`e3`, and `e3.2` for the second goal of its routing), its pack, its description and its outcome (completed with its summary, failed with its reason, unfinished, or not started), the text cut at 300 characters. A role in a routed goal also has a handle for each goal it comes after (`b1`, …), beside the cut result it is given (D-86). Handles never change during a goal's life. The role asks for one whole result with `{"goal_result": "<handle>"}`. The kernel checks it: a handle the role was not given, a goal that never started, failed, has not finished or handed in no work of its own (a routed request, whose routed goals are named instead), and a result already loaded on that line of work are each rejected as invalid output, with the reason. Otherwise it logs `result.loaded`, naming the goal and the hash of its work, or `expired` when that content expired under retention, and invokes the role again. The result is a step of the line of work from then on, at the place it was loaded, so loading one moves nothing before it in the input (B-73). Its content is referred to by an event of an unfinished goal, so retention keeps it while the goal runs. An input the kernel would send past the protocol's 8 MiB line is rejected before the agent is sent it, with the size in the reason. The orchestrator is given neither list (D-46).

### 4.13 Human console  [FR-HUM]

Answer escalations, change policy, engage the kill switch, read and search the log, follow an event to its causes and effects, see a goal's tree of tasks and goals, review sampled actions (FR-POL-8, D-61) and proposed knowledge updates (FR-HUM-4), replay an invocation, and check the hash chain and the signatures in it. The kernel exposes these as typed operations over one local channel, a named pipe only the user's account can open (D-32). Every front end is a separate client of that channel: first a command line, later whatever shape is chosen (Q-18), with no kernel change. Until an owner device is enrolled, this channel is the authority channel, and a class 3 action is rejected rather than escalated (D-58). Once one is, every authority operation on it must be signed by an enrolled device (chat stage B, D-64 to D-68; section 10).

**The dashboard (stage C, D-93 to D-95).** `byleave dashboard` starts `byleave-dashboard`, a program of its own and a client of the human channel like `byleave`, and opens the browser on the link it prints. The server listens on the loopback address only, on a port the system chooses.
- **Who may ask.** The link holds a secret that works once. Using it sends the browser to the pages with a session token in the address's fragment, which the browser never sends to a server; the page keeps it and sends it in an `Authorization` header. The browser holds no cookie for the server, so a page of another site has nothing it can make the browser send. A request whose `Host` is not `127.0.0.1:<port>`, whose `Origin` is another, or that the browser marks as from another site (`Sec-Fetch-Site`), is refused all the same, and so is a request with no session or a wrong one.
- **What it offers.** The reads: the status, a goal's tree, a search of the log (forward from a sequence number, or backward from one, D-110) and the trace of an event. Of what changes something, only what decides nothing (D-65): entering a goal, filing one under an open root, cancelling a goal and engaging the kill switch (part 2), and saying something to the chatbot (part 3). A body with a field the route does not take is refused, and nothing else is sent to the kernel.
- **Decisions** (part 2, D-94). An escalation's answer and the release of the kill switch are handed over to `byleave`. The page sends the escalation's identifier and one of its options, or `{"release": true}`, and nothing else; the server checks against the kernel's status that the escalation is pending and the option is its own, or that the switch is engaged. It then starts the `byleave` beside it in a console window of its own (`byleave answer` or `byleave release`, with the server's own data folder and `--window`), each value an argument of its own and no command interpreter between. `byleave` takes the window's console, asks the kernel to prepare the statement, shows the kernel's view and asks for Windows Hello, as on the command line; with no device enrolled it sends the decision as it does today. Closing the window or refusing the prompt sends nothing, and the card stays pending until the kernel's events say otherwise. The server has no route that sends an operation D-65 lists.
- **Changes.** The server reads the status, which names the last event in the log (`last_seq`), and holds one subscription to the kernel after it. It passes each new event to every open page as a summary (its `seq`, identifier, type and goal) on a stream the page keeps open, and the page reads the views again. When the kernel stops, the pages are told; the server tries again only when a page is loaded or the owner chooses to reconnect. Nothing on either side runs on a timer.
- **Chat** (part 3, D-90). The chat view reads the conversation from the log (the `chat.*` events), so every session shows the same one, and reads more when the stream names a new one. What the owner and the chatbot say is drawn as text, in a bubble; a card is drawn only from the kernel's own events (`chat.handled`, `chat.goal_finished`, `chat.refused`, `chat.failed`) and from the escalations of the status, so nothing a model writes can make one (FR-OWN-3). Above it, the status's statement of which model the chatbot uses and who can read the conversation (FR-ENC-5).
- **Pages.** The built-in pages are plain files compiled into the server. They set every text from the kernel as text, never as markup, and draw an escalation's card from its fields. Every answer forbids the browser to sniff its type and allows only the server's own scripts. `--pages` serves another folder instead (D-93), with the same routes and refusals. `--settings` names one file such pages may read and replace through `/api/settings` (D-111): a JSON object of at most 64 KiB, written whole, with no schema from the kernel, and outside the folder of pages so that it is never served as one. It changes nothing in the kernel.
- The server stops when the `byleave` that started it exits.

**Phones (stage C part 4, D-104).** The human channel pairs a phone's browser with the dashboard. `pair_phone` names the phone and gives the SHA-256 of a one-time code; it is an authority operation, signed once a device is enrolled, and logs `phone.paired` with the time by which the code must be claimed, ten minutes on, and a timer from the clock for it. `claim_phone` brings the code and the SHA-256 of the session token the phone will keep; within the time, and once, it logs `phone.claimed`. Every failed claim gets the same answer. `unpair_phone` removes a phone, unsigned, and logs `phone.unpaired`. `phones` lists every phone ever paired, with its session's hash while it is claimed and not removed. Only hashes reach the log; the kernel keeps neither the code nor the token. A model client and the chatbot are refused all four (D-57). The global policy key `phone_idle_days` (30 by default) is how long a phone may go unused; the status gives it, and the dashboard's network server applies it.

**The network dashboard (stage C part 4, D-104 to D-106).** `byleave-dashboard --listen ADDR:PORT --host NAME` is a second server, started at sign-in, on the private network's address. It answers only that address and its names, and writes its link to `dashboard-network.json` in the data folder. If the address is not up it exits, and the sign-in task starts it again. A phone brings the code to `/?pair=CODE`; the server claims it with the SHA-256 of a new session token and sends the token to the page in the fragment. The server knows phones' sessions only by those hashes, read from `phones` and the subscription. A phone reads, enters and cancels goals, engages the kill switch and chats. It decides nothing: the network mode has no launcher, refuses `/api/handover`, and `/api/me` tells the pages to send decisions to the desktop. `phone.unpaired` ends that phone's streams and its next request gets `401`. The server removes a phone unused for longer than `phone_idle_days`, checked when a request or an event arrives.

**The phone app (stages D and F, D-119, D-123, D-124; part 1: #140).** An Android app, `android/` (Gradle with its wrapper, Kotlin, Compose, minSdk 30), that shows the network dashboard's own pages in a WebView. It pairs as the phone's browser does: it opens the desktop's pairing link (scanned as a QR with ZXing, or typed), takes the session from the redirect's fragment, keeps it encrypted under a key in Android's keystore, and gives it to the pages under their localStorage key before they load. Only the dashboard's origin loads in the app; another link opens in the system browser. Its own request, `/api/me` with the session, on each return to the app and each page, says whether the phone is still paired: a `401` clears the session and shows pairing again. Its native screens are named and coloured by the dashboard's design file, `GET /design.json`: the `--pages` folder's, or a built-in default (version 1: a `name`, an optional `icon`, and seven colours under fixed names, `#rrggbb`); a file the app cannot read leaves its default theme. No Google component is in it: a dependency from Google Play services or Firebase fails the build. **Notifications (part 2, #141).** A foreground service of type `specialUse` (`ConnectionService`; not `dataSync`, which Android 15+ stops after 6 hours in 24) keeps `GET /api/events` open over the mesh and raises the notifications itself, with no push server. The dashboard writes `: keepalive` on every stream that sent nothing for 25 s; with no byte for 60 s of the app's awake time the app reconnects, with backoff from 1 s doubling to 60 s, which a connect resets, and a new network reconnects at once; it holds no wake lock. Only `log` frames notify: `escalation.raised` and `action.escalated` → "Needs you" (high importance), a root goal's `goal.completed` or `goal.failed` → "Finished" (low), each keyed by its event's id (the last 500 kept); a goal is a root when `/api/tree?goal=` gives it no `parent`, or when that cannot be read. An `escalation.answered`, and each connect, re-read `/api/status`: escalations no longer waiting lose their notification and reminders, waiting ones not yet raised are raised, and after a reconnect `/api/search?type=goal.*&after=` gives the goals finished meanwhile. Reminders are `AlarmManager` alarms at half an escalation's deadline (from its raising to `fails_at_ms`) and one hour before it when that is later; at fire time the app asks the status, skips one answered, and reminds anyway when it cannot ask; each start of the service schedules them again, since Android drops alarms on a restart. The app's requests use a new connection each (`Connection: close`), because the dashboard answers an idle kept-alive connection with `408`. Every notification is the distribution's name and fixed words (FR-NTF-3). A clean end of the chunked stream, or a `401`, means the phone was removed: the app forgets the pairing and stops the service. The permanent notification reads "Connected to *name*", "Reconnecting…", or, after 3 failed connects with a network up, "Can't reach *name*. Is Tailscale on, in this phone user?": Tailscale's VPN covers only its own Android user's apps. **Enrolment (part 3, #142).** Settings, "Approve from this phone", makes an RSA-2048 key in Android's keystore that needs the user for each use: fingerprint-only, and retired by a fingerprint added, when the phone has a fingerprint; screen-lock-only when it has none (Android binds a key the screen lock can unlock to it, so it would never be retired). It offers the key's DER `SubjectPublicKeyInfo` to the network dashboard (`POST /api/phone/key`), shows its short fingerprint (the first 8 bytes of SHA-256, as 4 groups of 4 hex digits), and shows "Approvals on" once a phone's `GET /api/me` gives `enrolled`. The network server keeps the offers in `phone-keys.json` in the data folder, which it alone writes and empties at its start; the desktop's Phones view lists each phone's offer and whether it is enrolled, and "Enrol…" hands `EnrolPhone` to `byleave device enrol-phone`, which reads the key from that file, shows the fingerprint it computes, and signs `EnrolDevice` with this computer's device under Windows Hello. The kernel is unchanged: a device enrolled by a device. Removing a phone whose device is enrolled hands its revocation to `byleave device revoke` once it is unpaired. **Approvals (part 4, #143).** The phone decides what the dashboard decides, answering an escalation and releasing the kill switch, and also revokes a device (D-124). It signs through two relays of the network dashboard: `POST /api/sign/prepare { request }` passes `Prepare { request, device }` to the kernel for a phone whose name is an enrolled, unrevoked device, with that device and for those three kinds only, and returns the kernel's statement (its exact string), challenge, expiry and view; `POST /api/sign/send { challenge, signature }` passes `Signed`. The server builds no statement and chooses no answer; `may_relay` is what it carries beside `may_send`, which stays as D-94 has it. The app draws what it is about to sign with `by-your-leave-approval`'s `relayed` view, in Rust through JNI (`crates/by-your-leave-approval-android`, built by cargo-ndk for arm64-v8a and x86_64): what decides from the statement alone, who asked, the question and a role's words from the prepare's view, under the desktop's labels. "Confirm with fingerprint or PIN" opens the system's `BiometricPrompt` over the key's `Signature`; the statement's exact bytes are signed and the hex signature sent once. After a refusal the app reads the kernel's state again to close the screen, offer "Prepare again" or turn approvals off; after a send with no answer it reads the outcome and never sends again. "Waiting for you" lists the escalations `/api/status` reports as waiting, and "Needs you" opens it. The pages' escalation card on an enrolled phone shows "Open in the app", which calls `window.ByleaveApp.openWaiting(id)`: the bridge's only method, given through a web message listener and a document-start script to the dashboard's origin only, in the top frame, taking only a UUID; it opens the native screen and can neither prepare, sign nor send.

### 4.14 Projects and the tool sandbox  [D-40, D-44]

**Projects.** A goal names its project (D-40). The owner may name the project of a pack's goals in the configuration, as `pack_projects` (D-113): a goal for that pack that names no project gets it, by whatever way it is submitted, and its `goal.submitted` records `project_from: "config"` (versions 8 to 11 are versions 2, 3, 6 and 7 with it). A goal that names a project keeps its own; a routed goal takes its routing's project, else its pack's configured one, else its parent's. A pack's `pack.json` cannot name a project. The installation names the folder projects live in once, as `projects`, and may name single projects outside it by path, as `project_folders` (D-82): each a name and the absolute path of a git repository with a `.git` folder of its own. A name there is found there first. Every tool call carries the project's name and its folder (`project_dir`). For a repository the owner also works in, the owner gives the kernel a clone of its own in the `projects` folder and pulls the kernel's commits from it (Q-33); a project named by path is for a repository the kernel works in alone. A project is a versioned workspace; today its only backend is a git repository, to be revisited at the second pack (M6) and when a pack uses another engine. A project name is one plain folder name, checked when the goal is submitted.

**The project-write convention.** A tool that changes a project follows these rules, so that every change can be undone and no two tools trip over each other:

1. Hold the project lock, `.git/byleave-project.lock`, for the whole call.
2. Make one commit per action, and report it in the result. A tool need not set who the commit is by: the kernel gives every tool the installation's identity, `commit_identity` in the configuration, as git's `GIT_AUTHOR_*` and `GIT_COMMITTER_*` variables, which git takes first, and the tool sandbox sets the same in every container (D-74). Without it, commits are by `By Your Leave <byleave@localhost>`. The identity in force is logged as `commit_identity.changed` whenever it changes.
3. Undo is `git revert` of that commit.
4. Never rewrite history, and never leave changes uncommitted.
5. Keep the line-ending rule in the repository's own `.gitattributes`, not in a user's git settings, which a tool in the sandbox never reads.
6. Never write into `.git` on a role's behalf, and judge a path by where it really leads, not by how it is spelled. On Windows a trailing dot, a stream suffix (`:`) and a short `8.3` name all reach the same folder (B-97).
7. Keep the git variables the kernel gives. Besides the identity, every tool on the host gets the guard (D-76): an empty hooks folder, and settings that stop git starting a program the repository names (`core.fsmonitor`, `core.sshCommand`, `core.pager`, `core.editor`, `commit.gpgSign`, `diff.external`, `credential.helper`). A `git diff` that prints a patch then fails; pass `--no-ext-diff`.

The workspace tool (D-31) is the reference implementation, and a tool that writes what the workspace tool cannot (images, audio) follows the same rules. The kernel's own git on a project, the host's half of a sandboxed tool's sync, runs with the same guard and names the project's work tree and git folder.

**The tool sandbox.** A tool whose declaration says `"sandbox": true` runs code a role wrote, so it runs in a Linux container (`docker run`), not as the user. Where its own tool runs is not a guarantee a prompt can give: the container is.

- **What it starts with:** no network (localhost included), a read-only root, no capabilities, no new privileges, an unprivileged user and a scratch `/tmp`.
- **What it sees:** its own folder at `/tool`, read-only, and the project's clone at `/project`; for an adapter that declares `"supply": true`, its project's supply folder at `/supply`, read-only (D-83). Nothing else of the machine: no profile, credential, screen or host folder.

**The supply folder (D-83).** A project's own test suite needs the project's dependencies, and the tool sandbox has no network. The installation names a `supplies` folder once, as it names `projects`; each project has its own, `<supplies>/<project>`, which the kernel makes when first needed and never reads (invariant 12). An adapter that declares `"supply": true` gets it as `supply_dir` on every call that names a project: a host adapter the folder itself, which it may write; a sandboxed one `/supply`, mounted read-only. A call that names no project gets none, and an adapter that does not declare it sees nothing new. An installation that names no `supplies` folder refuses, at start, an adapter that declares one. The split is the pack's: a host tool downloads what a project's lockfile names, checks each hash and runs none of it, declaring its network (D-77); a sandboxed tool installs from `/supply`, offline, into a folder of the clone the commit's `.gitignore` covers, which the clone keeps between calls.
- **Its image:** the installation names it per adapter (`tool_sandbox.<adapter>.image`), and may name one per project (`tool_sandbox.<adapter>.projects`, D-114): a call for a listed project runs in its image, any other call in the adapter's. Listing a project creates nothing for it. `projects` needs 0.17.3 or later: an earlier kernel refuses it as a field it does not know and does not start. The kernel never fetches an image. The image a call ran in is logged as `image` on `action.executed`, `action.failed` (once the call reached a container) and `action.undone`.
- **Its state (D-71):** `unproven`, `proven`, `unavailable` or `unsafe`, and a sandboxed call (classify, execute, undo) runs only while it is `proven`. The call is the binding gate, not the start.

**Proving it.** A proof shows all of the above from inside a container started exactly as a tool's, a supply folder mounted at `/supply` included, for every image the sandboxed tools the loaded packs grant can run in, defaults and per-project ones. No folder under `/supply` may be writable. It is attempted:

- at start and at a pack's load, when a loaded pack grants a sandboxed tool; a sandboxed adapter that is only registered is never proven, and the engine is never called for it;
- before a sandboxed call, when the state is `unproven` or `unavailable`.

What it finds, and what follows:

- **Engine, image or program missing:** `unavailable`. The kernel starts and a pack loads anyway, and both say so. An approved action is held for the human, who answers `retry` (prove again, and run the action if the proof passes) or `stop` (reject it); with no answer by the escalation deadline it is rejected. An undo is refused, with the reason and the time its undo window has left: the window does not wait for the sandbox (P-31). An action whose tool classifies its own calls in the sandbox is held the same way before it is classified, and is classified only once a retry proves the sandbox: it is never rated up for want of a class.
- **A project's own image missing** (D-114): the proof passes for the rest and lists it as `missing`. Only that project's calls through that adapter wait, held or refused as above with a reason naming the image; each checks the image again, and once it is there the sandbox is proven again before anything runs in it. A missing default image makes the whole sandbox `unavailable`, as above.
- **A route open:** in any image, a project's own included. At start, the kernel refuses to run (NFR-SEC-4). Later, `unsafe`: every sandboxed action is rejected with no hold, and nothing but a restart whose proof passes clears it.

**While proven.** Before each sandboxed call the kernel reads the engine's identity: its ID and its engine and kernel versions, in one `docker info` (about 0.3 s). A change sets the state back to `unproven`, and a failed read sets it to `unavailable`; either way the call then proves it again. So does a proof older than `tool_sandbox.max_age_seconds` (an hour unless set), measured between event timestamps, the proof's and the newest event's, so nothing polls. A sandboxed call that fails while the engine no longer answers also sets `unavailable`. Every change of state is logged as `tool_sandbox.changed`.

**The clone and the syncs.** The clone lives in a Docker volume, one per project, because a host folder mounted into a container is five to ten times slower for programs that read many files (`docs/spikes/C-1-containers.md`). The host repository stays the authority. For each call, holding the project lock:

1. **In.** The clone is reset to the host's `HEAD`; files the commit's own `.gitignore` covers, such as an engine's cache, stay. Code a role wrote may have changed the clone in an earlier call, a simulated run's included, so nothing of its git folder is trusted (D-84): before any git runs, the folder is rebuilt but for its object store, which keeps only loose objects and packs and is verified against their names (`git fsck`), fetched again if any fails. The working tree's own rules are not trusted either: every `.gitignore` and `.gitattributes` the commit does not hold goes, those it holds are written out from it, and every untracked file the commit's rules do not ignore goes, nested repositories included. Unchanged files keep their modification times.
2. **Run.** The tool runs in the clone and commits there.
3. **Out.** After `execute` of an action above class 0, and after `undo`, the tool's new commits come back as a bundle and the host repository is fast-forwarded to them by the user's own git. A tool that left changes uncommitted or rewrote history fails, and nothing comes back. An action of class 0 only reads (invariant 7), so nothing comes back from it, whatever code a role wrote did in the clone; the next sync in sets the clone back (D-84).

Every sync, in or out, refused or not, is logged as `project.synced`, before the action's outcome.

## 5. Event model

### 5.1 Envelope

Every event has these fields.

| Field | Meaning |
|---|---|
| Event ID | Unique identifier |
| Sequence | Position in the log, strictly increasing |
| Time | When the kernel appended it |
| Type | From the catalogue below, or a pack subtype |
| Schema version | Version of this type's payload schema |
| Root goal ID | The goal the human or orchestrator originally submitted |
| Goal ID | The goal or sub-goal this belongs to |
| Task ID | The task within the goal, if any |
| Caused by | The event that led to this one |
| Pack | The pack under which it occurred, or kernel |
| Actor | Who produced it: human, orchestrator, kernel, role, or tool. For a role: role name, model identifier and version, skill versions in context |
| Trust | Authoritative (goal-setter, human, kernel), proposal (accepted role output), or observation (from the environment, untrusted). Derived by the kernel from the actor, never supplied by whoever produced the event |
| Payload | The content, or references to stored payloads by content hash |
| Previous hash | Hash of the previous event. Reserved from the start, filled and checked from M8 (FR-LOG-6) |

The envelope is the decision that is hardest to change, because the log cannot be rewritten. Payload schemas are versioned so that types can evolve.

### 5.2 Kernel event catalogue

| Group | Types |
|---|---|
| Goals | `goal.submitted`, `goal.completed`, `goal.failed`, `goal.cancelled`, `goal.closed`, `goal.reopened`, `goals.routed` |
| Planning | `plan.created`, `task.assigned`, `task.completed`, `task.failed`, `task.reopened`, `task.blocked`, `task.resumed`, `task.timed_out` |
| Roles | `role.invoked`, `role.started`, `role.output_rejected`, `skill.loaded`, `model.called` |
| Work | `work.produced`, `check.passed`, `check.failed` |
| Actions | `action.proposed`, `action.classified`, `action.approved`, `action.rejected`, `action.escalated`, `action.executed`, `action.failed`, `action.undone`, `observation.recorded`, `project.synced`, `tool_sandbox.changed` |
| Sampled review | `review.sampled`, `sample.reviewed` (FR-POL-8) |
| Human | `escalation.raised`, `escalation.answered`, `policy.changed`, `killswitch.engaged`, `killswitch.released` |
| Model clients | `client.refused` (D-57) |
| Chat | `chat.said`, `chat.replied`, `chat.handled`, `chat.goal_finished`, `chat.refused`, `chat.failed` (D-90, D-100) |
| Owner devices | `device.enrolled`, `device.revoked`, `authority.refused` (D-64 to D-67) |
| Phones | `phone.paired`, `phone.claimed`, `phone.unpaired` (D-104) |
| Learning | `knowledge.proposed`, `knowledge.accepted`, `knowledge.rejected`, `knowledge.reverted` |
| Audit | `replay.finished` (FR-AUD-2), `retention.applied` (D-60) |
| Time | `timer.set`, `timer.fired` |
| Setup | `pack.loaded`, `pack.removed`, `tool.registered`, `model_adapter.registered` (D-77), `skill.registered`, `commit_identity.changed` (D-74) |

Packs add subtypes, for example a content pack's `draft.produced` as a subtype of `work.produced`. The kernel acts on the kernel type and ignores the rest.

## 6. Proposal lifecycle

1. An event is appended. The dispatcher finds a role hooked on it.
2. The role runtime assembles context and calls the model through the gateway. `role.invoked` and `model.called` are logged.
3. The role returns a proposal: a plan, a work product, an action, a verdict, a request for a skill, a knowledge update, a need, or an escalation.
4. The kernel validates it against the output schema and the pack's grants.
5. Invalid: `role.output_rejected`, bounded retry, then failure.
6. Valid: the kernel appends the corresponding event. Only now can it trigger anything else.

## 7. Action lifecycle

1. `action.proposed`: a doer asks to use a tool with given arguments.
2. `action.classified`: the gateway assigns class 0 to 3 from the tool's declaration and the arguments.
3. The policy engine checks threshold, budgets, rate and cumulative limits, and the kill switch.
4. One of:
   - `action.approved` then `action.executed` or `action.failed`
   - `action.escalated`, the task waits, then `escalation.answered` leads to approval or rejection
   - `action.rejected`
5. `observation.recorded`: the result, marked untrusted.
6. If the tool declared an undo window, a timer is set. Until it fires, the human may have the action undone through its tool, logged as `action.undone`.

Reads follow the same path. They are class 0 and pass without delay, but they are still recorded.

## 8. Irreversibility model

The measure is the **cost of return**: the least effort needed to bring things back to the prior state, or one that would be accepted as equivalent.

| Class | Meaning | Examples |
|---|---|---|
| 0 | No side effects | Read, search, analyse |
| 1 | Reversible inside the system | Versioned file edit, creating an event on the owner's own calendar |
| 2 | Reversible at a cost, or only with someone else's help | Refund, correction, spending money or credits, moving a meeting others attend |
| 3 | Irreversible | Disclosure, publication, deletion without backup, physical effect |

What moves an action up: a high cost of undoing relative to doing, a short undo window, the effect leaving the system By Your Leave logs and controls, and needing a third party to undo it.

Rules  [FR-ACT-3 to FR-ACT-5, FR-POL-4, FR-POL-6]:

- The tool declares the class. The agent's opinion is not used.
- Worst plausible case, not expected case.
- Unknown means one class higher. Undeclared means class 3.
- A pack may raise a class in its own scope. Only the human may lower one.
- The same measure is applied to sequences, so that many class 1 actions that add up to a class 3 effect are caught.

Until an owner device is enrolled (chat stage B), a class 3 action is rejected, not escalated (D-58): an unsigned approval proves only that something running as the owner's account answered. Once a device is enrolled, a class 3 action escalates at every threshold, to a signed approval. The approved action then waits its pack's `class3.delay_seconds` (ten minutes unless set), and the human may withdraw the approval until it runs (D-68).

The natural place for the escalation threshold is the boundary crossing: the kernel handles what stays inside the logged system, and the human handles what leaves it.

In domains where nothing can be undone, the limiter stops bounding actions and bounds **exposure**: the worst-case loss from the current state. The policy engine then enforces a risk budget, and the human's role is to set it.

## 9. Orchestration across packs

- The orchestrator splits a request into goals by area, using capability descriptors, and proposes each for one pack (`goals.routed`); the kernel submits them. Independent goals run in parallel. The request is completed when every goal routed for it is, and fails when one fails.
- **Order between routed goals (D-79).** A goal in a routing may have an `id`, and `after` names the goals of the same routing it comes after (`goals.routed` version 2). Code checks that the ids are unique, that `after` names other goals of the list and that there is no cycle, as for a plan; a routing that fails is rejected as any invalid output is. The kernel submits the goals that come after nothing at once, and each other goal once every goal it comes after has completed (`goal.submitted` version 7, whose `item` is its place in the routing). Its roles are given those goals' results (`goals_before` in the context: each one's `id`, pack, description and work), as data from another pack, bounded by the receiving pack's grants and policy, as for a need (section 13). A goal after one that failed or was cancelled is never submitted; the request fails once the goals that did start have finished, and its reason names the goals not started. Packs still never name each other (D-11): only the orchestrator knows the order. Replanning after each goal is left out.
- A role that needs something outside its grants proposes a need (`{"need": {"text": ...}}`). The kernel logs `task.blocked` with the text and no addressee, sets the need's deadline (`deadlines.need_s`), and the task waits.
- The orchestrator, woken by that event, routes the need to goals for packs that can meet it. When every one of them is finished, the kernel logs `task.resumed` with whether the need was met and each goal's outcome, and the role is invoked again with them in its history. A need past the depth limit, or one with no orchestrator to route it, resumes at once as not met. A need with no outcome by its deadline logs `task.timed_out`, and the task fails (D-48).
- **A need the orchestrator cannot route goes to the human (D-112).** When the orchestrator's invocation for a need fails, or it routes the need to no goals, the kernel does not resume the task: it asks the human, in the task's pack and goal (`escalation.raised` version 5, whose `need` names the `task.blocked`; kind `need` in the escalation reads), quoting the need and the reason apart from its own question (D-96). `answer`, with a note, resumes the task with the note as the human's answer (`task.resumed` version 3, `met`, with `answer`), and the role sees it in its history; `retry` invokes the orchestrator again for the need, within the goal's invocation cap, which its invocations count against; `stop` stops the goal. The role is not invoked while the question waits. With no answer by the escalation deadline the task fails, as for any unanswered question. A need already settled, by its own deadline or the goal's end, takes no answer. A page hands over no note (D-94): the dashboard's `answer` opens `byleave`, which asks for the note in its own window.
- Sub-goals carry their parent (`goal.submitted` version 3) and root goal IDs. Depth is bounded by `max_goal_depth` (default 3), and spend per root goal by the root-goal budgets, which every goal of the tree shares.
- Two packs act on one world, so limits exist per pack and globally, per UTC day: `budget.day.spend_micros`, `budget.day.model_calls` and `budget.day.actions` (D-47). Otherwise two packs each within their limits could together exceed what the human would accept.
- A budget that runs out does not fail the work: the kernel holds it as an escalation for the human, who may raise the budget and continue, or stop the goal (B-84). The orchestrator cannot overrule a budget; only the human changes policy.
- A role that keeps repeating itself is held the same way (D-122). A step of a task, an action executed and observed, repeats when its tool, its arguments and its observation are all identical to those of an earlier step of the same task (a plan item's task, or the goal when there is no plan). When `repeat_limit` steps in a row (3 by default; a pack may lower it) each repeat an earlier one, the kernel raises `escalation.raised` version 6, whose `hold` carries `repeat: true` (kind `repeat` in the escalation reads), instead of invoking the role again. `continue` invokes it again and starts the count again; `stop` stops the goal; no answer by the escalation deadline stops it. An action that was not executed is no step. The count is rebuilt from the log on replay, with no model call.
- **The orchestrator has a budget of its own (D-116).** It counts only the orchestrator's own model calls, spend and actions in each root goal, so a long goal of a pack does not stop its routing; the orchestrator's use still counts in the root goal's total, which the packs' budgets check. The owner sets it in the `orchestrator` scope (`byleave policy set KEY VALUE --pack orchestrator`, for the budget keys and the daily ones). When it runs out, the hold names it; on `continue` the orchestrator is invoked again for the need it was routing, which is its trigger, as on D-112's `retry`.
- When a goal is underspecified for the situation found, the gap goes back to the goal-setter as an escalation with options. Filling it is not the pack's decision.

## 10. Trust and process boundaries

| Zone | Contains | Can write the log | Holds credentials | Reaches the world |
|---|---|---|---|---|
| Kernel | Dispatcher, log, policy, gateways, clock, projections | Yes | No | Only via tool adapters |
| Tool adapters | One per tool | No | Yes, its own only | Yes: what it declares, which is not enforced (D-77) |
| Tool sandbox | Tool adapters that run code a role wrote (D-44) | No | No | No: its folder and the project's clone only |
| Model adapters | One per model provider | No | Yes, its own only | Yes: what it declares, which is not enforced (D-77) |
| Agent sandbox | Role runtime | No | No | No |
| Orchestrator | Orchestrator LLM | No | No | No |
| Learner | Learner LLM, a role the kernel hosts (FR-LRN-1) | No | No | No |
| Chatbot | Chatbot LLM, a role the kernel hosts (D-90); its requests are a model client's | No | No | No |
| Console | Human interface, a client of the human channel (D-32) | Only as human events through the kernel | Human's own login; from stage B, the owner device's key, which Windows Hello keeps (D-64) | No |
| Dashboard server | `byleave-dashboard`: the dashboard's pages and the kernel's reads over HTTP, a client of the human channel (D-95) | Only as human events through the kernel: reads, and changes that decide nothing; a decision is handed to `byleave` (D-94), and never from the network mode | No | Loopback, to the owner's browser; in the network mode, the private network's address, to paired phones (D-104) |
| Model client | A chat or other program a model drives, a client of the client channel (D-56), under its own operating-system account | Only as the client's events through the kernel, with orchestrator authority | No | Not through By Your Leave |

An agent with a route to the log's storage breaks auditability whatever its instructions say. This boundary must exist from the first day a role runs.

**Adapters are trusted code (D-77).** A tool or model adapter that runs outside the tool sandbox runs as the user, with the user's files and network, and nothing contains it. The boundary is drawn there on purpose: the sandboxes contain what a role wrote or chose, and an adapter is a program the installation chose to run. Each adapter declares the network destinations it reaches, as `host:port`: a tool adapter in its `tool.json`, a model adapter in the configuration's `adapters` entry. `[]` declares none, and an adapter that leaves it out is shown as not declared. The kernel logs each declaration (`tool.registered`, `model_adapter.registered`) and `byleave status` shows it; nothing checks it. A sandboxed adapter has no network, so it may declare only `[]`.

**How authority is signed (chat stage B, D-64 to D-67).** Once an owner device is enrolled, an authority operation on the human channel runs only with its signature.
- The front end asks the kernel to prepare the operation. The kernel writes a statement:
  - the operation and its arguments;
  - what it decides, as an event's identifier and content hash, or for a policy change the old and new value;
  - the device, an expiry, and a single-use challenge;
  - the head of the log (B-90).
- The front end shows what is about to be signed, from the kernel's view and statement, through one library that every front end uses, `by-your-leave-approval` (D-91): ordered, labelled parts and plain text made from them, with arguments as JSON and every character that changes the direction of text escaped (D-97). Words the kernel quotes from another party, a checker's reasons or a task's failure, come in their own field of the escalation (`quoted`, `escalation.raised` version 4) and are a part of their own, labelled as a role's words and in none of the parts that name what is decided (D-96); a question of those two kinds logged before version 4 is labelled as holding a role's words.
- The device signs the statement after its own prompt: Windows Hello, on the desktop.
- The kernel checks four things: the signature, that the challenge is unspent and unexpired, that the device is still enrolled, and that nothing the statement names has changed. Then it runs the operation it prepared, never one sent with the signature.
- The event that records the decision holds the signature, and `verify` checks every one against the keys enrolled in the log.

The kernel keeps public keys only: nothing the kernel, an agent or a tool can read is able to sign. The first device, and a recovery, need an elevated caller with User Account Control prompting, which a process running as the owner cannot provide alone.

**How the agent sandbox is enforced (D-25).** On Windows, each role invocation is a process in a By Your Leave AppContainer with no capabilities. The OS denies it every file, the registry and the network, except:

- read and execute on the folder holding the agent binary;
- the two pipe ends it uses to talk to the kernel;
- a minimal environment of four variables.

Every agent process starts on By Your Leave's private desktop, in a job with the UI limits, so a window it opens never reaches the user's screen and it cannot read the clipboard (D-44). Windows lets any AppContainer open the user's own desktop and copy the screen from it; By Your Leave cannot close that with the user's rights, so the self-test reports it as a known limit (section 13).

AppContainer alone does not reliably block localhost; that depends on which firewall owns the machine. So By Your Leave installs its own Windows Filtering Platform block on the container, once, with admin rights. The kernel checks the whole boundary at startup and refuses to run if any route is open (NFR-SEC-4). The kernel listens on no TCP port. The one By Your Leave program that does is the dashboard's server (D-95), on the loopback address, and it answers only a request carrying the session its one-time link gave the owner's browser, so even a failed block exposes nothing to an agent. The human channel (D-32) is a named pipe that only the user's account can open; an agent runs as that user but inside the container, and the self-test proves it is refused. The Linux backend arrives with Linux support (D-26).

### Sensitive packs (D-108)

The owner marks a pack sensitive in the installation's configuration (`sensitive_packs`); a pack cannot mark itself. A model is local when its adapter declares a `network` of loopback or mesh (`100.64.0.0/10`) addresses only, and hosted otherwise, undeclared included. A sensitive pack's roles must be bound to local models: the configuration is refused at start and at a pack's load, and the model gateway refuses the call. The kernel then closes each path by which a sensitive pack's content could reach a hosted model:
- **A hosted chatbot** is told that a sensitive goal ended, with its pack, description and outcome, and no result or failure reason. Its reads of a sensitive goal give the status alone.
- **A model client** (`byleave-mcp`, the client channel) is always hosted. It reads a sensitive goal's status alone, marked `withheld`; its events read is refused; and a sensitive escalation's question and what it quotes are replaced.
- **Earlier results:** a hosted role of a later goal is listed a sensitive earlier goal with its outcome and no text, is given a sensitive goal it comes after without its work, and is refused a request to load either.
- **A need:** a sensitive pack's need is not given to a hosted orchestrator. A local orchestrator may route it only to sensitive packs.
- **The learner:** a hosted learner is not woken by a sensitive pack's failed checks. They stay counted for a learner made local.
- **Replay:** a replay on a hosted binding of an invocation whose input held sensitive content is refused.

The owner sees everything, on the dashboard and on the command line.

## 11. Replay

Because roles are stateless and every input is logged, any past invocation can be rebuilt exactly. Replay serves two purposes: explaining a decision, and running the same recorded history against another model to compare them. Replay never executes real actions, and its results are stored apart from the original history.

How it is built (M8):
- When the kernel starts an agent process for an invocation, it logs the exact message it sends as `role.started`. A replay starts a fresh sandboxed agent process and sends it that message.
- **On the recorded responses**, each model call is answered from the log, and the replay reports whether every request was the one recorded.
- **Against another model binding**, the calls go through the model gateway to that model.
- Either way, what the role proposes is kept and nothing else happens to it: no action is classified, approved or run.
- The model exchanges and the proposal go to a replay store beside the log (`replays.db`). The log gains only `replay.finished`, from the human, with the model calls and their cost, which count toward the day's spend.
- An invocation from before M8 has no recorded input, and one whose payloads have expired (D-60) cannot be replayed; the kernel says which.

**Chat replay runs** (FR-BOT-4, dashboard release step 3). `byleave replay --chat` replays every chatbot turn in a window against one or more candidate bindings, so the owner can compare chat models on their own use:
- A turn is a chatbot invocation's first attempt. Its replays go through the path above, one at a time, so the log still gains only `replay.finished`.
- A turn whose input names a sensitive goal is left out for a hosted candidate (D-108).
- The run's record lives in the replay store, beside its replays: its turns, each turn's trigger and recorded reply, and what became of it on each candidate. It expires with them (D-60).
- The run is not history. A restart stops it, and it is then read as `stopped`.
- The dashboard's **Replays** view reads the runs and starts none.

## 12. Reference flows

**Script and calendar.** The orchestrator submits two goals. The content pack plans, drafts with a script-writing skill, fails a length check on a second model, revises, passes. A scheduling pack reads the calendar (class 0), finds it full, and escalates with options. The human picks a slot. The pack creates the event (class 1, under threshold), a checker confirms it, and both goals complete.

**Asset pipeline.** One pack, because code, images and audio share a contract. The planner writes a design spec and an asset manifest. Coder, artist and composer work in parallel against the manifest. Deterministic checks (file format, size, the engine importing the project without errors) run before model-based ones. When every manifest item has passed, the assets are integrated and a headless smoke test with scripted input runs. Nearly everything is class 1 because the workspace is versioned. The real limiter is spend on generation.

## 13. Known limits

- **Detection is not prevention.** The log shows what happened. Only the gateway stops things, and only for what was classified correctly.
- **The human cannot read everything.** Sampling, and escalation on low confidence, are how attention is directed.
- **Checkers share blind spots with doers** when both use the same model. Different models reduce this and do not remove it.
- **Thresholds drift upward** during quiet periods. Policy changes are logged so that the drift can be seen.
- **A clean record does not predict behaviour on new kinds of input.**
- **The hash chain shows alteration, it does not prevent it.** Anyone who can write the log's file can rewrite an event and every hash after it, or cut the log short; the chain catches an alteration that is not followed through to the end. From stage B, each signed decision also names the head of the log when it was prepared (B-90). So a rewrite of anything before the last signed decision is caught, whoever recomputes the chain. What came after it is not covered, and neither is cutting the log short after it.
- **A Windows Hello prompt does not show what is being signed.** Any process running as the owner can ask Windows Hello to sign, and the prompt appears in front of the owner even for a process without the owner's desktop. It asks only whether it is the owner; what the statement holds is shown by the front end that asked. A signature proves the owner was there, not that the owner read the statement. The owner answers a prompt only for a command they started themselves.
- **A Windows Hello PIN can be watched.** A process running as the owner that records the PIN as it is typed may be able to answer a prompt itself. A fingerprint, a face or a hardware key closes this (D-64).
- **User Account Control is not a security boundary,** as Microsoft says of it. The first enrolment and a recovery rely on its prompt (D-67). A process running as an administrator owner that finds a way to elevate without the prompt could enrol a key of its own in a recovery, though the recovery and every device it revokes are logged.
- **The learner is shown untrusted text.** The failures it learns from hold work and reasons that may come from the environment. Its proposal changes nothing until the human accepts it, and a proposal built on such content is marked (FR-SKL-4).
- **A need carries a role's words to the orchestrator.** A role that read untrusted content can phrase a need from it, and the orchestrator turns needs into goals, which are authoritative. What bounds it: the goal runs under its pack's grants and policy, the depth limit, and the root goal's and the daily budgets.
- **An agent process can see the user's screen.** Windows lets any AppContainer open the user's desktop, and from there see its windows and copy the screen. The private desktop keeps an agent's own windows off the screen and the job denies the clipboard, but this route stays open; the self-test reports it as a known limit (D-44). Tools that run code a role wrote run in the tool sandbox instead, which has no such route.
- **An adapter is trusted, not contained.** A tool or model adapter outside the tool sandbox runs as the user, with the user's files and network (D-77). Its declared network destinations are recorded and shown, not enforced, and a declaration may be wrong or left out. What bounds a hostile adapter is the choice to install it.
- **What the commit's own `.gitignore` covers stays in the tool sandbox's clone between calls** (D-44, D-84). Code a role wrote can change it: a `__pycache__`, a virtual environment, an engine's import cache. A tool in a later call may read it, so a check that must judge exactly the commit runs on a fresh export of it, which is the pack's to arrange.
- **A repository's filter, merge and diff drivers still run.** The guard on every git (D-76) turns off the hooks and the settings that start a program, but not the drivers that `.gitattributes` names and the repository's configuration defines: their names are the repository's own, so there is no fixed list to override. A role cannot define one, since no tool writes into `.git` on its behalf, so this matters only to whoever else can write the project's `.git`. While the kernel runs as the owner, that is the owner. If it ever runs under an account of its own (P-25, postponed), a process running as the owner could get code run as the kernel's account this way (Q-30). A test (`known_limit_a_filter_driver_still_runs`) shows the drivers still run, so the day they stop, this limit is taken out.

## 14. Glossary

- **Action:** a request to use a tool. Has effects only if the action gateway executes it.
- **Domain pack:** the declarative bundle that adapts the kernel to one kind of work.
- **Escalation:** a decision passed to the human.
- **Event:** an immutable record in the log.
- **Goal:** what a goal-setter asks for. A root goal is the original request, and sub-goals descend from it. An open root is a root goal that stays open, for one piece of work: goals filed under it are roots of their own (D-80).
- **Goal-setter:** the human, or the orchestrator acting for the human.
- **Hook:** a registration that says "invoke this when that event type occurs."
- **Kernel:** the fixed part of By Your Leave, identical for every domain.
- **Need:** a statement by a pack that it requires something outside its grants.
- **Observation:** information from the environment. Untrusted.
- **Projection:** a read-only view derived from the log.
- **Proposal:** a role's output before the kernel has accepted it.
- **Role:** a stateless, configured agent function: planner, doer, checker, learner, or pack-defined.
- **Skill:** versioned knowledge a role can load.
- **Tool:** a registered capability to act on or read from the environment.
