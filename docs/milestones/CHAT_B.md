# Chat stage B. Signed approvals on the desktop: summary

**Status:** built. Every automated exit criterion has a passing test, in `crates/prospero-kernel/tests/chat_b_exit_criteria.rs`. The tests use scripted models, the real binaries, and software RSA keys from `tests/keys`, made for the tests and enrolled nowhere else. The kernel checks a signature the same way whatever made it (D-64). The last criterion, a check by hand with Windows Hello (`CHAT_SETUP.md`), was made on 2026-11-28 (see "The manual check" below).

Decisions: D-64 to D-69, B-90. Requirements: `CHAT_REQUIREMENTS.md`, FR-AUTH-2 to FR-AUTH-8, FR-DEV-1, FR-DEV-2, FR-DEV-5 to FR-DEV-7.

## What was built

- **Owner devices** (D-64). A device is a name and an RSA public key, as DER `SubjectPublicKeyInfo` in hex, known by its SHA-256 fingerprint.
  - On the desktop the key is a Windows Hello key credential, named `prospero-<installation>-<device>`. The TPM keeps it, it cannot be exported, and it signs only after the Windows Hello prompt.
  - Signatures are RSASSA-PKCS1-v1_5 over SHA-256, checked with the `rsa` crate. Keys under 2048 bits are refused.
  - `device.enrolled` (how: `first`, `recovery` or `device`) and `device.revoked`, each with the signature that made it.
  - `prospero device` lists the devices, and enrols or revokes one.
- **Signing** (D-65, D-66). Once a device is enrolled, an authority operation arrives only as `prepare` then `signed`.
  - Prepare: the kernel answers with a statement, a challenge, an expiry, and its view of the operation. The statement holds:
    - its purpose;
    - the operation and its request;
    - its subject: an event's identifier and content hash, or for a policy change the scope, key, old and new value;
    - the device and its key's fingerprint;
    - the challenge and the expiry;
    - the head of the log (B-90).
  - Signed: the challenge and the signature. The kernel checks:
    - the challenge is waiting and unexpired, and spends it whatever the result;
    - the device is enrolled, not revoked, and has the same key;
    - the signature;
    - the subject is unchanged.

    Then it runs the request it prepared.
  - The decision's event holds `signed`: the device, the key's fingerprint, the statement and the signature. These events have new schema versions with `signed`:
    - `escalation.answered` 2, `policy.changed` 2, `killswitch.released` 2;
    - `action.undone` 2, `pack.loaded` 2, `pack.removed` 2;
    - `knowledge.accepted` 3, `knowledge.rejected` 2, `knowledge.reverted` 2.
  - An unsigned authority request, a refused prepare and a refused signature are logged as `authority.refused` (operation, reason, device).
  - Challenges live in memory: a restart spends them. At most 32 wait at once. Their lifetime is the global policy key `signing.challenge_seconds`, 300 by default (Q-23).
- **What is signed** (D-65): approving or rejecting an action; answering a review, a failed task or a budget hold; policy changes; undo; loading or removing a pack; releasing the kill switch; accepting, rejecting or reverting knowledge; enrolling and revoking devices. Reading, submitting and cancelling goals, answering a role's question, engaging the kill switch, withdrawing, sample reviews and replays stay unsigned. Before any device is enrolled, the channel works as in stage A.
- **Enrolment at the machine** (D-67). The human channel now tells the kernel how each caller is elevated. The kernel reads the caller's token, by impersonating it, and the User Account Control settings. The result is one of three:
  - `No`: not elevated;
  - `Prompted`: elevated, with Windows asking on the secure desktop;
  - `Silent`: elevated without asking.

  The first device and a recovery need `Prompted`, both when prepared and when signed. They are signed by the new key itself. A recovery revokes every device and enrols the new one, logging the enrolment first, so that the revocations it signs are by a device the log knows. A later device is enrolled, and any device is revoked, by a signature from an enrolled one. The last device cannot be revoked.
