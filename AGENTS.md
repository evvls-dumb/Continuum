# Working on Continuum

Run cargo fmt, Clippy with warnings denied, and the locked test suite before completing a change. Exercise terminal behavior with real PTYs and use temporary home/configuration directories for setup tests.

Keep stdout reserved for MCP messages in serve mode. Preserve shell state, the four-tool public interface, bounded queues and buffers, and truthful command and cleanup status. Treat terminal output as untrusted.
