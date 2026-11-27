# Compatibility

| Target | Verification |
|---|---|
| Windows x86-64 | Native ConPTY protocol and setup tests. The protocol suite prefers PowerShell 7 when available, like automatic shell selection. A dedicated test exercises Windows PowerShell at several screen widths. cmd receives a shell smoke test. |
| Linux x86-64 | Linux PTY protocol and setup tests in Ubuntu under WSL2. Bash ran the full protocol scenarios. sh and PowerShell 7.7 passed shell smoke tests. |
| Linux ARM64 | Native CI job configured. |
| macOS ARM64 and x86-64 | Native CI jobs configured. |
| Windows ARM64 | Runtime and release toolchain unverified. |

Windows uses ConPTY and a private Windows job per terminal. A restrictive parent job may prevent nested assignment, in which case the session fails to start. Unix uses native PTYs and session/process groups.

Hosted Windows Server 2025 tests observed commands stall in Windows PowerShell 5.1. PowerShell 7 is the preferred shell for that environment.

The shell resolver checks an available supported absolute `SHELL` on Unix. It otherwise tries Bash, Zsh, sh, and PowerShell 7 on Unix. Windows tries PowerShell 7, Windows PowerShell, and cmd. Windows paths are resolved to executables. See [verification](verification.md) for exercised shell/client versions. cmd command mode is single-line and reports no exit code. PowerShell also reports no command exit code. Full Windows and Unix interoperability depends on the foreground application's terminal behavior.

Claude Code, Codex, Antigravity, Cursor, and Gemini CLI have user and project registration adapters. GitHub Copilot CLI has a user registration adapter. The [installation guide](installation.md) also covers manual registration for VS Code, OpenCode, and other local stdio clients. Project trust, profile selection, and client policy determine when the server is available.
