# Troubleshooting

- **Client does not list Continuum.** Run `continuum doctor`, check that the registration points to the intended executable, restart the client, and verify project trust and MCP approval.
- **A terminal is starting.** Check its output for a startup issue. Confirm the shell is installed. Try an explicit shell and call close if startup cannot finish.
- **The shell is busy.** Use input or control for the foreground program, or create another terminal. Check before resubmitting after Ctrl+C.
- **A write is uncertain.** Check recent output and observable effects before sending more input. An acknowledgement timeout can occur after bytes reached the PTY.
- **Output is truncated.** Use delta from `next_cursor` to continue reading. If `history_gap` is true, the missing bytes have been evicted. To reverse presentation compaction, reread the same page with `format: "plain"`.
- **A registration conflicts.** Inspect the existing entry. Setup updates a previously recorded Continuum-owned registration and preserves user-managed entries.
- **A tool is missing output.** Use a client that consumes MCP structured tool results. Legacy negotiated MCP clients receive JSON in text content.
