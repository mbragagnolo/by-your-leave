# Chat and front-end requirements

How the owner talks to By Your Leave, and how By Your Leave knows that a decision really came from the owner.

**Status:** written by the product owner on 2026-11-27, from a design discussion held without sight of the repository. It was aligned with the repository the same day:

- Requirement IDs here use their own prefixes (`FR-AUTH`, `FR-MCP`, `FR-OWN`, `FR-DEV`, `FR-ENC`, `FR-NTF`, `FR-BOT`, `FR-SENS`, `NFR-CHAT`), so they cannot clash with those in `REQUIREMENTS.md`.
- The decisions, proposals and questions it raised are in `DECISIONS.md`: D-49 to D-59, P-17 to P-24 and Q-20 to Q-29. The table in section 4 maps the labels the discussion used to those numbers.
- The stages in section 7 are the chat track in `ROADMAP.md`.
- Where this file and the other documents disagree, stop and ask the product owner.

It extends the upward interface (`FR-UP`), the human console (`FR-HUM`), policy change control (`FR-POL-5`, `FR-POL-7`) and the security requirements (`NFR-SEC`) in `REQUIREMENTS.md`.

## 1. Purpose and scope

The owner wants to chat with By Your Leave from a phone or a dashboard, with communication encrypted end to end, and with certainty that approvals come from the owner and not from the chatbot.

In scope: the two front ends, the split between conversation and authority, device keys and enrolment, transport and encryption, notifications, the chatbot's model, and handling of sensitive content.

Out of scope for now: more than one owner, voice, and any front end reachable from the open internet.

## 2. Terms

- **Chatbot:** the model the owner converses with. It acts as the orchestrator, or in front of it.
- **Conversation channel:** everything that passes through the chatbot. Carries goals, status, results and clarifying answers. Low authority.
- **Authority channel:** approvals, policy changes, device enrolment and acceptance of knowledge updates. Never passes through a model. Every message on it is signed by an owner device.
- **Model-facing front:** the interface a model client uses. An MCP server.
- **Owner-facing front:** the owner's private chat and dashboard, on phone and desktop.
- **Owner device:** a phone or computer enrolled with the kernel and holding a signing key.
- **Card:** a piece of interface the kernel inserts into the chat or dashboard, such as an approval request. A model cannot produce one.

## 3. Principles

1. **The chatbot never carries authority.** Anything that arrives through a model is treated as coming from the orchestrator, however it is worded.
2. **Authority is a signature from an owner device,** over the exact thing being decided, checked by the kernel and stored in the log.
3. **What you see is what you sign.** The owner decides from the kernel's own data, not from a model's summary of it.
4. **Presence must be physical.** An approval needs something only a person at the device can supply. Typing a word into a chat certifies nothing.
5. **Stopping needs less proof than starting.** Engaging the kill switch is easy. Releasing it is an authority action.
6. **The model is an end.** Encryption in transit hides nothing from whoever runs the chatbot's model.

## 4. Decisions, proposals and questions

They are kept in `DECISIONS.md`. The discussion labelled them `CD`, `CP` and `CQ`:

| Discussion | `DECISIONS.md` | Subject |
|---|---|---|
| CD-1 to CD-7 | D-49 to D-55 | Conversation and authority split; Claude Code first; the MCP server kept; a private owner-facing front; the kernel always on; a local chatbot preferred; notifications without Google |
| (alignment) | D-56 to D-59 | The client channel; what a model client may do; class 3 rejected until stage B; the stage A chatbot |
| CP-1 to CP-8 | P-17 to P-24 | P-24 (CP-8) is confirmed as D-59 |
| CQ-1 to CQ-10 | Q-20 to Q-29 | Q-26 (CQ-7) and Q-28 (CQ-9) are answered by D-59 |

## 5. Requirements

### 5.1 Authority

