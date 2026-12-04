"""Drops the caller's git and session environment; shared by the autouse fixture and the test that proves it works."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from memory_cli.entry.settle import SESSION_VARS

if TYPE_CHECKING:
    from pathlib import Path

    import pytest


def os_gate() -> dict[str, str]:
    """The variable that lets the engine start on native Windows while the port is unfinished (`memory_cli/__init__.py`).
    A child whose environment a test builds from scratch needs it, or the child stops at the gate."""
    return {k: v for k, v in os.environ.items() if k == "MEM_UNSUPPORTED_OS_OK"}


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
