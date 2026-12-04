"""`capture_state`: the state of background captures (per-session offsets, failure line, run pruning)."""

import datetime
import os
import subprocess
import sys
import time
from pathlib import Path

import pytest
from memory_cli.capture import state as capture_state
from memory_cli.capture import sweep as capture_sweep
from memory_cli.core import jobs
from support import clock
from support.modes import assert_mode

OFFSET = 42
PRIVATE_FILE = 0o600
PRIVATE_DIR = 0o700
KEPT_RUNS = 20


def test_session_round_trip_and_private_modes(tmp_path):
    assert capture_state.read_session(tmp_path, "s-1") == {"offset": 0, "attempts": 0}
    capture_state.save_session(tmp_path, "s-1", OFFSET, 1)
    assert capture_state.read_session(tmp_path, "s-1")["offset"] == OFFSET
    assert capture_state.read_session(tmp_path, "s-1")["attempts"] == 1
    path = capture_state.session_path(tmp_path, "s-1")
    assert path.parent == tmp_path / "capture" / "sessions" and "s-1" not in path.name
    assert_mode(path, PRIVATE_FILE)
    assert_mode(path.parent, PRIVATE_DIR)
    assert_mode(capture_state.capture_dir(tmp_path), PRIVATE_DIR)


def test_an_unreadable_session_file_reads_as_zeros(tmp_path):
    capture_state.save_session(tmp_path, "s-2", 7, 1)
    capture_state.session_path(tmp_path, "s-2").write_text("{not json")
    assert capture_state.read_session(tmp_path, "s-2") == {"offset": 0, "attempts": 0}


def test_failure_line(tmp_path):
    now = time.time()
    assert capture_state.failure_line(None, now) is None
    assert capture_state.failure_line(tmp_path, now) is None
    status = capture_state.capture_dir(tmp_path) / jobs.STATUS_NAME
    jobs.private_dir(status.parent)
    jobs.write_json(
        status, {"failure": {"at": now, "reason": "no claude binary", "log": "/x/y.log"}}
    )
    line = capture_state.failure_line(tmp_path, now)
    assert line is not None
    assert (
        line.startswith("Automatic capture failed on ")
        and "no claude binary; log: /x/y.log" in line
    )
    assert line.endswith("(mem-capture ack clears this).")
    started = now - jobs.STALE_RUNNING_SECONDS - 10
    jobs.write_json(status, {"state": "running", "started": started})
    running = capture_state.failure_line(tmp_path, now)
    assert running is not None
    assert "the run did not finish" in running


def test_prune_runs_keeps_the_newest_and_drops_the_old(tmp_path):
    now = time.time()
    for i in range(22):
        folder = tmp_path / f"run-{i:02d}"
        folder.mkdir()
        os.utime(folder, (now - i * 60, now - i * 60))
    old = tmp_path / "run-old"
    old.mkdir()
    os.utime(old, (now - 15 * 86400, now - 15 * 86400))
    capture_state.prune_runs(tmp_path, capture_state.KEEP_RUNS, capture_state.KEEP_RUN_DAYS, now)
    left = sorted(p.name for p in tmp_path.iterdir())
    assert (
        len(left) == KEPT_RUNS
        and "run-old" not in left
        and "run-00" in left
        and "run-21" not in left
    )


def test_prune_runs_age_alone_removes_an_old_folder(tmp_path):
    now = time.time()
    for name, age in (("a", 60), ("b", 120), ("old", 15 * 86400)):
        (tmp_path / name).mkdir()
        os.utime(tmp_path / name, (now - age, now - age))
    capture_state.prune_runs(tmp_path, 20, 14, now)
    assert sorted(p.name for p in tmp_path.iterdir()) == ["a", "b"]


def test_prune_runs_ignores_symlinks_and_files(tmp_path):
    now = time.time()
    runs, outside = tmp_path / "runs", tmp_path / "outside"
    runs.mkdir()
    outside.mkdir()
    (outside / "keep.txt").write_text("x")
    (runs / "link").symlink_to(outside, target_is_directory=True)
    (runs / "file.txt").write_text("x")
    for i in range(2):
        (runs / f"r{i}").mkdir()
        os.utime(runs / f"r{i}", (now - 100 - i, now - 100 - i))
    os.utime(outside, (now, now))
    capture_state.prune_runs(runs, 2, 14, now)
    assert (
        (outside / "keep.txt").exists()
        and (runs / "link").is_symlink()
        and (runs / "file.txt").exists()
    )
    assert (runs / "r0").is_dir() and (runs / "r1").is_dir()  # the link did not take a keep slot


def test_read_session_accepts_only_non_negative_ints(tmp_path):
    for bad in (True, -1, "5", [3], 2.5):
        capture_state.save_session(tmp_path, "s", 1, 1)
        jobs.write_json(capture_state.session_path(tmp_path, "s"), {"offset": bad, "attempts": bad})
        assert capture_state.read_session(tmp_path, "s") == {"offset": 0, "attempts": 0}, bad


def test_failure_line_survives_a_malformed_at(tmp_path):
    status = capture_state.capture_dir(tmp_path) / jobs.STATUS_NAME
    jobs.private_dir(status.parent)
    jobs.write_json(status, {"failure": {"at": "x", "reason": "r"}})
    now = time.time()
    line = capture_state.failure_line(tmp_path, now)
    assert line is not None
    assert line.startswith("Automatic capture failed on ") and "r; log:" in line


