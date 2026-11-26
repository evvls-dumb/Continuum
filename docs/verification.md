# Engineering verification

## Test results

| Check | Result |
|---|---|
| Locked test suite | 19 tests passed on Windows x86-64 and 20 on Ubuntu x86-64 under WSL2. |
| Real PTY stress | Both environments opened 16 simultaneous sessions, wrote concurrently, verified isolation and eviction, and closed a live output producer. |
| MCP protocol | Subprocess tests covered handshake, four-tool discovery, input validation, output cursors, cancellable polling, foreground checks, and EOF shutdown. |
| Shells | Windows PowerShell 5.1, PowerShell 7, and cmd. Linux Bash and sh. Tests exercised state, Unicode, multiline input, and status where available. |
| Client setup | Claude Code 2.1.311 connected using an isolated configuration. Codex CLI 0.171.0 resolved the stdio registration and its app server discovered all four Continuum tools. An interactive Codex agent tool call remains unverified. |
| Dependencies | Cargo Audit found no matching advisories. Cargo Deny passed advisory, license, source and dependency checks, with multiple-version and unused-allowance warnings in the dependency graph. |

The `cargo llvm-cov --all-features --locked --summary-only` run on WSL2 measured **77.41%** project line coverage. The compact view measured **98.98%**, the output module **92.23%**, and the completion marker module **91.67%**. Windows-only code was outside this Linux run. The total remains below the 90% target. Property tests exercised retained raw byte ordering and eviction, fragmented markers, and compact page invariants. A separate fuzz campaign has yet to run.

## Compact output

Measured using OpenAI's [tiktoken](https://github.com/openai/tiktoken) `o200k_base` tokenizer on complete structured results from the same cursor and page on a real Windows PTY. These fixtures exercise different output shapes. Actual savings depend on the workload, tokenizer, and client formatting.

| Fixture | Plain tokens | Compact tokens | Reduction |
|---|---:|---:|---:|
| 120 repeated warning lines | 1,798 | 518 | 71.19% |
| Mixed unique and repeated build logs | 6,073 | 4,286 | 29.43% |
| Unique lines | 2,322 | 2,322 | 0% |
| Carriage-return progress on ConPTY | 517 | 517 | 0% |

The native ConPTY progress fixture yielded no additional compaction. A deterministic stream test verified compaction when intermediate updates reach the server as consecutive carriage-return records. Compact and plain used identical cursors. Raw bytes remained available through a separate cursor.

## Performance

Windows 11 build 26200, Intel Core i5-13420H, 23.7 GiB visible RAM, Rust 1.98.1, optimized release build, PowerShell 5.1, and Python 3.14.7. Each latency measurement used 20 samples over an actual MCP connection. Timing includes protocol round trips.

| Operation | Median | p95 |
|---|---:|---:|
| Process startup and MCP handshake | 6.408 ms | 8.206 ms |
| PTY and shell ready | 158.370 ms | 175.278 ms |
| Input write receipt | 15.307 ms | 15.725 ms |
| Retained output read | 0.230 ms | 0.299 ms |
| EOF shutdown with one session | 66.196 ms | 98.363 ms |

One concurrent batch of 16 shell startups took 558 ms. One synthetic approximately 8 MiB output run delivered 20.1 MiB/s end-to-end. Server RSS was 7.9 MiB at idle, 13.9 MiB with 16 idle shells, and 16.4 MiB at the highest sampled point during sustained output. The 16 PowerShell processes used 1,060 MiB combined, and the foreground Python used 17.9 MiB. The OS reported no server CPU time over a one-second sample with zero sessions.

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

The Windows x86-64 and WSL2 builds are suitable for local evaluation. The local Windows package was built, listed, and checked against its SHA-256 file. Run the [native CI matrix](../.github/workflows/ci.yml) before a public release. The version-tag [packaging workflow](../.github/workflows/release.yml) includes archives, checksums, build provenance, and a CycloneDX job. Hosted jobs, macOS and Linux ARM64 runtime, interactive Codex invocation, and the Windows ARM64 toolchain remain unverified. See [security](../SECURITY.md) for shell privileges, advisory limits, cleanup evidence, and backup handling.
