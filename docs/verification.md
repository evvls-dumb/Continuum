# Engineering verification

## Test results

| Check | Result |
|---|---|
| Locked test suite | 21 tests passed on Windows x86-64 and 21 on Ubuntu x86-64 under WSL2. |
| Real PTY stress | Both environments opened 16 simultaneous sessions, wrote concurrently, verified isolation and eviction, and closed a live output producer. |
| MCP protocol | Subprocess tests covered handshake, four-tool discovery, input validation, output cursors, cancellable polling, foreground checks, and EOF shutdown. |
| Shells | Windows PowerShell 5.1, PowerShell 7, and cmd. Linux Bash and sh. Tests exercised state, Unicode, multiline input, and status where available. |
| Client setup | Claude Code 2.1.311 connected using an isolated configuration. Codex CLI 0.171.0 resolved the stdio registration and completed the workflow through its app server. |
| Dependencies | Cargo Audit found no matching advisories. Cargo Deny passed advisory, license, source and dependency checks, with multiple-version and unused-allowance warnings in the dependency graph. |

The `cargo llvm-cov --all-features --locked --summary-only` run on WSL2 measured **77.45%** project line coverage. The compact view measured **98.98%**, the output module **92.23%**, and the completion marker module **85.51%**. Windows-only paths receive native protocol testing separately. The total remains below the 90% target. Property tests exercise retained raw byte ordering and eviction, fragmented markers, and compact page invariants. A separate fuzz campaign has yet to run.

## Live Codex and direct MCP

On Windows, Continuum's setup registered the binary under an isolated Codex home. Codex CLI 0.171.0 then started its real app server and called Continuum over stdio through `mcpServer/tool/call`. A separate run drove the same tools directly over MCP. Both runs verified a persistent PowerShell PID, working directory and environment, two isolated terminals, foreground input, a rejected second command while the foreground was busy, warning and confirmation behavior with disposable fixtures, and session reaping. Compact output saved 3,916 bytes in each run and preserved the unique diagnostic and cursor.

The first live test exposed a Windows marker bug. ConPTY can wrap the marker and redraw the last character at the right margin. The regression suite exercises widths of 10, 64, 80, and 120 columns after scrolling.

A real Codex model turn requested one-time approval for `terminal_execute`. After the user approved, the tool completed and returned the expected marker. The model saw the pending state in that single-call turn. In a separate model turn, read-only `terminal_check` returned a random value generated in the PowerShell fixture. The model reported the exact value from the completed result. Both sessions were reaped. An earlier isolated `codex exec` run confirmed that Codex rejects calls that require approval when its policy is `never`.

## Compact output

The v0.1.1 benchmark used OpenAI's [tiktoken](https://github.com/openai/tiktoken) `o200k_base` tokenizer on complete structured results from the same cursor and page on a real Windows PTY. These fixtures exercise different output shapes. Actual savings depend on the workload, tokenizer, and client formatting.

| Fixture | Plain tokens | Compact tokens | Reduction |
|---|---:|---:|---:|
| 120 repeated warning lines | 1,794 | 514 | 71.35% |
| Mixed unique and repeated build logs | 6,052 | 4,265 | 29.53% |
| Unique lines | 2,302 | 2,302 | 0% |
| Carriage-return progress on ConPTY | 500 | 500 | 0% |

The native ConPTY progress fixture yielded no additional compaction. A deterministic stream test verified compaction when intermediate updates reach the server as consecutive carriage-return records. Compact and plain used identical cursors. Raw bytes remained available through a separate cursor.

## Performance

Windows 11 build 26200, Intel Core i5-13420H, 23.7 GiB visible RAM, Rust 1.98.1, optimized release build, PowerShell 5.1, and Python 3.14.7. Each latency measurement used 20 samples over an actual MCP connection. Timing includes protocol round trips.

| Operation | Median | p95 |
|---|---:|---:|
| Process startup and MCP handshake | 6.040 ms | 6.592 ms |
| PTY and shell ready | 159.449 ms | 240.344 ms |
| Input write receipt | 15.366 ms | 15.700 ms |
| Retained output read | 0.196 ms | 0.299 ms |
| EOF shutdown with one session | 50.861 ms | 67.265 ms |

One concurrent batch of 16 shell startups took 575 ms. One synthetic approximately 8 MiB output run delivered 23.4 MiB/s end-to-end in isolation. A run while the machine was building and testing measured 3.9 MiB/s. Server RSS was 8.5 MiB at idle, 14.2 MiB with 16 idle shells, and 16.5 MiB at the highest sampled point during sustained output. The 16 PowerShell processes used 1,062 MiB combined, and the foreground Python used 17.9 MiB. The OS reported no server CPU time over a one-second sample with zero sessions.

## Reproduce

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
cargo doc --no-deps --all-features --locked
cargo build --release --locked
cargo deny --locked check
cargo llvm-cov --all-features --locked --summary-only
uv run scripts/measure.py target/release/continuum --samples 20
uv run scripts/measure.py target/release/continuum --demo
```

Use `continuum.exe` for the Windows benchmark path. The demo exercises persistent shell state, two terminals, an interactive Python computation, and cleanup.

## Release status

The Windows x86-64 and WSL2 builds are suitable for local evaluation. The local Windows package was built, listed, and checked against its SHA-256 file. Run the [native CI matrix](../.github/workflows/ci.yml) before a public release. The version-tag [packaging workflow](../.github/workflows/release.yml) includes archives, checksums, build provenance, and a CycloneDX job. Hosted jobs, macOS and Linux ARM64 runtime, and the Windows ARM64 toolchain remain unverified. See [security](../SECURITY.md) for shell privileges, advisory limits, cleanup evidence, and backup handling.