@pytest.mark.slow
def test_capture_state_imports_without_yaml_records_or_capture_extract():
    engine = str(Path(capture_state.__file__).parent.parent.parent)
    code = (
        "import sys\nfor n in ('yaml', 'memory_cli.memories', 'memory_cli.notes', 'memory_cli.capture.extract'):\n    sys.modules[n] = None\n"
        f"sys.path.insert(0, {engine!r})\nfrom memory_cli.capture import state\n"
    )
    done = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=False)
    assert done.returncode == 0, done.stderr


@pytest.mark.parametrize(
    "contents",
    ['{"transcripts":[1]}', "[]", '{"transcripts":"x"}', "{bad", "[" * 100000],
    ids=["non-string-item", "list", "string-list", "bad-json", "deep-nesting"],
)
def test_a_malformed_exclusion_registry_fails_closed(tmp_path, contents):
    (tmp_path / "capture").mkdir()
    (tmp_path / "capture" / "excluded.json").write_text(contents)
    with pytest.raises(capture_state.ExclusionRegistryError):
        capture_state.exclusions(tmp_path)
    with pytest.raises(capture_state.ExclusionRegistryError):
        capture_state.is_excluded(tmp_path, tmp_path / "t.jsonl")
    with pytest.raises(capture_state.ExclusionRegistryError):
        capture_state.exclude(tmp_path, tmp_path / "t.jsonl")
    assert (tmp_path / "capture" / "excluded.json").read_text() == contents  # nothing overwritten


def test_an_unreadable_exclusion_registry_fails_closed(tmp_path):
    (tmp_path / "capture" / "excluded.json").mkdir(
        parents=True
    )  # a directory: read_text raises OSError
    with pytest.raises(capture_state.ExclusionRegistryError):
        capture_state.exclusions(tmp_path)


def test_a_missing_exclusion_registry_excludes_nothing_and_exclude_round_trips(tmp_path):
    transcript = tmp_path / "t.jsonl"
    assert capture_state.exclusions(tmp_path) == set()
    assert not capture_state.is_excluded(tmp_path, transcript)
    (tmp_path / "capture").mkdir()  # the caller holds the capture lock, so the folder exists
    capture_state.exclude(tmp_path, transcript)
    assert capture_state.is_excluded(tmp_path, transcript)
    assert not capture_state.is_excluded(tmp_path, tmp_path / "other.jsonl")


def _utc(day, hour, minute, second):
    """A UTC timestamp in January 2026."""
    return datetime.datetime(2026, 1, day, hour, minute, second, tzinfo=datetime.UTC).timestamp()


def test_the_daily_sweep_count_resets_at_utc_midnight(tmp_path, monkeypatch):
    # a zone far from UTC, so a local-day count would split the days elsewhere on any host
    zone = (
        "KIT-14" if sys.platform == "win32" else "Pacific/Kiritimati"
    )  # the Windows C runtime ignores IANA names
    monkeypatch.setenv("TZ", zone)
    clock.set_zone(zone)
    try:
        before_midnight = _utc(1, 23, 59, 59)
        midnight = _utc(2, 0, 0, 0)
        assert capture_state.sweeps_today(tmp_path, before_midnight) == 0
        for _ in range(capture_state.SWEEP_MAX_PER_DAY):
            capture_state.note_sweep(tmp_path, before_midnight)
        assert (
            capture_state.sweeps_today(tmp_path, before_midnight) == capture_state.SWEEP_MAX_PER_DAY
        )
        assert capture_state.sweeps_today(tmp_path, midnight) == 0
        capture_state.note_sweep(tmp_path, midnight)
        assert capture_state.sweeps_today(tmp_path, midnight) == 1
        assert (
            capture_state.sweeps_today(tmp_path, before_midnight) == 0
        )  # the file now holds the new day
    finally:
        monkeypatch.undo()
        clock.set_zone(os.environ.get("TZ"))


def test_a_corrupt_sweep_day_file_counts_zero(tmp_path):
    (tmp_path / "capture").mkdir()
    now = _utc(1, 12, 0, 0)
    for contents in (
        '{"day": "2026-01-01", "count": -3}',
        '{"day": "2026-01-01", "count": true}',
        "[]",
    ):
        (tmp_path / "capture" / capture_state.SWEEP_DAY_NAME).write_text(contents)
        assert capture_state.sweeps_today(tmp_path, now) == 0


def test_the_sweep_cap_stops_at_the_per_day_limit(tmp_path):
    now = _utc(1, 12, 0, 0)
    limit = capture_state.SWEEP_MAX_PER_DAY
    for _ in range(limit - 1):
        capture_state.note_sweep(tmp_path, now)
    assert not capture_sweep._sweep_limit_reached(tmp_path, now, 0, 0)
    capture_state.note_sweep(tmp_path, now)
    assert capture_sweep._sweep_limit_reached(tmp_path, now, 0, 0)


@pytest.mark.parametrize(
    ("age", "swept"),
    [
        (capture_state.SWEEP_IDLE_SECONDS - 1, False),
        (capture_state.SWEEP_IDLE_SECONDS, True),
        (capture_state.SWEEP_IDLE_SECONDS + 1, True),
        (capture_state.SWEEP_MAX_AGE_DAYS * 86400, True),
        (capture_state.SWEEP_MAX_AGE_DAYS * 86400 + 1, False),
    ],
    ids=["idle-1", "idle", "idle+1", "max-age", "max-age+1"],
)
def test_sweep_eligibility_boundaries_are_inclusive(tmp_path, age, swept):
    now = _utc(10, 12, 0, 0)
    current, other = tmp_path / "current.jsonl", tmp_path / "other.jsonl"
    current.write_text("{}\n")
    other.write_text("{}\n")
    os.utime(other, (now - age, now - age))
    found = capture_sweep._idle_sessions(current, now, codex=False)
    assert [path for _, _, path in found] == ([other] if swept else [])
