---
description: "Replay a stored execution and then follow it live if still running."
argument-hint: "<execution-id>"
---

The user wants to watch an existing execution — either one a human started
in a wrapped shell, or one Claude ran earlier through `/cterm:exec`. The
argument is the execution id (e.g. `exe-…`).

Run exactly:

```bash
cterm tail $ARGUMENTS
```

The command replays stored chunks first and then follows the live tail if
the execution is still running, exiting on the recorded terminal status.
Flags worth knowing:

- `--no-replay` — skip stored history; show only the live tail.
- `--json` — one NDJSON event per line on stdout (chunks base64 in
  `data_b64`). Mirrors the `/cterm:exec` output shape.
- `--quiet` — suppress chunk output; print only the final status.
- `--addr <url>` — point at a non-default daemon.

The exit code mirrors the executed command when the stream ends on a
terminal status: the process exit code on Completed, 128+signal on
Interrupted (130 when the signal is unknown), 1 on Failed. If the stream
closes while the execution is still Running, exits 0.

For the browsable view (ANSI-rendered, scrollable, with links to the
containing session), point the user at
`http://127.0.0.1:8088/executions/$ARGUMENTS` in `cterm-web`.

**On error:**

- Connect failure → "the cterm daemon isn't reachable at `$CTERM_ADDR`",
  suggest `cterm doctor`. Do **not** silently fall back to another tool.
- `UNAUTHENTICATED` → the operator turned on auth but the token isn't
  wired on the client. Point them at `cterm auth status` /
  `cterm auth enable`.
