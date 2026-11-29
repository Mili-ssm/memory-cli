"""The unattended `mem-auto` trial harness (`evals/auto/run_trial.py`) passes its own offline check: every scenario
against a fake `claude`, no network and no cost."""

import subprocess
import sys

import pytest
from support.paths import PLUGIN

pytestmark = pytest.mark.slow

HARNESS = PLUGIN / "evals" / "auto" / "run_trial.py"


def test_self_check_passes_offline() -> None:
    found = subprocess.run(
        [sys.executable, str(HARNESS), "--self-check"],
        capture_output=True,
        text=True,
        check=False,
        timeout=600,
    )
    assert found.returncode == 0, found.stdout[-1500:] + found.stderr[-1500:]
    assert "self-check passed" in found.stdout