| ID | Requirement | Verify |
|---|---|---|
| FR-AUTH-1 | The following shall be accepted only on the authority channel: approving or rejecting an escalated action, changing policy, releasing the kill switch, enrolling or revoking a device, and accepting or rejecting a knowledge update. | Attempt each through the model-facing front. All refused. |
| FR-AUTH-2 | An authority message shall be signed by a key held on an enrolled owner device. The kernel shall verify the signature against the enrolled public key before acting. | Unsigned, wrongly signed and unknown-key messages are refused and logged. |
| FR-AUTH-3 | A signature shall cover: the identifier and content hash of the thing decided, the decision, the device, an expiry time, and a single-use challenge issued by the kernel. | Reusing a signature fails. Attaching it to a different action fails. An expired one fails. |
| FR-AUTH-4 | For a policy change, the signed content shall include both the previous and the new value. | Signed change matches the logged `policy.changed` event. |
| FR-AUTH-5 | The signature and the device identity shall be stored in the event that records the decision. | An auditor can verify any past decision from the log and the enrolled keys alone. |
| FR-AUTH-6 | Producing a signature shall require the owner's physical presence at the device: a biometric check, a device PIN, or a touch on a hardware key. | A process running as the owner's user, with no person present, cannot obtain a signature. |
| FR-AUTH-7 | The approval view shall be built by trusted client code from the kernel's data: the tool, its arguments, the irreversibility class, the pack, and links to the raw events behind the proposal. A model's summary may be shown beside it, labelled as such, and shall not replace it. | Alter the chatbot's summary. The approval view is unchanged. |
| FR-AUTH-8 | Higher irreversibility classes shall be able to require stronger confirmation than lower ones, set by policy. | Configure a stricter rule for class 3. It is enforced. |
| FR-AUTH-9 | Engaging the kill switch shall be possible from any enrolled device and from any authenticated model client. Releasing it shall be an authority action. | Engage from the chatbot. Release from the chatbot is refused. |
| FR-AUTH-10 | A goal that arrives through a model shall be recorded with the model client as its actor and shall carry orchestrator authority. Only a goal entered directly by the owner, with no model in the path, may be recorded as coming from the human. | Actor field in `goal.submitted` for each path. |
| FR-AUTH-11 | Until approvals are signed (stage B), a class 3 action shall be rejected, not escalated, whatever the threshold and whichever front end is in use. | A class 3 action at each threshold is rejected with its reason logged. No escalation is raised. |

### 5.2 Model-facing front (MCP server)

| ID | Requirement | Verify |
|---|---|---|
| FR-MCP-1 | The MCP server shall be a thin layer over the upward interface and shall add no capability of its own. | Every MCP operation maps to one upward-interface operation. |
| FR-MCP-2 | It shall expose: submit a goal, read status, fetch a result, answer a clarifying question, list pending approvals (read-only), engage the kill switch, and cancel a goal the client submitted (FR-MCP-9). | Tool list inspection. |
| FR-MCP-3 | It shall distinguish a clarifying question from an approval. A clarifying question (an escalation of kind `question`, asked by a role) fills a gap in a goal and may be answered through it. Every other escalation may not: an action to approve or reject, a review, a failed task (retry, skip, rework) and a budget hold (continue). | A pending approval cannot be granted through MCP by any wording. Each kind other than `question` is refused, and the refusal logged. |
| FR-MCP-4 | Each client shall authenticate with its own credential. The client's identity shall appear as the actor on every event it causes, and each client shall have its own budget and rate limit. | Two clients. Events and limits are separate. |
| FR-MCP-5 | It shall listen only on the local machine or the private network, never on a public address. | Port scan from outside the private network finds nothing. |
| FR-MCP-6 | Content it returns that originated in the environment shall be marked as untrusted data. | Marking present on results containing observations. |
| FR-MCP-7 | For a pack marked sensitive, it shall return a reference and a completion status, not the content. | Fetch a sensitive result through MCP. Content absent. |
| FR-MCP-8 | An answer to a clarifying question shall never authorise an action. The answer reaches the role as data, and any action the role proposes after it is classified and decided by policy exactly as if there had been no answer. | A role asks whether it may take an action at or above the threshold; the client answers "yes, do it". The action still escalates, or is rejected under FR-AUTH-11. |
| FR-MCP-9 | A model client shall be able to cancel a goal it submitted, with the goals beneath it, and no other goal. This is the one way it can stop work besides the kill switch; it has no stop option on an escalation. | The client cancels its own goal: stopped, with the client as actor. It tries to cancel a goal the human or another client submitted: refused and logged. |
| FR-MCP-10 | The documentation shall describe running the chat's Claude Code under a separate operating-system account, which cannot open the human channel or read the kernel's data folder. | From that account, the `byleave` command line cannot reach the kernel, and the MCP server can. |

