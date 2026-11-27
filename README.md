# Continuum

![Continuum logo and wordmark](docs/assets/continuum-banner.png)

**Persistent terminals for AI coding agents.**

Start a dev server, leave a test watcher running, or keep a Python REPL open while your agent edits code. When the agent comes back, it can read what happened and pick up in the same shell, with its working directory, variables, and foreground process intact.

Continuum is a local Model Context Protocol (MCP) server. It gives a coding agent separate, named terminal sessions through four tools.

[Install](#install) · [Try it](#try-it) · [Clients](#clients) · [Benchmarks](#benchmarks)

## When a terminal needs to stay open

Imagine your agent starts the app in one terminal and runs tests in another. While the app keeps serving requests, the agent can collect test output, make a change, and return to the app terminal to see the next log lines. Each session has its own terminal ID and shell state.

```mermaid
flowchart LR
    Agent["Coding agent"] <-->|MCP over stdio| Continuum
    Continuum <--> App["app · dev server"]
    Continuum <--> Tests["tests · test runner"]
    Continuum <--> Repl["repl · interactive Python"]
```

Each session runs in a pseudoterminal (PTY), the same kind of interface a terminal emulator uses to drive interactive programs. That lets the agent type into a running program, send keys like `Ctrl+C`, or check the rendered screen. Sessions last for the lifetime of the Continuum server process. If the client keeps that process running across a chat context compaction, the agent can rediscover its terminals by calling `terminal_check` with no arguments.

## Install

From a release bundle, verify the archive against its `.sha256` file, extract it, and run the bundled installer from the extracted folder. From a source checkout, run `cargo build --release --locked` with stable Rust and your platform's native build tools. [Release downloads](https://github.com/evvls-dumb/Continuum/releases) · [Archive verification and build prerequisites](docs/installation.md)

| Platform | From an extracted bundle | From a source checkout after building |
| --- | --- | --- |
| Windows | `.\continuum-install.exe` | `.\target\release\continuum-install.exe` |
| Linux and macOS | `./continuum-install` | `./target/release/continuum-install` |

The installer detects supported coding agents and preselects them in a numbered menu. Press **Enter** to accept, enter numbers such as `2,3` to choose a different set, or type `none` to install only the binary. The default destination is `~/.local/bin` on Linux and macOS and `%LOCALAPPDATA%\Continuum\bin` on Windows.

Restart your client and follow its MCP approval prompts. The installer also accepts repeatable `--agent` options, `--all` for detected clients, and `--binary-only` for unattended setup. [Updates, uninstall, and manual configuration](docs/installation.md)

## Try it

Open a trusted project with a `src` directory in a registered client and paste this into chat:

> Use Continuum to create a terminal named `app` in this project. Run `cd src`, then run `pwd` in a separate call on the same terminal. Tell me what directory it reports, then close the terminal.

In Bash or PowerShell, `pwd` should report the project's `src` directory. The second call uses the same terminal ID, so the shell is still where the first call left it. For a longer workflow, ask the agent to open a second session for tests while the first runs your dev server.

### The four MCP tools

| Tool | What the agent does with it |
| --- | --- |
| `terminal_create` | Opens a shell and returns its terminal ID. You can set the starting directory, environment, and shell. |
| `terminal_execute` | Sends a command to the shell, types into a foreground program, or sends a control key. |
| `terminal_check` | Lists sessions or inspects output, process state, and the current screen. Pass back `next_cursor` to read the next page of output. |
| `terminal_close` | Closes a session and reports the cleanup it could verify. |

An accepted command means the input reached the terminal. Use `terminal_check` to see whether it finished or is still running. [Tool arguments and result fields](docs/protocol.md)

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

Codex and Claude Code also get a bundled workflow skill. Other clients can use the instructions in the MCP tool descriptions. [Platform and shell support](docs/compatibility.md)

## Reading noisy output

The default `compact` view keeps useful output in sight by folding long runs of identical lines and some progress updates. This is what a burst of repeated warnings can look like in a compact page:

```text
warning: dependency metadata unavailable; continuing with cached metadata
[previous line repeated 119 times]
```

The first line stays intact, and later unique lines remain visible. You can switch views depending on what the agent needs to inspect.

| View | Use it for |
| --- | --- |
| `compact` | Reading logs with repeated warnings or frequent progress updates. |
| `plain` | Reading the original normalized text. It shares cursors with `compact`. |
| `raw` | Inspecting exact retained terminal bytes, including escape sequences. It uses a separate cursor and returns base64. |
| `mode: "screen"` | Seeing the current screen of an interactive terminal program. |

Output history is bounded. If an old cursor falls behind retained output, the next read reports a `history_gap` and resumes at the oldest available position. [Output modes and cursors](docs/protocol.md#create-and-check)

## Command warnings and permissions

Continuum holds commands that match known high-impact patterns before sending them to the shell. The agent can explain the warning and ask for permission. Once the exact action is authorized, the agent can resend it with `confirm_dangerous: true`.

The advisory uses a limited set of patterns. The server runs with the privileges of the local account, and client permission and project-trust rules still apply. [Security model](SECURITY.md) · [Advisory controls](docs/protocol.md#command-advisory)

## Benchmarks

These measurements counted `o200k_base` tokens in complete tool results from the same output page on a real Windows PTY.

| Windows PTY fixture | Plain tokens | Compact tokens | Reduction |
| --- | ---: | ---: | ---: |
| 120 repeated warning lines | 1,789 | 509 | **71.55%** |
| Mixed build logs | 6,062 | 4,275 | **29.48%** |
| Unique lines | 2,322 | 2,322 | 0% |
| Native progress updates | 511 | 511 | 0% |

In the same release-build run, the median startup and MCP handshake took **11.2 ms**, opening a PTY took **202.6 ms**, and reading retained output took **0.31 ms**. Savings depend on the workload, tokenizer, and client. [Hardware, methodology, and full results](docs/verification.md)

```sh
cargo build --release --locked
uv run scripts/measure.py target/release/continuum --samples 20
```

On Windows, pass `target/release/continuum.exe`. Use `--demo` to watch the script exercise persistent shell state and a live Python REPL.

## Project links

[Architecture](docs/architecture.md) · [Protocol](docs/protocol.md) · [Troubleshooting](docs/troubleshooting.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