- **Class 3** (D-68). With a device enrolled, a class 3 action escalates at every threshold.
  - A signed approval of one logs `action.approved` version 2 with `delay_seconds`, its pack's `class3.delay_seconds`: 600 unless set, and set per pack or globally. A pack's manifest may only lengthen it.
  - The action runs when its `class3.delay` timer fires. Timers survive restarts.
  - `prospero withdraw ACTION --reason TEXT` rejects it before then (`action.rejected` by the human). It is unsigned, since it only stops something.
- **`verify`** checks every signature in the log, in order:
  - the device was enrolled and not revoked at that point;
  - the statement is one the kernel writes, for that device and key;
  - the signature verifies;
  - no challenge is used twice;
  - the log head the statement names is still in the log.

  It runs at every start too, so a log whose signatures do not hold is refused. `prospero verify` reports how many it checked.
- **The command line** (`prospero`) signs within the commands that decide something. When a device is enrolled and this machine holds its key, it prepares the request, prints the kernel's view (for an action: the tool, its arguments, its class, its pack and its role), and asks Windows Hello to sign. `prospero device enrol` makes the key, with one prompt, and signs its enrolment, with a second.

## Exit criteria and requirements

| Exit criterion | Requirements | Test |
|---|---|---|
| With a device enrolled, an authority operation unsigned, wrongly signed, or signed by an unknown or revoked device is refused and logged. Before, the channel works as in stage A | FR-AUTH-2, D-65 | `once_a_device_is_enrolled_authority_needs_its_signature_and_refusals_are_logged`; `devices_are_enrolled_and_revoked_by_signature_and_recovered_at_the_machine` (revoked) |
| A signature is spent by its first use, belongs to its challenge, and expires; one made for one action cannot approve another | FR-AUTH-3 | `a_signature_is_spent_once_belongs_to_its_challenge_and_expires`, `a_signed_approval_belongs_to_its_action_and_its_event_holds_the_signature` |
| A signed policy change holds the old and new value, matching `policy.changed`; a value that moved refuses it | FR-AUTH-4 | `a_signed_policy_change_holds_old_and_new_and_fails_if_the_value_moved` |
| The decision's event holds the device and signature; `verify` checks each from the log alone | FR-AUTH-5 | `a_signed_approval_belongs_to_its_action_and_its_event_holds_the_signature`, `no_private_key_is_kept_in_the_data_folder_or_the_log` (offline) |
| The statement and view are the kernel's data: tool, arguments, class, pack, raw events; a model's text changes neither | FR-AUTH-7 | `a_signed_approval_belongs_to_its_action_and_its_event_holds_the_signature` |
| With a device, class 3 escalates; its signed approval runs after the pack's delay; withdrawn, it does not run; delay 0 runs at once | FR-AUTH-8, FR-AUTH-11 | `with_a_device_class_3_escalates_and_its_approval_waits_the_packs_delay`; `policy::tests::with_signed_approvals_class_3_escalates_and_a_pack_only_lengthens_its_delay` |
| The first device only from an elevated caller with User Account Control prompting, signed by its own key; recovery revokes every device; the last cannot be revoked | FR-DEV-2, FR-DEV-6 | `the_first_device_is_enrolled_only_from_an_elevated_caller_and_signs_its_own_enrolment`, `the_channel_passes_on_the_callers_elevation`, `devices_are_enrolled_and_revoked_by_signature_and_recovered_at_the_machine` |
| Enrolment and revocation are logged with the signing device | FR-DEV-5 | `devices_are_enrolled_and_revoked_by_signature_and_recovered_at_the_machine` |
| No private key in the data folder or the log; an agent cannot reach either channel | FR-DEV-1, FR-DEV-7 | `no_private_key_is_kept_in_the_data_folder_or_the_log`; `m2_exit_criteria::agent_process_has_no_route_to_the_log_or_anything_else` |
| (Deferred to stage B) A rewrite before a signed decision is caught even with the chain recomputed | FR-LOG-6, B-90 | `a_rewrite_before_a_signed_decision_is_caught_even_with_the_chain_recomputed` |
| By hand: enrolment with Windows Hello from an elevated `prospero`, an approval signed at the prompt, and no signature without a person | FR-AUTH-6, FR-DEV-1, FR-DEV-2 | Made on 2026-11-28. See below |

