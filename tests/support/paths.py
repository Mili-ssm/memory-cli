"""Resolved roots of the engine suite, so a test never computes them from its own `__file__`."""

from pathlib import Path

TESTS = Path(__file__).resolve().parent.parent
ENGINE = TESTS.parent
PACKAGE = ENGINE / "memory_cli"
PLUGIN = ENGINE.parent
FIXTURE = TESTS / "fixtures" / "valid"
