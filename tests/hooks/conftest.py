import threading
import types

import pytest
from memory_cli.core.platform import processes
from memory_cli.hooks import dispatch
from memory_cli.hooks import input as hook_input


class FakeClock:
    """A `time` module stand-in whose `monotonic()` moves only when the test says so."""

    def __init__(self) -> None:
        self.now = 1000.0

    def monotonic(self) -> float:
        return self.now


class _RecordingThread(threading.Thread):
    """Runs its target but does not wait: `join` only records the timeout the handler asked for."""

    timeouts: list[float | None]

    def join(self, timeout: float | None = None) -> None:
        self.timeouts.append(timeout)


@pytest.fixture
def limit_given_to_worker(monkeypatch):
    """`give(event, handler_module, waited)` runs the hook `event` through the dispatcher with a fake clock that
    advances `waited` seconds inside the stdin read, and returns the seconds the handler gave its worker thread to
    finish: the handler's time limit minus what the hook had already spent. No real wait happens."""

    def give(event: str, handler_module, waited: float) -> float:
        clock = FakeClock()
        timeouts: list[float | None] = []
        thread = type("Thread", (_RecordingThread,), {"timeouts": timeouts})

        def read_stdin(_fd, _deadline):
            clock.now += waited
            return "{}"

        monkeypatch.setattr(dispatch, "time", clock)
        monkeypatch.setattr(hook_input, "time", clock)
        monkeypatch.setattr(hook_input, "read_stdin", read_stdin)
        monkeypatch.setattr(handler_module, "threading", types.SimpleNamespace(Thread=thread))
        assert dispatch.run([event], stdin_fd=0, deadline=2) == 0
        (timeout,) = timeouts
        assert timeout is not None
        return timeout

    return give


@pytest.fixture
def started(monkeypatch):
    """The detached starts of a hook: (command, kwargs, what was written to the child's input)."""
    calls = []

    def popen(cmd, **kwargs):
        stdin = kwargs["stdin"]  # the hook closes its file at once: read what it handed over now
        written = [stdin.read()] if hasattr(stdin, "read") else []
        calls.append((cmd, kwargs, written))
        return object()

    monkeypatch.setattr(processes, "popen_detached", popen)
    return calls


@pytest.fixture(params=[FileNotFoundError, RuntimeError], ids=lambda error: error.__name__)
def start_refused(monkeypatch, request):
    """Every detached start raises: a hook whose start is refused stays silent and exits 0."""

    def refuse(cmd, **kwargs):
        raise request.param(cmd[0])

    monkeypatch.setattr(processes, "popen_detached", refuse)
