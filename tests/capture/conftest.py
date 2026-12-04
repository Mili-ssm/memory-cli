"""The capture folder's fixtures: the shared world, the capture module under test, the starting Codex rollout."""

import pytest
from capture_world import load_capture, rollout
from memory_cli.capture import sweep
from support.capture import world

__all__ = ["world"]  # imported so pytest finds the fixture by its name


@pytest.fixture
def mod(world, monkeypatch):
    load_capture(monkeypatch, world, world.tmp / "started")
    return sweep


@pytest.fixture
def here(world):
    """The starting session: a Codex rollout of today."""
    return rollout(world, "start", age=0)
