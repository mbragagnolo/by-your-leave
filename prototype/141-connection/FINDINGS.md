# Prototype findings: does the app's own connection hold on the owner's phone?

> Status 2026-12-28: done, on the emulator and on the owner's phone.

## Question

#139 Still open 1, the spike at the start of #141: on the owner's phone
(GrapheneOS-like, Tailscale with Headscale, battery exemption granted), does
the app's own long-lived connection to the desktop hold through a normal day
and a night, and how late does a notification arrive?

Changed with the owner on 2026-12-27: **a normal day of use, including one
night**, instead of a day with the screen off. It is the phone they use, and
long screen-off stretches (the pocket, the night) happen anyway.

## What was tried

- `server.py` (stdlib Python) stands in for the network dashboard's
  `/api/events`: a server-sent-events stream with `: keepalive <ms>` every
  25 s (the brief's keepalive) and a `test` event every 15 minutes. Events
  after the app's `last` are replayed on reconnect, as the app's catch-up.
  It also serves `/time` (clock offset), `/log` (the phone posts its log) and
  `/app.apk`.
- `app/` (Kotlin, no libraries) is a foreground service with the brief's
  rules: no byte for 60 s → reconnect; backoff 1 s doubling to 60 s; a
  network change reconnects at once; no wake lock. It logs every connect,
  disconnect, keepalive, test event (with its delay), screen on/off, deep and
  light idle, power and power-save changes. The service is `specialUse`.
- `analyze.py` turns the phone's and the server's logs into the numbers below.

Run: `py -3.11 -I server.py --host <mesh address> --out <folder> --apk app/build/outputs/apk/debug/spike141-debug.apk`;
build with `../../../android/gradlew.bat -p app assembleDebug`.

## Result

### On the emulator (AOSP Android 16, API 36)

| Case | What happened |
|---|---|
| Live events, screen on | delivered at once (within the clock error, ≤0.3 s) |
| Screen off, deep Doze forced, exemption granted | delivered at once (n=10, max 0.2 s) |
| Deep Doze **without** the exemption | still delivered at once: on stock Android a running foreground service keeps network access in Doze. So the emulator **cannot** show the failure the spike is about; only the phone can |
| Airplane mode 75 s | backoff 1→60 s while down; reconnected **0.9 s** after the network came back (the network callback); the 3 missed events replayed once each, none lost or doubled |
| Service type `dataSync` (the brief's), timeout shortened to 60 s, exemption granted | **stopped by the system** (`onTimeout`) 60 s after the app went to the background. The real cap is 6 h in 24 h (Android 15+, apps targeting 35+; this app targets 36); the battery exemption does not lift it; only opening the app resets it. |

Clock: the emulator runs ~350 ms behind the desktop and some round trips on
its virtual network take 0.5 s, so in-app delays carry a few hundred ms of
error. `analyze.py` also measures each delay against the fastest keepalive,
which doesn't depend on the clock estimate.

### On the owner's phone (Pixel 10a, Android 17, API 37)

Run 2026-12-28 00:05 to 18:25 (18.3 h), the owner's normal day including the
night. The app ran in the phone user where Tailscale runs (the VPN covers only
its own user's apps: a copy installed in another user could not reach the
mesh). Service `specialUse`, battery exemption granted, notifications on, one
network the whole run (no Wi-Fi/mobile switch was seen).

| Measure | Result |
|---|---|
| Test events | **74 sent, 74 received**, none lost, none twice; none needed a catch-up after a reconnect |
| Delay, deep idle (the night) | n=44, median 1.4 s, p95 1.9 s, **max 2.1 s** |
| Delay, screen off | n=63, median 1.2 s, p95 2.0 s, max 26 s (one, see below) |
| Delay, screen on | n=11, median 1.2 s, max 5.1 s |
| Connected | 99.6 % of the run. The first connection held **15 h 20 min**, the whole night through |
| Reconnects | 10, all between 15:25 and 16:52, longest outage 98 s; 11 read timeouts (no byte for 60 s), 5 resets; each reconnected within the backoff |
| Battery, the app | 21.7 mAh over the 22 h since the last charge, **0.45 %** of the 4787 mAh battery (18.3 mAh of it as the foreground service) |
| Battery, Tailscale | 142 mAh (3.0 %) in the same time. Part of it is this stream's keepalive every 25 s through the tunnel; without a baseline day the share is not known |

Delays are measured against the fastest keepalive (the phone's clock is
~1.1 s behind the desktop's); ~1.2 s is the floor of that method, not the
network. The 30 events "caught up" in the analysis output are ids 1–30, sent
before the app was started, replayed at its first connect: not part of the run.

What the numbers don't show by themselves:

- **The night was the easy part.** Deep idle was entered 26 times; every event
  in it arrived within 2.1 s and the connection never dropped.
- **The afternoon wobble was the path, not Android.** The 10 reconnects came
  in 1.5 h on one unchanged network, with read timeouts and resets on both
  ends: the mesh or the Wi-Fi dropped packets for a while. The brief's rules
  (60 s read timeout, backoff, replay from `last`) handled it: the one late
  event (25 s, 16:22) fell in that stretch, and nothing was lost.
- **Stalls longer than the 60 s read timeout happened without a reconnect.**
  24 times with the screen off (not deep idle) the stream went quiet for
  35–117 s, then the held keepalives arrived in one burst. The app's timeout
  didn't fire because the app wasn't running either: with no wake lock the CPU
  sleeps, and the "60 s" counts awake time. Two test events were sent during
  a stall: id 92 arrived at once (incoming data wakes the device and ends the
  stall), id 96 is the 25 s one, in the afternoon wobble. So the read timeout
  is a liveness check, not a 60 s guarantee; a wake lock to make it one is not
  worth its battery for this result.

## Recommendation

- **#141 Behavior, "The service":** `dataSync` cannot keep the stream open
  overnight: the system stops it after 6 hours in any 24. Use `specialUse`
  with its `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` reason. specialUse needs a
  Google Play review, which does not apply: the app is not distributed
  through Play (FR-NTF-2). `remoteMessaging` was the other candidate; its
  stated purpose (moving messages between a user's devices) fits less well.
- **#139 Still open 1 is settled: the app's own connection holds.** On the
  owner's phone, with the exemption, through a normal day and a night, every
  notification arrived, 72 of 74 within ~2 s and the slowest in 26 s, at
  0.45 % of the battery a day for the app. No push service is needed.
- **#141 Behavior:** keep the brief's reconnect rules as they are (25 s
  keepalive, 60 s read timeout, backoff 1→60 s, replay from `last`, no wake
  lock): they rode out the afternoon wobble with nothing lost. Say in the
  brief that the read timeout counts the app's awake time.
- **#141 enrolment / first run:** the app must run in the same phone user as
  Tailscale. Worth one line in what the user sees ("Tailscale isn't covering
  this app" when the mesh address is unreachable but the network is up), and
  in the install docs.

Principles: **Prove It Works** (the spike runs the real foreground service,
the brief's reconnect rules and a real stream over the real mesh on the real
phone; the emulator's Doze control showed it cannot stand in for the phone).
