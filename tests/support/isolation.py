"""Drops the caller's git and session environment; shared by the autouse fixture and the test that proves it works."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from memory_cli.entry.settle import SESSION_VARS

if TYPE_CHECKING:
    import pytest


def drop_inherited_env(monkeypatch: pytest.MonkeyPatch) -> None:
    """A worktree exports GIT_DIR to hooks, and a session its own variables: tests must not act on or read them."""
    for name in [n for n in os.environ if n.startswith("GIT_") or n in SESSION_VARS]:
        monkeypatch.delenv(name)
