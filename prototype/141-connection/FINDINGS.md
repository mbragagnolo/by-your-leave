# Prototype findings: does the app's own connection hold on the owner's phone?

> Status 2026-12-27: emulator part done; **the phone run is in progress**.
> The Result section is filled in when its log is back.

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

### On the owner's phone

Pending.

## Recommendation (so far)

- **#141 Behavior, "The service":** `dataSync` cannot keep the stream open
  overnight: the system stops it after 6 hours in any 24. Use `specialUse`
  with its `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` reason. specialUse needs a
  Google Play review, which does not apply: the app is not distributed
  through Play (FR-NTF-2). `remoteMessaging` was the other candidate; its
  stated purpose (moving messages between a user's devices) fits less well.
- The rest waits for the phone's result.

Principles: **Prove It Works** (the spike runs the real foreground service,
the brief's reconnect rules and a real stream over the real mesh on the real
phone; the emulator's Doze control showed it cannot stand in for the phone).
