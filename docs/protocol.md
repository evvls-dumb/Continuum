# MCP protocol

Continuum exposes four tools through local stdio. Results contain machine-readable `structuredContent` with a short text status. Older negotiated protocol versions receive serialized JSON in text content. A client should display or inspect the structured result.

## Create and check

`terminal_create` accepts optional `name`, `cwd`, `env`, `shell`, `cols` and `rows`. The default dimensions are 120 × 30. Accepted dimensions are 10–240 columns and 2–100 rows. `starting` means the process has started but the shell has yet to acknowledge readiness. A successful create returns an opaque ID and a cursor of `"0"`.

`terminal_check {}` lists active and starting sessions. A check with an ID reports lifecycle and command state. On natural exit, the ID can still retrieve recent output until explicit close or capacity pressure evicts its retained history.

| Mode | Read behavior |
|---|---|
| `delta` | Read forward from `cursor`, defaulting to `"0"`. |
| `tail` | Return the most recent slice of retained output. |
| `full` | Start at the oldest retained byte and return one bounded page. Use delta to continue. |
| `screen` | Render the current vt100 screen, including the alternate buffer when active. |

`max_bytes` defaults to 16 KiB and accepts 4–65,536 bytes. It measures bytes before base64 and before compaction. `wait_ms` applies to delta reads and defaults to zero. All cursors are decimal strings. A delta from an evicted cursor sets `history_gap` and resumes at the oldest retained position. `truncated` covers omitted history or remainder of a bounded page. UTF-8 text pages finish on character boundaries. Reads do not consume history.

Compact and plain are views of the same normalized byte stream. Compaction is local to the selected page. Complete consecutive repeated lines retain one exact line plus the count. Monotonic bracketed progress updates retain the first and last frames if all frames fit the pattern. A `compaction` object records bytes saved and omitted records. `plain` strips escape sequences, normalizes CRLF, and preserves standalone carriage returns and backspaces. `raw` returns base64 of exact PTY bytes, including control sequences and internal markers, and has its own cursor. `screen` returns rendered text and a snapshot of the current plain stream cursor.

## Execute

`mode: "command"` is the default. Send a nonempty `command` when the shell is idle. The write is serialized and acknowledged before the tool waits for completion. `accepted` confirms bytes were written, and `submitted_command_id` identifies that write. Later status can refer to the most recently submitted command. The POSIX wrapper runs code in the same shell and reports the captured status. PowerShell and cmd report observed completion with a null command exit code. A missing marker, changed prompt, shell replacement, or interrupt can leave readiness unknown.

`mode: "input"` sends literal UTF-8. Specify `append_newline: true` to send Enter. `mode: "control"` accepts `CTRL_C`, `CTRL_D`, `CTRL_Z`, `ENTER`, `ESC`, and `TAB`. The terminal driver and foreground program interpret these keys. Unix Ctrl+D often signals EOF in canonical mode. Windows console programs may use Ctrl+Z followed by Enter. Ctrl+C may interrupt input, signal a child process, or be handled as a literal key. Check the output and state before continuing.

The server rejects commands while a command is known to be running or submitted. If readiness is unknown, inspect the terminal and use `assume_shell_ready: true` only after establishing that it can accept command input. If acknowledgement times out, the tool returns `uncertain`. A cancelled request may also have written input. Check state and observed side effects before retrying.

### Command advisory

A recognized high-impact command returns a successful tool response with `accepted: false`, `code: "dangerous_command"`, and a reason. Nothing goes to the terminal. When the exact operation is authorized, use `confirm_dangerous: true` on that command. For server-wide management, call `terminal_execute` with no ID and `warning_action: "status"`, `"enable"`, or `"disable"`. Disabling requires `confirm_warning_change: true` and remains in effect until re-enabled or restarted.

## Close

Pass `id` and optionally `force: true`. Graceful close uses a short grace period, then escalates. A repeated close returns the preceding result for recent IDs. `shell_reaped` reports whether exit was observed. `process_tree` is `job_empty` if the Windows job was verified empty, `best_effort` on Unix, or `unverified` when cleanup evidence is unavailable.