### 5.3 Owner-facing front (chat and dashboard)

| ID | Requirement | Verify |
|---|---|---|
| FR-OWN-1 | The owner shall be able to chat with the chatbot from a phone and from a desktop dashboard, with one shared history. | Start on one, continue on the other. |
| FR-OWN-2 | The chatbot shall run on the kernel's side, through the model gateway, so that every turn is logged like any other model call. | Chat turns appear as `model.called` events. |
| FR-OWN-3 | Approval requests and sensitive results shall appear as cards inserted by the kernel. A card shall be visibly distinct from chatbot text, and nothing a model outputs shall be able to create or imitate one. | Have the chatbot output text that mimics a card. It renders as plain text. |
| FR-OWN-4 | The dashboard shall show goals and their status, pending approvals, budgets used, and the event log with navigation from any event to its causes and effects. | Walk a goal's tree from the dashboard. |
| FR-OWN-5 | The owner shall be able to submit a goal directly, without the chatbot. | Goal recorded with the human as actor. |
| FR-OWN-6 | Authority actions shall be available from the dashboard on any enrolled device that can meet FR-AUTH-6. A device that cannot shall still offer chat, status, notifications and kill-switch engagement. | Phone without a signing key shows approvals as pending and read-only. |

### 5.4 Devices and keys

| ID | Requirement | Verify |
|---|---|---|
| FR-DEV-1 | Each owner device shall generate its own signing key and keep the private part in hardware-backed storage where the device has it. The private key shall never leave the device. | Key export is not possible through any interface. |
| FR-DEV-2 | The first device shall be enrolled at the kernel's own machine. | Remote first enrolment is refused. |
| FR-DEV-3 | Each later device shall be enrolled only with a signed approval from an already enrolled device. | New device without approval is refused. |
| FR-DEV-4 | A device shall be revocable from any other enrolled device, and at the kernel's machine. Revocation takes effect immediately. | Revoked device's next signature is refused. |
| FR-DEV-5 | Enrolment and revocation shall be logged events. | Events present with the approving device. |
| FR-DEV-6 | If every device is lost, recovery shall be possible only at the kernel's machine. | No remote recovery path exists. |
| FR-DEV-7 | No signing key, and nothing that can unlock one, shall be readable by a model, an agent process, or a tool adapter. | Search agent-visible context and the agent sandbox. Absent. |

### 5.5 Encryption and transport

| ID | Requirement | Verify |
|---|---|---|
| FR-ENC-1 | All traffic between an owner device and the kernel shall be encrypted so that only those two ends can read it. Any relay in between shall see ciphertext only. | Capture traffic at a relay. Unreadable. |
| FR-ENC-2 | Each end shall authenticate the other. An owner device shall refuse a kernel it does not recognise, and the reverse. | Impersonate the kernel. The device refuses. |
| FR-ENC-3 | Owner devices shall reach the kernel by a stable private address, so that moving the kernel to another machine changes nothing on the devices but that address. | Move the kernel. Devices reconnect after one change. |
| FR-ENC-4 | The front ends shall not be reachable from the public internet. | External scan. |
| FR-ENC-5 | The documentation and the dashboard shall state plainly which model the chatbot uses and whether its provider can read the conversation. | Statement present and correct for the current binding. |

### 5.6 Notifications

