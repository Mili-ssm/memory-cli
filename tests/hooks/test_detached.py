"""The shared detached start: argv, environment and standard input of the child (a spy replaces the process start)."""

import io
import os
import subprocess
import time

from memory_cli.core.platform import processes
from memory_cli.hooks import detached


class _Child:
    def __init__(self):
        self.stdin = io.BytesIO()


def spy(monkeypatch):
    calls = []

    def popen(cmd, **kwargs):
        child = _Child()
        written = []
        child.stdin.close = lambda: written.append(child.stdin.getvalue())  # pyright: ignore[reportAttributeAccessIssue]
        calls.append((cmd, kwargs, written))
        return child

    monkeypatch.setattr(processes, "popen_detached", popen)
    return calls


def test_a_text_is_fed_to_the_child_and_its_input_closed(monkeypatch):
    calls = spy(monkeypatch)
    detached.start("mem-capture", ["sweep"], "raw")
    ((cmd, kwargs, written),) = calls
    assert cmd[-3:] == ["--bin", "mem-capture", "sweep"]
    assert kwargs["stdin"] == subprocess.PIPE and kwargs["stdout"] == subprocess.DEVNULL
    assert kwargs["stderr"] == subprocess.DEVNULL
    end = time.monotonic() + 5  # the input is handed over on a thread of its own
    while not written and time.monotonic() < end:
        time.sleep(0.01)
    assert written == [b"raw"]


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
