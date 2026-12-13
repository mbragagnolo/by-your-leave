# Phones (stage C part 4, D-104 to D-106)

The owner pairs a phone from the desktop dashboard. The phone opens the network dashboard over the mesh. On it the phone reads, enters goals, engages the kill switch and chats, and decides nothing. The owner removes the phone from the desktop.

## Sub-features

- `phone-pair`: "Add a phone" → `byleave pair-phone` → `phone.paired` → a QR code and the link, "valid for 10 minutes".
- `phone-claim`: the link `http://desk.mesh:8123/?pair=CODE` opens the dashboard on the phone, which gets a session (`phone.claimed`).
- `phone-pages`: at 360 px the pages fit the screen. The Phones button is hidden. `/api/me` answers `{"decisions":false,"phone":NAME}`. An escalation shows "Decide on the desktop". An engaged kill switch shows no Release button.
- `phone-no-decision`: `POST /api/handover` from a phone gets `403`.
- `phone-remove`: "Remove" on the desktop, with no prompt → `phone.unpaired` → the phone's page says "This phone is no longer paired".
- `phone-idle`: a phone unused for longer than `phone_idle_days` is removed. This is tested with an injected clock (`part4_exit_criteria.rs`), not driven: it would take days.
- `network-refusals`: the network server refuses a foreign Host (`403`), no session (`401`), a wrong code (`403`), and `127.0.0.1` on its port (connection refused).

## How a user gets to it

- **Desktop:** the `Phones` button in the dashboard's navigation (loopback only).
- **Phone:** the QR code or link the desktop shows, opened on the phone with the mesh connected.
- **Removal:** the `Remove` button beside the phone in the Phones view.

## Driving it

Preconditions: `launch.ps1 -Network` is up and Doctor passes, all six lines `ok`.

- **Pair.** Open the desktop at `state.link`, `click('Phones')`, `fill('input[name=name]', 'pixel')`, `submit('input[name=name]')`. Wait for `.qr img` to load, and read the link from `.pairing code`.
- **Claim.** In a second browser opened with `{ width: 360, height: 780, mobile: true }`, `goto(link)` and wait for `#connection` to read "Connected". Then check `overflows()` is false and `#nav-phones` is hidden.
- **No decision.** From the phone page, evaluate `fetch('/api/handover', …)` with the session from `localStorage['byleave-session']`. Expect `403`.
- **Use.** Enter a goal through `New goal`, and engage the kill switch through `Engage…`. Then the Overview reads "release it on the desktop".
- **Remove.** On the desktop, `click('Phones')`, wait for "In use", then `click('Remove')`. The phone's page reads "This phone is no longer paired".
- **The log.** `byleave log --data D --type "phone.*"` shows `phone.paired`, `phone.claimed` and `phone.unpaired`, each with actor `human`. The removal's reason is "removed from the dashboard".
- **Evidence.** Screenshots of the QR code (desktop), the overview and kill switch at 360 px (phone), the list with the phone in use, and the phone after removal. Add the log transcript and the curl refusals. The worked example is `.verification/62/journey.mjs`.

## Gotchas

- Pairing opens a real `byleave` console window, which stays open until Enter or `stop.ps1`.
- With no device enrolled, the pairing is unsigned. To check the Windows Hello prompt you need the owner's enrolled machine: INCONCLUSIVE here.
- No real phone, mesh or rented server is involved here. That part is the manual check in `docs/milestones/CHAT_C.md`.
- A pending escalation needs a role that escalates. The scripted `notes` pack never does, so the read-only card on a phone is not driven here (tests cover it).
