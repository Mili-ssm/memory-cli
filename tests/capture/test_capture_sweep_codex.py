"""The sweep on Codex: rollouts of all projects share one folder per day (ADR 0038)."""

import datetime
import json
import os
import subprocess
import time

from capture_world import (
    DAY,
    load_capture,
    rollout,
    start,
    swept,
)
from memory_cli.capture import state as capture_state
from memory_cli.capture import sweep


def test_sweep_on_codex_day_folder_picks_codex_sessions_only(world, mod, here, monkeypatch):
    rollout(world, "mine")
    (world.transcript.parent / "claude-one.jsonl").write_text(world.transcript.read_text())
    os.utime(world.transcript.parent / "claude-one.jsonl", (time.time() - DAY, time.time() - DAY))
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-mine"]


def test_sweep_reads_previous_day_folders(world, mod, here, monkeypatch):
    rollout(world, "yesterday", days_ago=1)
    rollout(world, "five-days", days_ago=5, age=5 * DAY)
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-yesterday", "rollout-five-days"]


def test_other_project_rollouts_do_not_consume_examined(world, mod, here, monkeypatch):
    elsewhere = world.tmp / "elsewhere"
    elsewhere.mkdir()
    for n in range(capture_state.SWEEP_MAX_EXAMINED + 2):
        rollout(world, f"other{n}", cwd=elsewhere, age=DAY + n)
    rollout(world, "mine", age=3 * DAY)
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-mine"]


def test_subagent_rollouts_not_swept(world, mod, here, monkeypatch):
    rollout(world, "child", source="subagent")
    rollout(world, "mine", age=2 * DAY)
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-mine"]


def test_sweep_skips_folder_without_memory_dir(world, monkeypatch):
    plain = world.tmp / "plain"
    plain.mkdir()
    subprocess.run(["git", "init", "-q", str(plain)], check=True)
    mod = sweep
    load_capture(monkeypatch, world, world.tmp / "started")
    here = rollout(world, "start", age=0, cwd=plain)
    rollout(world, "idle", cwd=plain)
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == [] and capture_state.sweeps_today(world.data, time.time()) == 0
    assert (
        capture_state.swept_size(world.data, "rollout-idle") is not None
    )  # settled without a model run


def _count_first_lines(mod, monkeypatch):
    opened = []
    real = mod._first_line
    monkeypatch.setattr(mod, "_first_line", lambda path: opened.append(path.stem) or real(path))
    return opened


def test_subagent_rollouts_are_read_once_not_every_start(world, mod, here, monkeypatch):
    kids = [rollout(world, f"child{n}", source="subagent", age=DAY + n) for n in range(3)]
    start(mod, world, monkeypatch, transcript=here)
    opened = _count_first_lines(mod, monkeypatch)
    start(mod, world, monkeypatch, transcript=here)
    assert not {k.stem for k in kids} & set(opened)


def test_other_project_rollout_stays_for_its_own_project(world, mod, here, monkeypatch):
    elsewhere = world.tmp / "elsewhere"
    elsewhere.mkdir()
    other = rollout(world, "other", cwd=elsewhere)
    start(mod, world, monkeypatch, transcript=here)
    assert capture_state.swept_size(world.data, other.stem) is None


def test_oversized_first_line_is_not_a_codex_session(world, mod, tmp_path):
    big = tmp_path / "big.jsonl"
    big.write_text("x" * (mod.FIRST_LINE_LIMIT + 10) + "\n", encoding="utf-8")
    assert not mod._first_line(big)
    assert not mod._is_codex_rollout(big)


def test_day_folder_boundary_is_today_and_the_max_age_days_before(world, mod, here, monkeypatch):
    days = capture_state.SWEEP_MAX_AGE_DAYS
    rollout(world, "edge", days_ago=days, age=days * DAY - 60)
    rollout(world, "beyond", days_ago=days + 1, age=days * DAY - 60)
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-edge"]


def test_day_folders_cross_month_and_year(world, mod, here, monkeypatch):
    now = datetime.datetime(2027, 1, 2, 12).timestamp()
    folders = mod._sweep_folders(here, now)
    assert folders[0].parts[-3:] == ("2027", "01", "02")
    assert folders[3].parts[-3:] == ("2026", "12", "30")
    assert folders[-1].parts[-3:] == ("2026", "12", "26")
    assert len(folders) == capture_state.SWEEP_MAX_AGE_DAYS + 1


def test_rollout_without_thread_source_is_an_owner_session(world, mod, here, monkeypatch):
    path = rollout(world, "older-codex")
    rows = path.read_text(encoding="utf-8").splitlines()
    first = json.loads(rows[0])
    del first["payload"]["thread_source"]  # older Codex releases wrote no thread_source
    stat = path.stat()
    path.write_text("\n".join([json.dumps(first), *rows[1:]]) + "\n", encoding="utf-8")
    os.utime(path, (stat.st_atime, stat.st_mtime))
    start(mod, world, monkeypatch, transcript=here)
    assert swept(world) == ["rollout-older-codex"]


def test_a_codex_start_with_an_unwritten_first_line_is_still_codex(world, mod, here):
    here.write_text("")  # the starting rollout exists but has no first line yet
    assert mod._is_codex_rollout(here)
    assert len(mod._sweep_folders(here, time.time())) > 1  # the day folders, not its own folder


def test_a_claude_path_with_no_readable_first_line_is_not_codex(world, mod):
    assert not mod._is_codex_rollout(world.transcript)
