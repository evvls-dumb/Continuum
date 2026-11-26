# Architecture

```text
Coding agent
    │ MCP over stdio
    ▼
Continuum ── session registry
                ├─ supervisor / reader / writer ── PTY ── shell
                └─ supervisor / reader / writer ── PTY ── shell
```

## Decisions and sources

- Use the official Rust SDK for MCP framing, negotiation, tool routing and cancellation. The transport is stdio with a bounded incoming frame. Diagnostics use stderr. [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) · [MCP tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) · [Rust SDK](https://github.com/modelcontextprotocol/rust-sdk)
- Use portable-pty to create the controlling terminal and start the shell directly. Unix terminal I/O uses cancellable nonblocking descriptors. Windows pairs the ConPTY shell with a job and keeps output draining while releasing the pseudoconsole. [Unix PTYs](https://man7.org/linux/man-pages/man7/pty.7.html) · [Microsoft ConPTY](https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session) · [portable-pty](https://docs.rs/portable-pty/0.9.0/portable_pty/)
- Keep the blocking I/O workers per session. Tokio handles protocol requests, bounded waits, and state notifications. Registry operations never perform PTY I/O. [Tokio blocking guidance](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)
- Keep separate byte histories for unedited PTY data and normalized text. A streaming VTE parser strips escape sequences from text and vt100 maintains a bounded screen, including the alternate screen. [vte](https://docs.rs/vte/) · [vt100](https://docs.rs/vt100/)
- Install skills through each client's documented discovery paths. Registration uses the documented JSON or TOML config with atomic edits because the client CLI does not offer a portable transaction covering registration and the skill. [Claude Code MCP](https://code.claude.com/docs/en/mcp) · [Claude Code skills](https://code.claude.com/docs/en/skills) · [Codex MCP](https://developers.openai.com/codex/mcp) · [Codex skills](https://developers.openai.com/codex/skills) · [Agent Skills specification](https://agentskills.io/specification) · [Codex plugin packaging](https://developers.openai.com/plugins/deploy/submission)

TerminalCP uses a background server for persistence beyond a client. mcp-pty offers stdio and HTTP with xterm.js. Continuum uses one stdio process with a fixed four-tool interface, independent cursor reads, bounded history, and foreground checks. [TerminalCP](https://github.com/badlogic/terminalcp) · [mcp-pty](https://github.com/zenyr/mcp-pty)

## Naming

On 2026-11-26, Cargo reported no `continuum-mcp` package. Cargo's existing [`continuum` package](https://crates.io/crates/continuum) owns an executable of that name, so installations into the same binary directory can collide. npm's [`continuum-mcp` package](https://www.npmjs.com/package/continuum-mcp) belongs to a different project. This repository keeps the requested Cargo package and binary names. Use an absolute executable path in MCP registrations.

## Implementation

The Cargo package has one binary. src/mcp handles stdio, tool schemas, and the command advisory. src/terminal holds the registry, session workers, shell adapters, marker parser, retained history, and compact view. src/setup owns client config parsing and file transactions. tests exercises the binary through MCP and isolated CLI processes. The skills directory is embedded in the executable for installation.

rmcp, Tokio, serde, serde_json and schemars provide protocol and async infrastructure. portable-pty starts native PTYs. rustix provides Unix FD polling and process-group operations, and windows-sys supplies native job and loader calls. vte produces incremental plain text and vt100 provides the bounded terminal screen. base64 carries exact PTY bytes and encodes Windows shell payloads. clap parses CLI settings, which resolves installed programs, UUID supplies random identifiers, and thiserror and tracing handle errors and diagnostics. toml_edit preserves Codex's TOML structure, tempfile provides atomic replacements and backups, and sha2 checks ownership before editing skill files. proptest is test-only.

## Concurrency and bounds

- The registry reserves memory and capacity before a worker starts. Closed sessions may retain a bounded history until explicitly closed or evicted to make room. A bounded tombstone list makes recent repeated closes harmless.
- The supervisor owns the child and the PTY master. The reader owns the output stream, and a single writer handles one admitted tool write at a time. Each worker is tied to a reserved session. Unix cancels I/O with a selectable socket. Windows drains output while closing ConPTY.
- Two per-session histories reserve up to 1 MiB each by default. The aggregate budget also accounts for two screen grids and input/parser headroom. The budget excludes shell processes, OS pipe buffers, and Rust thread stacks. The server limits tool calls in flight and bounds incoming frames and output pages.
- Closing stops new writes and waits for cleanup evidence. SSH clients, background daemons and deliberately detached process trees need their own lifecycle management.
- The compact view operates on request pages only. Exact repeated lines preserve one copy and a count. Recognized monotonic progress retains endpoints. A minimum savings threshold covers result metadata overhead. Pages below the threshold stay unchanged and require no tokenizer in production.
