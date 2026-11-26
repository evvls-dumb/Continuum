# Terminal workflows

Each example uses the ID returned by terminal_create or found with terminal_check {}.

- Shell state. Send **cd src && export BUILD_MODE=debug** in a POSIX shell, then **printenv BUILD_MODE** in the same terminal. In PowerShell, use **Set-Location src; $env:BUILD_MODE = 'debug'**.
- Virtual environment. Send **python3 -m venv .venv** and then **. .venv/bin/activate** in the same POSIX terminal. In PowerShell, use **python -m venv .venv** and **. .\.venv\Scripts\Activate.ps1** where local execution policy permits it. Verify the interpreter with **python -c "import sys; print(sys.executable)"**.
- Concurrent services. Name the sessions frontend and backend, launch each service in its own working directory, and keep the cursors separately. Verify each service using its own readiness signal or health endpoint.
- REPL. Execute **python -i** and look for its prompt. Send **2 + 2** in input mode with append_newline set to true. Send **exit()** the same way to leave the REPL.
- Interrupt. Send CTRL_C in control mode. Check whether the application stopped. If the shell returned but tracking became unknown, set assume_shell_ready only after confirming the shell is idle.
- Recover state. Use terminal_check {}, choose by name and directory, then use tail to establish a new cursor. A history gap means earlier bytes were evicted.
- Inspect compact output. Save the request cursor before a delta. To recover omitted details, repeat the read with the saved cursor and format plain. Fetch successive pages with next_cursor when a page is truncated.
- Uncertain write. Check status and output from the prior cursor, compare against external side effects when appropriate, and confirm readiness before further commands. Avoid automatic retries.
- Shutdown. Use terminal_close when a session is no longer needed. Inspect shell_reaped and process_tree when cleanup matters.
