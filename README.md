# Continuum

**Persistent terminals for coding agents.**

Continuum is a local MCP server that gives your agent real terminal sessions. Start a development server, watch a build, or work in a REPL. Each session keeps its working directory, shell variables, and foreground process between tool calls.

[Install](#install) · [Clients](#clients) · [Try it](#try-it) · [Benchmarks](#benchmarks)

## Install

Download the archive for your OS and architecture, verify its `.sha256` file, and extract it. Run the bundled `continuum-install` from the extracted folder. [Archive verification](docs/installation.md#release-archives)

**Linux and macOS** · `~/.local/bin/continuum`

```sh
./continuum-install
```

**Windows** · `%LOCALAPPDATA%\Continuum\bin\continuum.exe`

```powershell
.\continuum-install.exe
```

The installer shows a colored Continuum banner and checks the clients it detects. Press Enter to accept the selection, enter client numbers to choose your own, or type `none` for a binary-only install. Restart your clients after registration and follow their MCP approval prompts.

**From source** · Stable Rust and platform build tools

```sh
cargo build --release --locked
./target/release/continuum-install
```

On Windows, run `target\release\continuum-install.exe`. See the [installation guide](docs/installation.md) for non-interactive options, updates, uninstall, and manual setup.

## Clients

| Client | `setup --agent` | Scope |
| --- | --- | --- |
| Codex | `codex` | User or project |
| Claude Code | `claude-code` | User or project |
| Google Antigravity IDE and CLI | `antigravity` | User or project |
| Cursor | `cursor` | User or project |
| Gemini CLI | `gemini-cli` | User or project |
| GitHub Copilot CLI | `copilot` | User |
| VS Code, OpenCode, Cline, Zed, and other local MCP clients | [Manual configuration](docs/installation.md#manual-registration) | Client-managed |

Continuum installs its bundled workflow skill for Codex and Claude Code. For other clients, the MCP tool descriptions provide the usage instructions.

## Try it

Open a chat in a trusted project and give your agent a task that spans several terminal calls:

> Use Continuum to create a terminal in this project. Run `cd` into a subdirectory, then confirm in a separate call that the working directory persisted. Close the terminal when finished.

| Tool | What it does |
| --- | --- |
| `terminal_create` | Starts a PTY-backed shell and returns its ID. |
| `terminal_execute` | Sends a command, foreground input, or a control key such as `CTRL_C`. |
| `terminal_check` | Lists sessions or reads output, command state, or the rendered screen. |
| `terminal_close` | Closes a session and reports the cleanup it verified. |

Use the returned ID to keep working in the same shell. Pass `next_cursor` back to `terminal_check` to read only new output. Sessions last as long as the Continuum process, including across chat context compaction when the client keeps that process running.

**Command warnings** pause recognized high-impact commands before writing them to the terminal. The advisory respects the user's authorization and can be disabled for the current server process. Continuum runs with the local account's permissions. [Security model](SECURITY.md)

## Benchmarks

Compact output is the default. It groups consecutive repeated lines and supported progress updates, preserving unique lines and reporting omissions. Use `plain` with the same cursor to read the original normalized output, or `raw` with its own cursor for exact retained PTY bytes.

| Windows PTY fixture | Plain tokens | Compact tokens | Reduction |
| --- | ---: | ---: | ---: |
| 120 repeated warning lines | 1,789 | 509 | 71.55% |
| Mixed build logs | 6,062 | 4,275 | 29.48% |
| Unique lines | 2,322 | 2,322 | 0% |
| Native progress updates | 511 | 511 | 0% |

The Windows launch benchmark counted `o200k_base` tokens in complete structured tool results. The median startup and MCP handshake took **11.2 ms**, PTY startup took **202.6 ms**, and a retained output read took **0.31 ms**. Results vary with workload, hardware, and tokenizer. [Methodology and full results](docs/verification.md)

```sh
cargo build --release --locked
uv run scripts/measure.py target/release/continuum --samples 20
```

On Windows, pass `target/release/continuum.exe`. Use `--demo` to try the workflow instead of running the benchmark.

## Project links

[Protocol](docs/protocol.md) · [Compatibility](docs/compatibility.md) · [Troubleshooting](docs/troubleshooting.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
