"""Drops the caller's git and session environment; shared by the autouse fixture and the test that proves it works."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from memory_cli.entry.settle import SESSION_VARS

if TYPE_CHECKING:
    from pathlib import Path

    import pytest


# `MEM_UNSUPPORTED_OS_OK` lets the engine start on native Windows while the port is unfinished
# (`memory_cli/__init__.py`). `SYSTEMROOT` is what Python needs there to load its socket module (WinError 10106
# otherwise) and `USERPROFILE` is where `Path.home()` looks (the autouse fixture points it at the test home).
_CHILD_BASICS = ("MEM_UNSUPPORTED_OS_OK", "SYSTEMROOT", "USERPROFILE")


def os_gate() -> dict[str, str]:
    """The variables a child needs when a test builds its environment from scratch: the import gate, and on
    Windows the system and home variables Python itself requires. Nothing else leaks in."""
    return {k: v for k, v in os.environ.items() if k in _CHILD_BASICS}


def set_home(monkeypatch: pytest.MonkeyPatch, home: str | Path | None) -> None:
    """The home folder `Path.expanduser` sees: it reads `HOME` on POSIX and `USERPROFILE` on Windows (None: neither)."""
    for name in ("HOME", "USERPROFILE"):
        if home is None:
            monkeypatch.delenv(name, raising=False)
        else:
            monkeypatch.setenv(name, str(home))


def drop_inherited_env(monkeypatch: pytest.MonkeyPatch) -> None:
    """A worktree exports GIT_DIR to hooks, and a session its own variables: tests must not act on or read them."""
    for name in [n for n in os.environ if n.startswith("GIT_") or n in SESSION_VARS]:
        monkeypatch.delenv(name)
