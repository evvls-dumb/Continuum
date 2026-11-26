# Compatibility

| Target | Verification |
|---|---|
| Windows x86-64 | Native ConPTY protocol and setup tests on Windows 11. PowerShell 5.1 ran the full protocol scenarios. PowerShell 7 and cmd passed shell smoke tests. |
| Linux x86-64 | Linux PTY protocol and setup tests in Ubuntu under WSL2. Bash ran the full protocol scenarios. sh passed a shell smoke test. |
| Linux ARM64 | Native CI job configured. |
| macOS ARM64 and x86-64 | Native CI jobs configured. |
| Windows ARM64 | Runtime and release toolchain unverified. |

Windows uses ConPTY and a private Windows job per terminal. A restrictive parent job may prevent nested assignment, in which case the session fails to start. Unix uses native PTYs and session/process groups.

The shell resolver checks an available supported absolute `SHELL` on Unix. It otherwise tries Bash, Zsh, sh, and PowerShell 7 on Unix. Windows tries PowerShell 7, Windows PowerShell, and cmd. Windows paths are resolved to executables. See [verification](verification.md) for exercised shell/client versions. cmd command mode is single-line and reports no exit code. PowerShell also reports no command exit code. Full Windows and Unix interoperability depends on the foreground application's terminal behavior.

Claude Code and Codex CLI have installation adapters for user and project scopes. Project policy, deployment-specific configuration, and extensions may change when the registered server is available. Verify with the client and follow its approval guidance.
