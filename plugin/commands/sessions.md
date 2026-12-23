---
description: "List the sessions the cterm daemon currently knows about."
---

The user wants to see the terminal sessions currently tracked by the cterm
daemon. Run:

```bash
cterm sessions
```

for a text table (id, status, opened-at, title, labels), or:

```bash
cterm sessions --json
```

for one NDJSON row per session (same fields plus `shell` and `host`).

If you have a prior session id from an earlier `/cterm:exec` this turn,
include it in the summary so the user knows which one Claude is currently
attached to — along with any `--title` / `--label` you attached when it
was opened; both surface in the listing and in `cterm-web`.

For the full browsable view with per-execution output, point the user at
`cterm-web` (default `http://127.0.0.1:8088`).

Keep the response one short paragraph — this command is a shortcut, not a
full dashboard.
