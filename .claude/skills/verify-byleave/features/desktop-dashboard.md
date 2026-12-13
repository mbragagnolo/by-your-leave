# The desktop dashboard (stage C parts 1 to 3)

`byleave dashboard` opens the dashboard on the loopback address. It shows the overview (the kill switch, escalations, goals, open roots, the day's use), the chat, a New goal form, and the log.

## Sub-features

- `dash-open`: the one-time link → `303` to `/#session=…`, then "Connected to the kernel".
- `dash-goal`: New goal → "Goal entered: <id>", and the goal is listed with status `produced`.
- `dash-kill`: Engage… with a reason → "Engaged: <reason>". Release… is a hand-over (see [decisions.md](decisions.md)).
- `dash-log`: Log → search by type, goal or text, with Next for more.
- `dash-chat`: Chat, with a `chatbot` configured. Not in the scratch configuration.

## How a user gets to it

`byleave dashboard --data DIR` (with `--no-browser`, it prints the link instead). The navigation buttons are `Overview`, `Chat`, `New goal` and `Log`.

## Driving it

Preconditions: `launch.ps1` is up, Doctor passes, and you use `state.link` once.

- **Open.** `goto(state.link)`, then wait for "Connected".
- **Enter a goal.** `click('New goal')`, fill `textarea[name=description]`, then submit. The page reads "Goal entered". Back in the Overview, the goal is listed as `produced`, since the scripted model answers at once.
- **Engage the kill switch.** `click('Engage…')`, fill the field in `form.act`, then submit. `byleave status` then shows the switch engaged.
- **Evidence.** Screenshots at 1280 px, and at 360 px for layout changes.

## Gotchas

- The link works once. Navigating to it again gets `403`.
- The overview draws again on each log event. Wait for text, not for time.
