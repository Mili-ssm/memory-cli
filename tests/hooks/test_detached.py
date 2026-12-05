"""The shared detached start: argv, environment and standard input of the child (a spy replaces the process start)."""

import os
import subprocess
import sys
import textwrap
import time

from memory_cli.core.platform import processes
from memory_cli.hooks import detached


def spy(monkeypatch):
    calls = []

    def popen(cmd, **kwargs):
        stdin = kwargs["stdin"]
        read = (
            stdin.read() if hasattr(stdin, "read") else None
        )  # the spy outlives the file the hook closes
        calls.append((cmd, kwargs, read))
        return object()

    monkeypatch.setattr(processes, "popen_detached", popen)
    return calls


def test_a_text_is_handed_over_as_a_file_the_child_reads(monkeypatch):
    calls = spy(monkeypatch)
    detached.start("mem-capture", ["sweep"], "raw")
    ((cmd, kwargs, read),) = calls
    assert cmd[-3:] == ["--bin", "mem-capture", "sweep"]
    assert kwargs["stdout"] == subprocess.DEVNULL and kwargs["stderr"] == subprocess.DEVNULL
    assert read == b"raw"


def test_a_large_input_reaches_a_child_that_reads_after_the_hook_exited(tmp_path):
    """A pipe cut the text at 64 KiB once the hook was gone; the child below waits for the hook's exit to read."""
    size = 200_000
    gate, seen = tmp_path / "gate", tmp_path / "seen"
    child = (
        "import os, sys, time\n"
        f"while not os.path.exists({str(gate)!r}): time.sleep(0.01)\n"
        f"open({str(seen)!r} + '.tmp', 'w').write(str(len(sys.stdin.buffer.read())))\n"
        f"os.replace({str(seen)!r} + '.tmp', {str(seen)!r})\n"
    )
    hook = textwrap.dedent(
        f"""
        from memory_cli.core import resources
        from memory_cli.hooks import detached
        resources.mem_command = lambda script: [{sys.executable!r}, "-c", {child!r}]
        detached.start(None, [], "x" * {size})
        """
    )
    subprocess.run([sys.executable, "-c", hook], check=True, timeout=60)  # the hook returns at once
    gate.write_text("go")
    end = time.monotonic() + 30
    while not seen.exists() and time.monotonic() < end:
        time.sleep(0.01)
    assert seen.read_text() == str(size)


def test_no_text_closes_the_input_and_runs_mem(monkeypatch):
    calls = spy(monkeypatch)
    detached.start(None, ["history", "commit"])
    ((cmd, kwargs, _),) = calls
    assert "--bin" not in cmd and cmd[-2:] == ["history", "commit"]
    assert kwargs["stdin"] == subprocess.DEVNULL


def test_env_defaults_to_the_process_and_an_explicit_one_wins(monkeypatch):
    monkeypatch.setenv("DETACHED_SPY", "process")
    calls = spy(monkeypatch)
    detached.start(None, [])
    detached.start(None, [], env={**os.environ, "DETACHED_SPY": "given"})
    assert [c[1]["env"]["DETACHED_SPY"] for c in calls] == ["process", "given"]


def test_a_start_that_fails_is_ignored(monkeypatch):
    def refuse(cmd, **kwargs):
        raise FileNotFoundError(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
    detached.start(None, [], "raw")
