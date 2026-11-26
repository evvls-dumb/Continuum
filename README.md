# Continuum

Persistent terminals for AI agents.

Continuum is a local MCP server that gives coding agents real, interactive terminal sessions. A terminal keeps its working directory, environment, shell functions, and foreground process across tool calls. Use separate terminals for a frontend, backend, test watcher, or REPL.

## Install

From a checkout with stable Rust and platform build tools:

```sh
cargo install --path . --locked
continuum doctor
continuum setup --all --dry-run
continuum setup --all
```

Restart Claude Code or Codex after setup. Both support user and project installation. See [installation](docs/installation.md) for executable archives, checksum verification, and manual registration.

## Four MCP tools

| Tool | Purpose |
|---|---|
| `terminal_create` | Start a persistent shell and return its ID. |
| `terminal_execute` | Send a shell command, foreground input, or a control key. |
| `terminal_check` | List open sessions or inspect output and command status. |
| `terminal_close` | Stop the session and report what cleanup was verified. |

For example, create a named Bash terminal in your project:

```json
{"name":"backend","shell":"bash","cwd":"/work/project"}
```

Use its returned ID in separate `terminal_execute` calls:

```json
{"id":"term_REPLACE_WITH_RETURNED_ID","command":"cd backend; export APP_ENV=development","wait_ms":500}
{"id":"term_REPLACE_WITH_RETURNED_ID","command":"npm run dev","wait_ms":1000}
```

Save the last `next_cursor` and pass it to `terminal_check` with `mode: "delta"` and a bounded `wait_ms`. Create a second terminal for the frontend or an interactive Python REPL. Send `print(2 + 2)` with `mode: "input"` and `append_newline: true` to the REPL. Send keys such as `CTRL_C` with `mode: "control"`. Call `terminal_close` for sessions you no longer need.

### Dangerous-command warnings

Recognized high-impact shell commands are held before any bytes are sent. The agent explains the risk and asks for approval unless the exact action is already authorized. An authorized call can use `confirm_dangerous: true`. If the user requests it, the agent can disable the advisory for the current server process:

```json
{"warning_action":"disable","confirm_warning_change":true}
```

Use `{"warning_action":"enable"}` to re-enable it. The advisory is enabled on startup and has limited command recognition. Client approvals and local account privileges still apply.

### Compact output

Compact output is the default. It folds exact consecutive repeated lines and a narrow class of monotonic progress bars while preserving unique lines, errors, and partial records. It reports what was omitted. Use `format: "plain"` with the same cursor to read the original normalized page, or `format: "raw"` with a separate cursor to read exact retained PTY bytes. Use `mode: "screen"` for the rendered state of a terminal application.

### Demo

```sh
cargo build --release --locked
uv run scripts/measure.py target/release/continuum --demo
```

On Windows, use `target/release/continuum.exe`. See [verification](docs/verification.md) for measured results.

## Runtime boundary

Sessions live for the lifetime of one Continuum server process. They remain discoverable after agent context compaction if that process survives. A new server starts with an empty registry. Continuum executes with the local account's privileges. Grant access only to clients you trust. See [security](SECURITY.md) and [compatibility](docs/compatibility.md).

```text
Agent ── MCP stdio ── Continuum ──┬── PTY / shell A
                                  └── PTY / shell B
```

[Protocol](docs/protocol.md) · [Architecture](docs/architecture.md) · [Troubleshooting](docs/troubleshooting.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
