"""A fake detached session process for `headless.run_raw`: no child starts and no tree kill reaches a real pid.

`run_raw` starts the session through `processes.popen_detached` and kills a timed-out tree with
`processes.kill_tree`; `fake_session` replaces both and records what the engine asked of them."""

from __future__ import annotations

import subprocess
from typing import TYPE_CHECKING, Any

from memory_cli.core import headless

if TYPE_CHECKING:
    import pytest


class FakeSession:
    """What `popen_detached` returns and records. `output` is the whole stdout of a run that ends in time;
    `partial` (not None) makes the first `communicate` time out with it as `output`, the way a session that outlives
    its limit does, and `drained` is what the second `communicate` (after the kill) then returns."""

    def __init__(
        self,
        output: bytes | str | None = b"",
        *,
        partial: bytes | str | None = None,
        timed_out: bool = False,
        drained: bytes | str | None = None,
        interrupt: BaseException | None = None,
    ) -> None:
        self.output = output
        self.partial = partial
        self.timed_out = timed_out
        self.drained = drained
        self.interrupt = interrupt
        self.calls: list[tuple[list[str], dict[str, Any]]] = []
        self.communicated: list[tuple[bytes | None, float | None]] = []
        self.killed: list[dict[str, Any]] = []
        self.waited = False
        self.kill_error: BaseException | None = None
        self.stdin = self.stdout = self.stderr = None
        self.returncode = 0

    @property
    def cmd(self) -> list[str]:
        return self.calls[-1][0]

    @property
    def kwargs(self) -> dict[str, Any]:
        return self.calls[-1][1]

    def popen(self, cmd: list[str], **kwargs: Any) -> FakeSession:
        self.calls.append((cmd, kwargs))
        return self

    def communicate(
        self,
        input: bytes | None = None,  # ruff: ignore[builtin-argument-shadowing]  # Popen's name
        timeout: float | None = None,
    ) -> tuple[Any, Any]:
        self.communicated.append((input, timeout))
        if self.interrupt is not None:
            raise self.interrupt
        if self.timed_out and not self.killed:
            raise subprocess.TimeoutExpired(self.calls[-1][0], timeout or 0, output=self.partial)
        if self.timed_out:
            if self.drained is None:
                raise subprocess.TimeoutExpired(self.calls[-1][0], timeout or 0)
            return self.drained, b""
        return self.output, b""

    def kill(self, **kwargs: Any) -> None:
        self.killed.append(kwargs)
        if self.kill_error is not None:
            raise self.kill_error

    def wait(self) -> int:
        self.waited = True
        return self.returncode


def fake_session(
    monkeypatch: pytest.MonkeyPatch, session: FakeSession | None = None
) -> FakeSession:
    """Route `headless.run_raw` to `session` (an empty successful one by default)."""
    session = session or FakeSession()
    monkeypatch.setattr(headless.processes, "popen_detached", session.popen)
    monkeypatch.setattr(
        headless.processes, "kill_tree", lambda process, **kwargs: session.kill(**kwargs)
    )
    return session