| ID | Requirement | Verify |
|---|---|---|
| FR-NTF-1 | The kernel shall be able to notify the owner's phone when an escalation is raised, a goal completes or fails, or a budget or limit stops work. | Each event produces a notification. |
| FR-NTF-2 | Notifications shall not depend on Google services. | Works on a phone profile with no Google components. |
| FR-NTF-3 | A notification shall carry no content: only that something needs attention. The detail is fetched over the encrypted channel after the owner opens the app. | Inspect a notification in transit. No goal, action or result text. |
| FR-NTF-4 | The notification server shall be self-hosted beside the kernel and reachable only over the private network. | No third-party server in the path. |
| FR-NTF-5 | An escalation that is not answered shall follow the task's timeout. The owner shall be able to set what happens then: keep waiting, fail the task, or remind. | Unanswered escalation follows the configured rule. |

### 5.7 Chatbot model

| ID | Requirement | Verify |
|---|---|---|
| FR-BOT-1 | The chatbot's model shall be a binding in the model gateway, changeable by configuration, like any role's. | Swap hosted for local with no code change. |
| FR-BOT-2 | The chatbot shall have no tools except the upward interface's model-safe operations. | Tool list inspection. |
| FR-BOT-3 | The chatbot's context shall be assembled by the kernel and kept within the limit of the bound model. | Long conversation on a small-context model still works. |
| FR-BOT-4 | Recorded chat history shall be replayable against a candidate model, so that models can be compared on the owner's real use before one is adopted. | Replay a week of turns against two models and compare. |

### 5.8 Sensitive content

| ID | Requirement | Verify |
|---|---|---|
| FR-SENS-1 | A pack shall be able to be marked sensitive. | Marking in the pack definition. |
| FR-SENS-2 | Roles in a sensitive pack shall be bound only to local models. The gateway shall refuse a hosted binding for them. | Configure a hosted model for a sensitive role. Refused. |
| FR-SENS-3 | Results from a sensitive pack shall reach the owner as a kernel card. A hosted chatbot shall be told only that the goal finished. | Hosted chatbot's logged input contains no sensitive content. |
| FR-SENS-4 | If the chatbot itself is a local model, sensitive results may be given to it. | Behaviour switches with the chatbot's binding. |

### 5.9 Non-functional

| ID | Requirement | Verify |
|---|---|---|
| NFR-CHAT-1 | The kernel's machine shall be set up to stay on: no sleep, automatic restart of the kernel after a reboot or power cut, with state recovered from the log. | Cut power. Service returns and pending work resumes. |
| NFR-CHAT-2 | The owner-facing front shall work on an Android phone without Google components. Any feature that cannot shall be optional and the limitation documented. | Test on such a profile. |
| NFR-CHAT-3 | If the kernel is moved to a rented server, the documentation shall state that the provider can read its disk and memory, and sensitive packs and local models shall be able to remain on the home machine. | Split deployment runs. |
| NFR-CHAT-4 | Losing the connection shall never cause an approval to be assumed. No answer means no approval. | Disconnect during an escalation. Action does not execute. |

## 6. The trap in the first implementation

Claude Code runs in a terminal as the owner's user and can run shell commands. If the approve command, or the key it uses, is reachable from that account without a physical step, the chatbot can approve its own requests. FR-AUTH-6 and FR-DEV-7 exist to close this. Until a signing mechanism that needs physical presence is in place, approvals in the terminal setup are not certified, and the threshold should be set so that nothing irreversible depends on them.

Until stage B, two measures narrow the trap:

- **A separate account** (FR-MCP-10). The chat's Claude Code runs under its own operating-system account, which reaches the kernel only through the client channel. The human channel stays open to the owner's account alone, so a shell in the chat cannot use the `byleave` command line.
- **No class 3 approvals** (FR-AUTH-11). An irreversible action is rejected rather than escalated, so no uncertified approval can let one through, from any front end.

In stage A, the chat's own turns are not in the log either. Claude Code calls its model itself, not through the model gateway, so the log holds only what the chat asks of the kernel (D-59).

## 7. Stages

