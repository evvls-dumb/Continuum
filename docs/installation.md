# Installation

## Build from source

Install stable Rust (Continuum requires Rust 1.89 or newer) and the platform's native linker and build tools. Windows uses the MSVC toolchain and Windows SDK. Linux uses a C toolchain, and macOS uses the Xcode Command Line Tools.

```sh
cargo install --path . --locked
continuum --version
continuum doctor
continuum setup --all
```

There is a separate executable named `continuum` on crates.io. Verify the version and use the intended executable's absolute path. See [the naming check](architecture.md#naming).

## Release archives

A version-tag workflow is configured to produce platform archives, SHA-256 checksums, provenance, and an SBOM. Use these instructions when you have a matching archive and checksum from a trusted build.

On Linux, use `sha256sum -c <archive>.sha256`. On macOS, use `shasum -a 256 -c <archive>.sha256`. Extract with `tar -xzf <archive>`, then place `continuum` in your user binary directory. For example:

```sh
mkdir -p "$HOME/.local/bin"
install -m 755 continuum "$HOME/.local/bin/continuum"
"$HOME/.local/bin/continuum" setup --all
```

In PowerShell, with the archive and matching checksum in the current directory:

```powershell
$archive = 'continuum-v0.1.0-x86_64-pc-windows-msvc.zip'
$expected = ((Get-Content -LiteralPath "$archive.sha256" -Raw).Trim() -split '\s+')[0]
$actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
if ($actual -ine $expected) { throw 'Continuum checksum mismatch' }
$installed = Join-Path $env:LOCALAPPDATA 'Continuum'
Expand-Archive -LiteralPath $archive -DestinationPath $installed
& (Join-Path $installed 'continuum.exe') setup --all
```

Choose an empty destination for a new installation, or install the new build separately and run setup from that path to update a Continuum-owned registration.

## Setup and uninstall

```sh
continuum setup --agent claude-code --scope user
continuum setup --agent codex --scope project --dry-run
continuum setup --agent codex --scope project
continuum uninstall --agent codex --scope project
```

Use `--project-dir` with project scope to choose a different directory. Project registration can contain an absolute machine-specific path. Review it before sharing the config. Setup preserves unrelated registrations and backs up configuration before edits. Uninstall preserves skill files and registrations modified after setup. Backups retain the original configuration and can include sensitive settings. Treat them like the source config.

Restart the client and follow its project trust or MCP approval flow. `continuum doctor` shows both user and current-project configuration and runs a separate MCP handshake.

## Manual registration

```sh
claude mcp add --transport stdio --scope user continuum -- /absolute/path/continuum serve
codex mcp add continuum -- /absolute/path/continuum serve
```

In PowerShell, pass the quoted absolute path to `continuum.exe` before `serve`. Copy `skills/continuum` to `~/.claude/skills/continuum` for Claude Code or `~/.agents/skills/continuum` for Codex. See the clients' setup documentation for configuration directories and trust. [Claude Code](https://code.claude.com/docs/en/mcp) · [Codex](https://developers.openai.com/codex/mcp)
