# The command line and the kernel's log

`byleave` is a client of the kernel's human channel. `byleave run` starts the kernel; the other commands read from it or change it.

## Sub-features

- `cli-status`: `byleave status`.
- `cli-log`: `byleave log --type PATTERN`; `trace`, `tree` and `events` read the log too.
- `cli-policy`: `byleave policy` shows the limits, including `phone_idle_days`. `policy set KEY VALUE [--global|--pack P|--goal G]` changes one, and logs the change.
- `cli-submit`: `byleave submit --data D "text"`.

## How a user gets to it

`byleave` with no arguments lists every command and its arguments.

## Driving it

Preconditions: `launch.ps1` is up. Use `target\debug\byleave.exe` with `--data .verification\_run\data`.

- Run each command in a fresh shell, and capture the command, its exit code and its output to `.verification/<issue>/*.txt`.
- **Confirm by a second path.** After a `policy set`, `byleave policy` shows the new value and `byleave log --type policy.changed` shows the event.

## Gotchas

- "no kernel is running on DIR" means the kernel has stopped. Check `.verification\_run\kernel.err.txt`.
- In PowerShell 5.1, a native command's stderr becomes an error record. Read `$LASTEXITCODE`, and do not run with `$ErrorActionPreference = 'Stop'`.
