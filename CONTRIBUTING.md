# Contributing

Run the native checks before submitting a change:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
cargo build --release --locked
cargo doc --locked --no-deps
cargo deny --locked check
cargo llvm-cov --all-features --locked --summary-only
```

Keep the MCP stdio interface at four tools. Changes to shell behavior need real PTY integration tests. Use temporary agent configuration directories in tests. Document which OS and shell ran each platform-sensitive check.
