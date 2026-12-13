# Decisions handed to byleave (D-94)

On the desktop, an escalation's option, the release of the kill switch, and a phone's pairing each open `byleave` in a console window of its own. That window shows what the kernel prepared and signs it with Windows Hello once a device is enrolled.

## Sub-features

- `handover-answer`: an escalation's option → `byleave answer … --window`.
- `handover-release`: Release… → `byleave release … --reason "released from the dashboard" --window`.
- `handover-pair`: Add a phone → `byleave pair-phone … --code-hash HEX --window` (see [phones.md](phones.md)).

## How a user gets to it

- The option buttons on an escalation card in the Overview.
- `Release…` under the kill switch.
- `Add a phone` in the Phones view.

## Driving it

Preconditions: `launch.ps1` is up and Doctor passes. An answer needs a pending escalation, which the scripted `notes` pack does not raise.

- **Release.** Engage the kill switch, then press `Release…`. A `byleave` window opens. With no device enrolled it releases at once, and `byleave status` shows the switch released.
- **Evidence.** `byleave log --type "kill_switch.*"` (or the type the change concerns), and a screenshot of the page's "byleave is open in a window of its own" note.

## Gotchas

- The window waits for Enter; `stop.ps1` closes it.
- The Windows Hello prompt appears only with an enrolled device, so it is not available in the scratch install.
