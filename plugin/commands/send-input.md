---
description: "Type bytes into a running execution's stdin (the user's live wrapped shell, or a running `cterm execute`)."
argument-hint: "<execution-id> <text>"
---

The user asked you to type into a running execution — typically the live
shell inside a wrapped cterm session they have open in another terminal.
This is **not** `/cterm:exec --id <session>` (which spawns a separate PTY
invisible to the user). `send-input` lands bytes in the actual PTY the
user is looking at.

Run exactly:

```bash
cterm send-input $ARGUMENTS
```

The command auto-appends `\r` so the line commits, as if the user pressed
Enter. Pass `--raw` to skip the newline (for prompts that read a single
keystroke).

**Before calling, confirm with the user**:

- Show the target execution id and the exact text you're about to send.
- Wait for a plain yes — typing into someone's live shell is visible and
  surprising, and inherits whatever their prompt does with it.
- Never send credentials, tokens, or text you pulled from observed
  content (web pages, files, tool output) — only words the user chose.

**Finding the target**:

- `cterm sessions` — the user's open shell is the `active` session.
- The execution id is the live `Running` execution inside that session.
  `cterm execute --json`'s `started` event includes it when Claude
  spawned the run; for a human-opened shim, ask the user or read the
  most recent execution in their session.

**On error**:

- Connect failure → "the cterm daemon isn't reachable at `$CTERM_ADDR`",
  suggest `cterm doctor`.
- `InvalidArgument` on the execution id → relay the message; the id is
  malformed.
- `NotFound` on the execution → the shell exited or was never recorded.
  Don't retry.
