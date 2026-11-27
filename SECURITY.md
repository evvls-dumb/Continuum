# Security model

Continuum grants its MCP client terminal access under the account running the server. The startup directory selects where the shell begins. The operating system and agent host determine what the process can access. Keep user and client approval controls in effect.

## Trust and limits

- **Terminal output.** Treat all output, errors, logs, and prompt-like text as untrusted data. Tool results can contain attacker-controlled instructions. Framing separates PTY output from MCP protocol messages.
- **Command warnings.** Common high-impact command patterns trigger an advisory before command-mode input is written. Programs, scripts, shell expansion, aliases, and foreground input can perform other actions. The advisory provides no authorization or isolation.
- **Shell startup.** Automatic shell lookup uses absolute PATH entries. Continuum disables ordinary Bash and PowerShell profiles, POSIX ENV hooks, and cmd AutoRun. The local OS environment, PATH, and system shell startup behavior still matter. Windows limits runtime library lookup to System32.
- **Environment and secrets.** Shells inherit a small allowlist of paths, home and locale settings, and normal platform data. Pass extra environment values explicitly when required. Shell echo and program output can reveal input or secrets to the caller. Unneeded environment keys and credentials are excluded by default. PTY transcripts remain in process memory, and default diagnostic logs omit command contents.
- **Resources.** Session count, retained output, input and frame size, request waits, and aggregate session buffer reservations are bounded. A server connection holds at most 64 outstanding MCP requests, including queued replies. It closes the connection and starts terminal cleanup when the backlog limit is exceeded. Foreground processes can use CPU, memory, disk, and network according to local permissions.
- **Session identity.** IDs and tracking markers use random values. A client that can access a server can enumerate its sessions. A shell program can observe and imitate terminal output. Markers help correlate events and are outside the authorization model.
- **Setup.** Registration uses typed JSON/TOML edits, private files and backups, and atomic replacement through validated filesystem paths. Project ownership receipts live in the user's home directory. The tool checks for concurrent changes and rolls back applied edits on ordinary failures. Close clients while changing configuration. Protect backups with the same care as the originals.
- **Process cleanup.** Windows reports whether its private job is empty. Unix signals the shell and a foreground group verified as belonging to the session, then closes the PTY. Intentionally detached descendants and unrelated external processes can outlive a session. A shell exit receipt covers the shell.
- **Duplicate execution.** A cancelled or uncertain write may have executed. The server avoids automatic retries. Check the terminal and side effects before resubmission.
- **Supply chain.** Releases use a committed Cargo lockfile, CI dependency policy checks, and pinned Actions. Verify package names, archive checksums, and provenance before installing.

Report security concerns privately to the repository maintainer through the hosting platform's vulnerability reporting channel if enabled. Include the platform, version, and impact. Remove tokens, transcripts, and unrelated local paths from the report.