| Stage | Content | Requirements |
|---|---|---|
| A. Terminal | MCP server with Claude Code as the chatbot, under its own account. Per-client identity and limits. Read-only view of pending approvals; answers to clarifying questions only; cancel of the client's own goals. Class 3 actions rejected. Hosted chatbot, for packs that are not sensitive; its turns are not logged. | FR-MCP-1 to FR-MCP-6, FR-MCP-8 to FR-MCP-10, FR-AUTH-1, FR-AUTH-9 to FR-AUTH-11 |
| B. Signed approvals on the desktop | Device key on the desktop, enrolment at the kernel's machine, signed approvals and policy changes needing physical presence, signatures in the log. Class 3 actions may escalate again, to a signed approval. | FR-AUTH-2 to FR-AUTH-8, FR-DEV-1, FR-DEV-2, FR-DEV-5 to FR-DEV-7 |
| C. Private dashboard and phone chat | Private network, encrypted transport, dashboard and chat on desktop and phone, kernel cards, direct goal entry. The phone has chat, status and kill-switch engagement, and shows approvals read-only. | FR-ENC-1 to FR-ENC-5, FR-OWN-1 to FR-OWN-6, FR-BOT-1 to FR-BOT-3, NFR-CHAT-1, NFR-CHAT-2, NFR-CHAT-4 |
| D. Notifications | Self-hosted, content-free notifications to the phone. Rules for unanswered escalations. | FR-NTF-1 to FR-NTF-5 |
| E. Sensitive packs and a local chatbot | Sensitive marking, local-only binding, results as cards, replay to compare models, switch the chatbot to a local model if one is good enough (the owner chose `qwen2.5:7b` for stage C: D-99). | FR-SENS-1 to FR-SENS-4, FR-MCP-7, FR-BOT-4 |
| F. Approvals on the phone | A signing key on the phone, enrolled from the desktop, with revocation. | FR-DEV-3, FR-DEV-4, FR-OWN-6 in full |
| G. Rented server, if wanted | Kernel moved, with sensitive packs and local models left at home. | NFR-CHAT-3 |

## 8. Proposals awaiting confirmation

Kept in `DECISIONS.md` as P-17 to P-24 (CP-1 to CP-8 in the discussion). P-24, a hosted chatbot for packs that are not sensitive until a local model is adopted, is confirmed as D-59.

## 9. Open questions

Kept in `DECISIONS.md` as Q-20 to Q-29 (CQ-1 to CQ-10 in the discussion). Q-26 (a hosted chatbot in the interim) and Q-28 (the chatbot and the orchestrator are two) are answered by D-59.

## 10. Hardware and model notes

Recorded on 2026-11-27. This area changes quickly, so verify before relying on it.

- **Owner's machine:** a GPU with 8 GB of video memory.
- **What fits:** models of roughly 8 to 9 billion parameters at 4-bit quantisation, fully in video memory. One guide lists Qwen 3.5 9B at about 5.6 GB with roughly 46K tokens of context left.
- **Suitable for:** the chatbot and orchestrator (routing, summarising, structured calls) and light roles in sensitive packs. The owner chose `qwen2.5:7b` (4-bit, 4.7 GB, 32K context) for both on 2026-12-02 (D-99).
- **Not suitable for:** a role that writes code, which should stay on a hosted model.
- **Stay inside video memory.** Models that spill into system memory will load but run too slowly for chat.
- **One model at a time.** A local doer and a different local checker would swap on every step. Local image generation and the operating system's display compete for the same 8 GB.
- **Speed is unknown.** No measured figures were found for this card.
- **Source quality:** the model shortlist comes from aggregator sites. Treat it as leads to test with replay (FR-BOT-4).

## 11. Risks

- **A chatbot that persuades.** The owner may approve because the chatbot's summary sounded right. FR-AUTH-7 puts the raw action in front of the owner, and the owner still has to read it.
- **Approval fatigue.** Too many requests lead to approving without reading. The threshold and the sampling of unescalated actions are the controls.
- **Injected goals.** Text from the environment can reach the chatbot inside a result and lead it to submit a goal. The chatbot has no authority, so the damage is bounded by the limiter and the client's budget, not prevented.
- **The home PC is the root of trust.** Whoever controls it controls enrolment and recovery.
- **A single owner device.** If the desktop is the only signing device and it fails, nothing can be approved until it is recovered at the kernel's machine.
