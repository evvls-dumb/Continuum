# /// script
# requires-python = ">=3.11"
# dependencies = ["psutil>=7,<9", "tiktoken>=0.12,<1"]
# ///
"""Benchmark Continuum through an actual protocol connection, or run a short demo."""

import argparse
import json
import math
import os
import platform
import shlex
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from queue import Queue
from typing import Self

import psutil
import tiktoken

WINDOWS = os.name == "nt"


class Client:
    def __init__(self, executable: Path) -> None:
        self.process = subprocess.Popen(
            [str(executable), "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.replies: Queue = Queue()
        self.next_id = 0
        self.pending = {}
        threading.Thread(target=self.read, daemon=True).start()
        self.receive(
            self.send(
                "initialize",
                {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "continuum-measure", "version": "1"},
                },
            )
        )
        self.notify({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def read(self) -> None:
        assert self.process.stdout is not None
        try:
            for line in self.process.stdout:
                self.replies.put(json.loads(line))
        except (ValueError, OSError) as error:
            self.replies.put(error)
        finally:
            self.replies.put(EOFError("Continuum closed protocol stdout"))

    def notify(self, request: dict) -> None:
        assert self.process.stdin is not None
        self.process.stdin.write((json.dumps(request) + "\n").encode())
        self.process.stdin.flush()

    def send(self, method: str, params: dict) -> int:
        self.next_id += 1
        self.notify(
            {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        )
        return self.next_id

    def receive(self, request: int) -> dict:
        while request not in self.pending:
            reply = self.replies.get(timeout=40)
            if isinstance(reply, Exception):
                raise reply
            if "id" in reply:
                self.pending[reply["id"]] = reply
        reply = self.pending.pop(request)
        if "error" in reply or reply["result"].get("isError"):
            raise RuntimeError(reply)
        return reply["result"]

    def tool(self, tool_name: str, **args: object) -> dict:
        return self.receive(
            self.send(
                "tools/call",
                {
                    "name": f"terminal_{tool_name}",
                    "arguments": args,
                },
            )
        )["structuredContent"]

    def create(self, **options: object) -> str:
        session = self.tool(
            "create", shell="powershell" if WINDOWS else "bash", **options
        )
        if session["state"] != "active":
            raise RuntimeError(session)
        return session["id"]

    def read_until(self, terminal: str, cursor: str, expected: str) -> tuple[str, str]:
        deadline = time.monotonic() + 8
        text = ""
        while expected not in text:
            result = self.tool(
                "check", id=terminal, cursor=cursor, format="plain", wait_ms=250
            )
            text += result["output"]
            cursor = result["next_cursor"]
            if time.monotonic() > deadline:
                raise RuntimeError(f"{expected!r} did not appear in terminal output")
        return text, cursor

    def close(self) -> None:
        assert self.process.stdin is not None
        self.process.stdin.close()
        try:
            if self.process.wait(timeout=8):
                raise RuntimeError("Continuum terminated unsuccessfully")
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


def quote(value: str) -> str:
    return "'" + value.replace("'", "''") + "'" if WINDOWS else shlex.quote(value)


def run_script(path: Path, *args: str) -> str:
    return ("& " if WINDOWS else "") + " ".join(
        map(quote, [sys.executable, str(path), *args])
    )


def ms(start: float) -> float:
    return (time.perf_counter() - start) * 1000


def percentiles(samples: list[float]) -> dict:
    ordered = sorted(samples)
    return {
        "n": len(samples),
        "median_ms": round(statistics.median(samples), 3),
        "p95_ms": round(ordered[math.ceil(0.95 * len(ordered)) - 1], 3),
    }


def token_counts(plain: dict, compact: dict) -> dict:
    assert compact["next_cursor"] == plain["next_cursor"]
    enc = tiktoken.get_encoding("o200k_base")
    counts = {}
    for key, result in (("plain", plain), ("compact", compact)):
        counts[f"{key}_bytes"] = len(result["output"].encode())
        encoded = json.dumps(result, separators=(",", ":"), ensure_ascii=False)
        counts[f"{key}_tokens"] = len(enc.encode_ordinary(encoded))
    counts["token_savings_pct"] = round(
        100 * (1 - counts["compact_tokens"] / counts["plain_tokens"]), 2
    )
    return counts


def rss_mib(process: psutil.Process) -> float:
    return round(process.memory_info().rss / 1048576, 3)


def benchmark(exe: Path, count: int) -> dict:
    startup, create, write, read, shutdown = [], [], [], [], []
    for _ in range(count):
        start = time.perf_counter()
        client = Client(exe)
        startup.append(ms(start))
        start = time.perf_counter()
        terminal = client.create()
        create.append(ms(start))
        start = time.perf_counter()
        receipt = client.tool(
            "execute", id=terminal, command="echo benchmark", wait_ms=0
        )
        write.append(ms(start))
        assert receipt["accepted"]
        start = time.perf_counter()
        client.tool("check", id=terminal, mode="tail", format="plain")
        read.append(ms(start))
        start = time.perf_counter()
        client.close()
        shutdown.append(ms(start))

    with Client(exe) as client, tempfile.TemporaryDirectory() as tmp:
        proc = psutil.Process(client.process.pid)
        memory = {"server_idle": rss_mib(proc)}
        initial_cpu = proc.cpu_times()
        time.sleep(1)
        final_cpu = proc.cpu_times()
        idle_cpu_seconds = (
            final_cpu.user + final_cpu.system - initial_cpu.user - initial_cpu.system
        )
        start = time.perf_counter()
        requests = [
            client.send(
                "tools/call",
                {
                    "name": "terminal_create",
                    "arguments": {
                        "shell": "powershell" if WINDOWS else "bash",
                        "name": f"bench-{i}",
                    },
                },
            )
            for i in range(16)
        ]
        sessions = [
            client.receive(request)["structuredContent"] for request in requests
        ]
        assert all(session["state"] == "active" for session in sessions), sessions
        concurrent_create = ms(start)
        memory["server_16_sessions"] = rss_mib(proc)
        memory["shells_total"] = round(
            sum(
                rss_mib(child)
                for child in proc.children()
                if child.name().lower()
                in {"bash", "powershell.exe", "pwsh.exe", "cmd.exe"}
            ),
            3,
        )
        path = Path(tmp) / "fixture.py"
        path.write_text(
            """import sys
from time import sleep
mode = sys.argv[1]
if mode == "repeat":
    print("warning: dependency metadata unavailable; continuing with cached metadata\\n" * 120, end="")
elif mode == "progress":
    for i in range(101):
        print(f"Build [{'#' * (i // 5):20}] {i}%", end="\\r" if i < 100 else "\\n")
elif mode == "mixed":
    for i in range(1, 140):
        print(f"compile src/module_{i}.rs")
        print("warning: dependency metadata unavailable; continuing with cached metadata\\n" * 3, end="")
elif mode == "unique":
    for i in range(1, 140):
        print(f"compile src/module_{i}.rs: detailed diagnostics {i:04}")
elif mode == "throughput":
    print("PROCESS_READY", flush=True)
    sleep(0.5)
    data = b"terminal benchmark output payload " * 64 + b"\\n"
    for _ in range(4096):
        sys.stdout.buffer.write(data)
print("CONTINUUM_FIXTURE_END", flush=True)
""",
            encoding="utf-8",
        )
        terminal = sessions[0]["id"]
        counts = {}
        for name in ("repeat", "progress", "mixed", "unique"):
            cursor = client.tool("check", id=terminal, mode="tail")["next_cursor"]
            receipt = client.tool(
                "execute", id=terminal, command=run_script(path, name), wait_ms=10000
            )
            assert receipt["command_state"] == "completed", receipt
            plain = client.tool(
                "check", id=terminal, cursor=cursor, format="plain", max_bytes=65536
            )
            compact = client.tool(
                "check", id=terminal, cursor=cursor, format="compact", max_bytes=65536
            )
            assert "CONTINUUM_FIXTURE_END" in compact["output"]
            counts[name] = token_counts(plain, compact)
        cursor = client.tool("check", id=terminal, mode="tail")["next_cursor"]
        client.tool(
            "execute", id=terminal, command=run_script(path, "throughput"), wait_ms=0
        )
        output = ""
        deadline = time.monotonic() + 10
        while "PROCESS_READY\n" not in output:
            ready = client.tool(
                "check", id=terminal, cursor=cursor, format="plain", wait_ms=1000
            )
            cursor = ready["next_cursor"]
            output += ready["output"]
            if time.monotonic() > deadline:
                raise RuntimeError("throughput fixture did not start")
        start = time.perf_counter()
        memory["foreground"] = round(
            sum(
                rss_mib(child)
                for child in proc.children(recursive=True)
                if child.name().lower().startswith("python")
            ),
            3,
        )
        sample = client.tool(
            "check", id=terminal, cursor=ready["next_cursor"], wait_ms=1000
        )
        deadline = time.monotonic() + 30
        peak_rss = rss_mib(proc)
        while sample["command_state"] != "completed":
            peak_rss = max(peak_rss, rss_mib(proc))
            if time.monotonic() > deadline:
                raise RuntimeError("throughput fixture did not finish")
            sample = client.tool(
                "check", id=terminal, cursor=sample["next_cursor"], wait_ms=1000
            )
        elapsed = max((ms(start) - 500) / 1000, 0.001)
        memory["server_peak_sampled_during_output"] = max(peak_rss, rss_mib(proc))
        return {
            "platform": platform.platform(),
            "python": platform.python_version(),
            "ram_gib": round(psutil.virtual_memory().total / 1073741824, 2),
            "startup": percentiles(startup),
            "terminal_create": percentiles(create),
            "write_receipt": percentiles(write),
            "output_read": percentiles(read),
            "shutdown_with_session": percentiles(shutdown),
            "create_16_concurrent_ms": round(concurrent_create, 3),
            "output_mib_s": round(
                (len(b"terminal benchmark output payload ") * 64 + 1)
                * 4096
                / 1048576
                / elapsed,
                3,
            ),
            "rss_mib": memory,
            "one_second_idle_cpu_seconds": round(idle_cpu_seconds, 3),
            "compact_o200k_base": counts,
        }


def demo(exe: Path) -> None:
    with Client(exe) as client, tempfile.TemporaryDirectory() as tmp:
        Path(tmp, "workspace").mkdir()
        a = client.create(cwd=tmp, name="workspace")
        b = client.create(cwd=tmp, name="repl", env={"PYTHON_BASIC_REPL": "1"})
        change = (
            "Set-Location workspace; $env:MODE = 'demo'"
            if WINDOWS
            else "cd workspace; export MODE=demo"
        )
        verify = (
            '[Console]::WriteLine("$pwd / $env:MODE")'
            if WINDOWS
            else 'printf "%s / %s\\n" "$PWD" "$MODE"'
        )
        client.tool("execute", id=a, command=change, wait_ms=1000)
        cursor = client.tool("check", id=a, mode="tail")["next_cursor"]
        client.tool("execute", id=a, command=verify, wait_ms=1000)
        print("Persistent directory and variable")
        print(client.tool("check", id=a, cursor=cursor, format="plain")["output"])
        launch = ("& " if WINDOWS else "") + quote(sys.executable) + " -i"
        repl_cursor = client.tool("check", id=b, mode="tail")["next_cursor"]
        client.tool("execute", id=b, command=launch)
        _, repl_cursor = client.read_until(b, repl_cursor, ">>> ")
        client.tool(
            "execute",
            id=b,
            mode="input",
            command="print(6 * 7)",
            append_newline=True,
        )
        client.read_until(b, repl_cursor, "\n42")
        print("Interactive Python")
        print(client.tool("check", id=b, mode="screen")["output"])
        client.tool(
            "execute", id=b, mode="input", command="exit()", append_newline=True
        )
        for terminal in (a, b):
            print(client.tool("close", id=terminal))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--demo", action="store_true")
    args = parser.parse_args()
    executable = args.executable.resolve(strict=True)
    if args.demo:
        demo(executable)
    elif args.samples < 1:
        parser.error("--samples requires at least one observation")
    else:
        print(json.dumps(benchmark(executable, args.samples), indent=2))


if __name__ == "__main__":
    main()
