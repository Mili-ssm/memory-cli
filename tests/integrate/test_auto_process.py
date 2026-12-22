"""`mem-auto` as a real process with the integration phase: killed while its intent exists, then run again."""

from __future__ import annotations

import os
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from integrate_world import (  # ruff: ignore[unused-import]  (a fixture)
    LOGS,
    snapshot,
    store_with_part,
    world,
)
from memory_cli.core import auto_state, jobs
from memory_cli.integrate import state as run_state
from support import process_mode
from support.paths import ENGINE

pytestmark = pytest.mark.slow

if TYPE_CHECKING:
    from integrate_world import World

WAIT = 60  # seconds for the intent file to appear


def _auto(world: World, threshold: str) -> subprocess.Popen:
    env = {**os.environ, "CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true"}
    return subprocess.Popen(
        [
            *process_mode.mem_command("mem-auto"), "run", "--store", str(world.store.root), "--claude", str(world.claude),
            "--threshold", threshold, "--budget", "2",
        ],
        env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, cwd=ENGINE,
    )  # fmt: skip


def test_a_run_killed_with_its_intent_on_disk_is_reconciled_by_the_next_trigger(world):
    before = snapshot(world.store.root, LOGS)
    row = world.row("n-new")
    world.answers(
        "applied 0, left 0", row, row, row, row
    )  # the curator, then place and check (twice, if redone)
    intent = world.folder / run_state.INTENT_FILE
    proc = _auto(world, "1")
    end = time.time() + WAIT
    while time.time() < end and not intent.exists() and proc.poll() is None:
        time.sleep(0.002)
    assert intent.exists(), "the run ended before it wrote its intent"
    proc.kill()  # SIGKILL on POSIX, TerminateProcess on Windows
    proc.wait(timeout=WAIT)
    assert proc.returncode == (-signal.SIGKILL if sys.platform != "win32" else 1)
    state_dir = auto_state.auto_dir(Path(os.environ["MEM_DATA"]), world.store.root)
    assert jobs.read_json(state_dir / jobs.STATUS_NAME)["retry"] == ["integrate"]
    # no new records and a threshold nothing reaches: only the mark triggers this run, and it runs integration alone
    rerun = _auto(world, "1000")
    assert rerun.wait(timeout=WAIT * 2) == 0
    assert not intent.exists()
    assert not (world.store.root / ".integrate-recovery" / "journal.json").exists()
    status = jobs.read_json(state_dir / jobs.STATUS_NAME)
    assert status["state"] == "ok" and status["retry"] == []
    log = Path(status["log"]).read_text(encoding="utf-8")
    assert (
        "curator:" not in log and "integrate: cost=" in log
    )  # no curator, no synthesis: only the marked phase
    after = snapshot(world.store.root, LOGS)
    if world.attached("n-new"):  # exactly one committed group
        assert world.store.section().count("Rust moves values by default.") == 1
    else:
        assert after == before