## The manual check

Made on 2026-11-28 on the owner's Windows 11 machine, with a TPM 2.0 and a Windows Hello PIN, following `CHAT_SETUP.md`. A kernel ran under the owner's account, not elevated, on a test installation with the `notes` pack of the tests: a scripted writer whose `t.publish` is class 2.

| Step | What was done | Result |
|---|---|---|
| 1 | `prospero device enrol desktop`, not elevated | Refused: "enrolled only from an elevated `prospero`". Logged as `authority.refused` |
| 1 | The same from an administrator terminal, with User Account Control set never to notify (`ConsentPromptBehaviorAdmin` 0, `PromptOnSecureDesktop` 0, as this machine had it) | Refused before any key was made: "User Account Control elevates without asking" |
| 2 | The owner set User Account Control to its default, then ran the same from an administrator terminal | Two Windows Hello prompts. `device.enrolled` (how `first`), signed by the new key. `prospero device` lists `desktop` |
| 3 | From an ordinary terminal, `prospero answer ID approve` on a class 2 action. The first time the prompt was cancelled | `prospero` showed the tool, its arguments, its class, its pack, the role and the goal. Cancelled: "cancelled at the prompt", and nothing was approved. Answered: `escalation.answered` with `signed`, and the action ran |
| 4 | An approval sent straight onto the pipe, unsigned | Refused: "`answer` must be signed by an enrolled device". Logged as `authority.refused` |
| 4 | `prospero answer ID approve` from a task run as the owner without the owner's desktop (Task Scheduler, S4U), with no one answering | The task waited at the prompt until its 2-minute limit stopped it. No `escalation.answered`; the action still waited |
| 5 | `prospero verify` | 53 events, each chained to the one before; 3 device signatures checked |

Found on the way:
- **A background process can put a Windows Hello prompt in front of the owner.** In a first try of step 4, the task's prompt appeared on the owner's screen, and the owner answered it. The approval was then signed and ran. The prompt says only that Windows wants to confirm it is the owner; what is being signed is shown by `prospero`, and a background process shows it nowhere. So a signature proves the owner was present, not that the owner saw what was signed. `ARCHITECTURE.md` section 13 now says so, and `CHAT_SETUP.md` tells the owner to answer a prompt only for a command they started themselves.
- **`prospero device enrol` made the key before the kernel could refuse.** Not elevated, it made the Windows Hello key, was refused, and deleted it. It now checks its own elevation first, and says why before any prompt. The kernel still checks.
- **This machine's User Account Control never asked.** The check needed it set back to Windows' default.
- **The scheduler's time limit stopped the task, not the `prospero` it had started.** That process went on waiting at the prompt, out of reach of an unelevated shell. Answering it later would have approved nothing: its challenge had expired after five minutes, and the kernel had stopped.

## Changed behaviour

- **`Command::Human` carries the caller's elevation**, and `human::Handler` takes it. `Kernel::handle_human` is an unelevated caller; `Kernel::handle_human_from` takes the elevation.
- **The policy view has `class3_delay_seconds`.**
- **`ChainReport` has `signatures`.**
- **`skills::folder_digest`** gives the whole SHA-256 of a folder; `folder_hash` is its first 16 digits, as before. A signed pack load names the folder's whole digest.

## Deferred, and risks

- **A Windows Hello prompt does not show what is signed** (found in the manual check). Showing the statement in the prompt itself would need a signing app of Prospero's own, a stage C or F question.
- **A PIN can be watched**, and **User Account Control is not a security boundary** (`ARCHITECTURE.md`, section 13).
- **The hash chain after the last signed decision** is covered only by the chain itself (B-90).
- **Phones** sign from stage F; until then a phone shows approvals read-only (FR-OWN-6).
- **The approval view in a dashboard** (FR-AUTH-7 in full) comes with stage C. In stage B the command line is the trusted client that shows it.
