"""Resolved roots of the suite, so a test never computes them from its own `__file__`."""

from pathlib import Path

TESTS = Path(__file__).resolve().parent.parent
ENGINE = TESTS.parent  # the repository root: it holds `memory_cli/` and `pyproject.toml`
PACKAGE = ENGINE / "memory_cli"
FIXTURE = TESTS / "fixtures" / "valid"
