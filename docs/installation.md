# Installation

## Release archives

The tag workflow builds platform archives, SHA-256 checksums, provenance, and an SBOM. Each archive bundles the Rust installer and the Continuum server. Keep the original archive filename and its matching `.sha256` file from a trusted build in the same directory.

| System | Archive name suffix |
| --- | --- |
| Linux x86-64 | `x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 | `aarch64-unknown-linux-gnu.tar.gz` |
| macOS Apple silicon | `aarch64-apple-darwin.tar.gz` |
| macOS Intel | `x86_64-apple-darwin.tar.gz` |
| Windows x86-64 | `x86_64-pc-windows-msvc.zip` |

Verify the download before unpacking. On Linux, run `sha256sum -c ARCHIVE.tar.gz.sha256`. On macOS, run `shasum -a 256 -c ARCHIVE.tar.gz.sha256`. Use your downloaded filename for `ARCHIVE.tar.gz`, then extract the archive into an empty directory and start the installer there.

```sh
./continuum-install
```

On Windows, replace `ARCHIVE.zip` with the downloaded filename.

```powershell
$archive = 'ARCHIVE.zip'
$expected = ((Get-Content -LiteralPath "$archive.sha256" -Raw).Trim() -split '\s+')[0]
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ine $expected) {
    throw 'Continuum checksum mismatch'
}
Expand-Archive -LiteralPath $archive -DestinationPath .\continuum-bundle
.\continuum-bundle\continuum-install.exe
```

The installer puts Continuum in `~/.local/bin` on Linux and macOS or `%LOCALAPPDATA%\Continuum\bin` on Windows. Use `--bin-dir` for a different directory you control. It reuses an identical binary and requires `--replace` to upgrade a different binary in place. Close sessions and clients before an upgrade. Client registrations use the absolute executable path.

To skip the prompt, run the installer with `--agent antigravity --agent codex`, `--all` for all detected clients, or `--binary-only`. Use `--help` for the full list.

## Build from source

Install stable Rust and native build tools. Windows uses the MSVC toolchain and Windows SDK. Linux uses a C toolchain, and macOS uses the Xcode Command Line Tools.

```sh
cargo build --release --locked
./target/release/continuum-install
```

On Windows, run `target\release\continuum-install.exe`. To check installation, run `doctor` with the installed Continuum executable. Verify the command path if you have multiple packages named `continuum`. [Naming details](architecture.md#naming)

## Setup and uninstall

```sh
continuum setup --agent antigravity --scope user
continuum setup --agent codex --scope project --dry-run
continuum setup --agent codex --scope project
continuum uninstall --agent codex --scope project
```

Use `--project-dir` with project scope to choose a different directory. Project registrations contain an absolute machine-specific path. Review it before sharing the config. Setup preserves unrelated registrations, backs up configuration before edits, and writes new and updated files with private permissions. Backups can include sensitive settings. Setup requires real directories and files along the installation paths.

Project ownership receipts live under `.continuum/installations` in your home directory. Older receipts found inside projects grant no ownership. Uninstall preserves user-managed registrations and skill files. To remove the binary, uninstall each registered scope first, then remove the executable.

Restart the client and follow its project trust or MCP approval flow. `continuum doctor` reports registration status and checks the MCP handshake.

### Client configuration locations

| Client | User | Project | Reference |
| --- | --- | --- | --- |
| Antigravity | `~/.gemini/config/mcp_config.json` | `.agents/mcp_config.json` | [Google Antigravity MCP](https://antigravity.google/docs/mcp?tab=ide) |
| Cursor | `~/.cursor/mcp.json` | `.cursor/mcp.json` | [Cursor MCP](https://prod.cursor.com/docs/mcp) |
| Gemini CLI | `~/.gemini/settings.json` | `.gemini/settings.json` | [Gemini CLI MCP](https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md) |
| GitHub Copilot CLI | `~/.copilot/mcp-config.json` | Manual | [GitHub Copilot CLI MCP](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/add-mcp-servers) |

`~` means your user home, including on Windows. Detection checks commands on `PATH`, existing user profiles, and common GUI install locations. Explicit selection also works for clients outside those locations. Automated configuration accepts strict JSON and Codex TOML. If your profile uses comments or a custom location, use the client's configuration UI or edit its active config manually.

## Manual registration

```sh
claude mcp add --transport stdio --scope user continuum -- /absolute/path/continuum serve
codex mcp add continuum -- /absolute/path/continuum serve
```

On Windows, pass the quoted absolute `continuum.exe` path. To enable the workflow skill, copy `skills/continuum` to `~/.claude/skills/continuum` for Claude Code or `~/.agents/skills/continuum` for Codex. [Claude Code](https://code.claude.com/docs/en/mcp) · [Codex](https://developers.openai.com/codex/mcp)

**VS Code.** Run **MCP: Add Server** and choose the destination for your Copilot session. In the editor-managed `.vscode/mcp.json` format, merge this entry into `servers`. [VS Code MCP configuration](https://code.visualstudio.com/docs/agents/reference/mcp-configuration)

```json
{
  "servers": {
    "continuum": {
      "type": "stdio",
      "command": "/absolute/path/continuum",
      "args": ["serve"]
    }
  }
}
```

**OpenCode v2.** Run `opencode mcp add continuum --global -- /absolute/path/continuum serve`, then check `opencode mcp list`. For v1, add `"continuum": {"type": "local", "command": ["/absolute/path/continuum", "serve"]}` inside `mcp` in your active config. [OpenCode MCP](https://opencode.ai/docs/mcp-servers/) · [OpenCode v1 migration](https://opencode.ai/docs/migrate-v1/)

**Cline.** Run `cline mcp add continuum -- /absolute/path/continuum serve`, or open **MCP Servers → Configure** in the IDE to add a stdio server. [Cline MCP](https://github.com/cline/cline/blob/main/docs/mcp/mcp-overview.mdx)

**Zed.** Open **Settings → AI → MCP Servers → Add Local Server**. Set the name to `continuum`, paste the executable path, and add `serve` as the argument. [Zed MCP](https://zed.dev/docs/ai/mcp)

**Other clients.** Add a local stdio server named `continuum`, use the absolute path to the executable as the command, and pass `serve` as its only argument.
