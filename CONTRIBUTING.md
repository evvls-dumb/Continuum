# Contributing

Continuum accepts bug fixes, client compatibility improvements, documentation, and test coverage. For a change to the MCP interface, shell behavior, or installation format, open an issue with the proposed behavior and affected platforms before starting a large patch.

## Set up a development checkout

Install stable Rust with `rustfmt` and Clippy, plus your platform's native build tools. Windows uses the MSVC tools and Windows SDK. macOS uses the Xcode Command Line Tools. Linux needs a C toolchain.

```sh
rustup component add rustfmt clippy
cargo build --locked
cargo run --locked -- doctor
```

The build produces the MCP server and interactive installer under `target/debug`. Use an isolated client profile or a temporary project when testing registration. [Installation guide](docs/installation.md)

## Run the checks

Run these from the repo root before submitting a change.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
```

For a focused check, use the suite that matches your change.

| Change | Command |
| --- | --- |
| MCP, output cursors, or shell behavior | `cargo test --locked --test protocol` |
| Concurrent sessions or cleanup | `cargo test --locked --test stress` |
| Client configuration or ownership receipts | `cargo test --locked --test setup` |
| Installer prompts or copying the executable | `cargo test --locked --test installer` |

Keep stdout reserved for MCP messages in `serve` mode. Preserve the four public tools, bounded buffers, shell state, and truthful cleanup status. Exercise behavior changes on a real PTY and report the OS and shell you used. For changes that affect compact output or latency, rerun the benchmark and include the workload and measurement environment. [Protocol](docs/protocol.md) · [Verification and benchmark commands](docs/verification.md)

## Report bugs and submit changes

- Include the Continuum version, OS, shell, and client version. Describe the expected and observed behavior and provide the smallest reproduction you can share.
- For startup or registration errors, run `continuum doctor` and include the relevant lines. Remove tokens, secrets, personal paths, and unrelated terminal output before sharing. Report security concerns privately. [Security reporting](SECURITY.md)
- In pull requests, explain why the change is needed and list the checks and platforms you actually ran. Update the relevant docs and add an Unreleased changelog entry for user-facing changes. [Changelog](CHANGELOG.md)

## Keep local artifacts out of Git

Keep benchmark exports, terminal captures, and scratch diagnostics under `target/diagnostics/`. The `target/` and `dist/` directories are for generated builds and packages. Store configuration backups securely because they can contain credentials. The tagged release workflow builds, checks, and uploads platform bundles. [Release workflow](.github/workflows/release.yml)
