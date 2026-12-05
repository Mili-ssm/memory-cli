"""`bin/mem-capture auto` and `ack`: the background capture, with a fake `claude` and invented transcripts."""

import json
import os
import shutil
import subprocess
import time
from pathlib import Path

import pytest
from capture_world import (
    CAPTURE,
    auto,
    auto_process,
    env_of,
    failure,
    held_lock,
    load_capture,
    log_lines,
    offset_of,
    run_main,
    set_cands,
    status,
    window,
)
from memory_cli.capture import auto as capture_auto
from memory_cli.capture import extract as capture_extract
from memory_cli.capture import state as capture_state
from memory_cli.core import jobs
from support.capture import GOOD, SPEC, entry, hook, lines_for, mem
from support.markers import needs_uv
from support.modes import assert_mode
from support.waiting import wait_until

SECOND = {
    **GOOD,
    "claim": "Keep the fixtures small: the large ones made the suite slow last week.",
    "evidence": "the large ones are slow",
}


LINES = len(SPEC)  # lines of the base transcript; it holds 4 owner lines
AFTER_APPEND = 18  # lines once `append(..., "OAOAOA")` has run on it
AFTER_SHORT = 20  # lines once a short remainder and then "OAOAOA" were appended
LONG = 220  # owner lines of the long transcripts (more than MAX_WINDOWS windows)
QUIET = 100  # assistant-only lines of the "no owner lines" transcript
RUNS = 2  # model sessions after two runs
HOLD = 0.5  # seconds the test holds the capture lock
PRIVATE_DIR = 0o700
PRIVATE_FILE = 0o600
DEFAULT_LOCK_WAIT = 900
MAX_WINDOWS = capture_state.MAX_WINDOWS
MAX_NEW = capture_state.MAX_NEW_PER_TRIGGER


def append(path, spec):
    with path.open("a", encoding="utf-8") as f:
        f.write(lines_for(spec, len(path.read_text().splitlines())))


def test_off_by_default(world):
    done = auto(world, option=None)
    assert done.returncode == 0 and not done.stdout and not done.stderr
    assert not world.cdir.exists() and world.calls() == []
    assert auto(world, option="yes").returncode == 0 and not world.cdir.exists()


@needs_uv
@pytest.mark.slow
def test_auto_and_ack_work_as_processes(world):
    failed = auto_process(world, mode="exit1")
    assert failed.returncode == 0 and not failed.stdout
    assert failure(world).startswith("Automatic capture failed on")
    ack = subprocess.run(
        [*CAPTURE, "ack"], env=env_of(world), check=False, capture_output=True, text=True
    )
    assert ack.returncode == 0 and ack.stdout == "acknowledged: the failure line is cleared\n"
    assert capture_state.failure_line(world.data, time.time()) is None
    done = auto_process(world)
    assert done.returncode == 0 and not done.stdout and not done.stderr
    assert offset_of(world) == LINES and status(world)["state"] == "ok"


def test_first_run_writes_and_saves_offset(world):
    done = auto(world)
    assert done.returncode == 0 and not done.stdout and not done.stderr
    listing = mem(world, "memories")
    assert GOOD["claim"] in listing and "from transcript, unconfirmed" in listing
    assert offset_of(world) == LINES and status(world)["state"] == "ok"
    (line,) = log_lines(world)
    assert (
        line["windows"] == 1
        and line["written"]["remembered"] == 1
        and line["trigger"] == "session-end"
    )
    assert line["kept"] == 1 and line["offset"] == LINES and line["cost"] == pytest.approx(0.03)
    assert_mode(world.cdir, PRIVATE_DIR)
    assert_mode(world.cdir / "status.json", PRIVATE_FILE)
    assert (Path(status(world)["log"]) / "log.txt").is_file()


# macOS: the process reads TMPDIR (the fixture's folder), where the in-process run keeps the real temp folder, so the project is no longer "temporary"
@pytest.mark.inprocess_only
def test_second_run_reads_only_new_lines(world):
    assert auto(world).returncode == 0
    append(world.transcript, "OAOAOA")
    assert auto(world).returncode == 0
    assert (
        window(world)["lines"] == [13, 18]
        and len(world.calls()) == RUNS
        and offset_of(world) == AFTER_APPEND
    )


# macOS: the process reads TMPDIR (the fixture's folder), where the in-process run keeps the real temp folder, so the project is no longer "temporary"
@pytest.mark.inprocess_only
def test_same_session_twice_adds_no_sighting(world):
    assert auto(world).returncode == 0
    handle = window(world)["written"][0]["handle"]
    append(world.transcript, "OAOAOA")
    set_cands(world, [{**GOOD, "same_as": handle}])
    assert auto(world).returncode == 0
    assert len(world.calls()) == RUNS
    shown = mem(world, "show", handle)
    assert shown.count("session abc") == 1, shown


# macOS: the process reads TMPDIR (the fixture's folder), where the in-process run keeps the real temp folder, so the project is no longer "temporary"
@pytest.mark.inprocess_only
def test_short_remainder_keeps_offset(world):
    assert auto(world).returncode == 0
    append(world.transcript, "OA")
    assert auto(world).returncode == 0
    assert offset_of(world) == LINES and len(world.calls()) == 1
    append(world.transcript, "OAOAOA")
    assert auto(world).returncode == 0
    assert (
        window(world)["lines"] == [13, 20]
        and len(world.calls()) == RUNS
        and offset_of(world) == AFTER_SHORT
    )


def test_long_stretch_stops_at_max_windows(world):
    world.transcript.write_text(lines_for("O" * LONG, pad=1900))
    set_cands(world, [])
    assert auto(world).returncode == 0
    assert len(world.calls()) == MAX_WINDOWS
    assert offset_of(world) == window(world, 3)["lines"][1] < LONG
    assert log_lines(world)[-1]["more"] is True and log_lines(world)[-1]["windows"] == MAX_WINDOWS
    assert log_lines(world)[-1]["cost"] == pytest.approx(0.09)  # the sum of the three windows
    stopped = offset_of(world)
    assert auto(world).returncode == 0
    assert len(world.calls()) > MAX_WINDOWS and window(world)["lines"][0] == stopped + 1


def test_stops_after_five_new_records(world):
    world.transcript.write_text(lines_for("O" * LONG, pad=1900))
    words = ["alpha", "bravo", "charlie", "delta", "echo"]
    set_cands(
        world,
        [
            {
                **GOOD,
                "claim": f"Never mock the {w} database layer in tests, a mock hid a broken migration.",
                "evidence": "never mock the database in these tests",
            }
            for w in words
        ],
    )
    assert auto(world).returncode == 0
    assert len(world.calls()) == 1
    line = log_lines(world)[-1]
    assert line["written"]["remembered"] == MAX_NEW and line["more"] is True


def test_full_window_without_owner_lines_is_read_and_advances(world):
    text = "".join(
        json.dumps(entry("assistant", [{"type": "text", "text": f"{i} " + "y" * 1900}])) + "\n"
        for i in range(QUIET)
    )
    world.transcript.write_text(text)
    first = capture_extract.extract(world.transcript, 0, True)[1]
    assert first < QUIET
    with world.transcript.open("a") as f:
        f.write(lines_for("OAOAOA", QUIET))
    set_cands(world, [])
    assert auto(world).returncode == 0
    # a full window of autonomous work is long enough to read (ADR 0049 of Agent-Skills)
    assert len(world.calls()) == 2 and window(world, 2)["lines"][0] == first + 1


def test_failure_leaves_a_line_and_keeps_offset(world):
    done = auto(world, mode="exit1")
    assert done.returncode == 0
    saved = capture_state.read_session(world.data, "abc")
    assert saved == {"offset": 0, "attempts": 1}
    assert status(world)["state"] == "failed"
    assert failure(world).startswith("Automatic capture failed on")
    ack = run_main(["ack"], env_of(world))
    assert ack.returncode == 0 and capture_state.failure_line(world.data, time.time()) is None


def test_no_claude_binary_is_a_skip_with_no_retry(world, monkeypatch):
    monkeypatch.delenv("CLAUDE_CODE_EXECPATH", raising=False)
    # PATH is git's own folder only: a symlinked git.exe fails on Windows when git's DLLs sit beside it (Git Bash puts
    # mingw64\bin, which holds them, first on PATH), so the folder is used as it is, without a claude in it
    git_dir = Path(shutil.which("git") or "git").parent
    if shutil.which("claude", path=str(git_dir)):
        pytest.skip("claude sits in git's folder")
    done = run_main(
        ["auto", "--trigger", "session-end"],
        env_of(world, extra={"PATH": str(git_dir)}),
        hook(world),
    )
    assert done.returncode == 0
    assert status(world)["state"] == "ok" and not status(world).get("failure")
    assert capture_state.read_session(world.data, "abc") == {"offset": 0, "attempts": 0}
    assert log_lines(world)[-1]["skipped"].startswith("no claude binary")
    assert log_lines(world)[-1]["failed"] is None


def test_second_failure_skips_the_window(world):
    assert auto(world, mode="badjson").returncode == 0
    assert auto(world, mode="badjson").returncode == 0
    assert capture_state.read_session(world.data, "abc") == {"offset": 12, "attempts": 0}
    assert log_lines(world)[-1]["given_up"] == 1
    append(world.transcript, "OAOAOA")
    assert auto(world).returncode == 0
    assert window(world)["lines"] == [13, 18]


def mem_without_uv(*args, env=None, cwd=None, stdin=None):
    """`bin/mem` as a PATH without `uv` makes it end: exit 127."""
    return subprocess.CompletedProcess(args, 127, "", "uv: command not found")


@pytest.mark.inprocess_only
def test_mem_failure_is_a_failed_window(world):
    done = auto(world, run_mem=mem_without_uv)
    assert done.returncode == 0
    assert offset_of(world) == 0 and capture_state.read_session(world.data, "abc")["attempts"] == 1
    assert failure(world).startswith("Automatic capture failed on")


def test_no_memory_folder_skips(world):
    other = world.tmp / "bare"
    other.mkdir()
    subprocess.run(["git", "init", "-q", str(other)], check=True)
    done = auto(world, stdin=hook(world, cwd=other))
    assert done.returncode == 0 and world.calls() == [] and not (other / ".memory").exists()
    assert log_lines(world)[-1]["skipped"] == "the project has no memory folder"
    assert capture_state.failure_line(world.data, time.time()) is None


def test_cwd_outside_a_project_skips(world):
    plain = world.tmp / "plain"
    plain.mkdir()
    done = auto(world, stdin=hook(world, cwd=plain))
    assert done.returncode == 0 and world.calls() == []
    assert log_lines(world)[-1]["skipped"] == "the project has no memory folder"
    assert capture_state.failure_line(world.data, time.time()) is None


@pytest.mark.parametrize("stdin", ["", "[]", "not json"])
def test_bad_input_is_quiet(world, stdin):
    done = auto(world, stdin=stdin)
    assert done.returncode == 0 and not done.stdout and world.calls() == []
    (line,) = log_lines(world)  # quiet on the terminal, but one log line says the run had no input
    assert line["trigger"] == "session-end" and line["skipped"].startswith("hook input")


def test_a_missing_transcript_is_quiet(world):
    done = auto(world, stdin=hook(world, transcript=world.tmp / "nope.jsonl"))
    assert done.returncode == 0 and world.calls() == []
    assert log_lines(world)[-1]["skipped"].startswith("hook input")


def test_shrunk_transcript_resets_offset(world):
    capture_state.save_session(world.data, "abc", 50, 1)
    assert auto(world).returncode == 0
    assert window(world)["lines"] == [1, 12] and offset_of(world) == LINES


def test_lock_wait_gives_up(world):
    fd = held_lock(world)
    try:
        done = auto(world, extra={"MEM_CAPTURE_LOCK_WAIT": "0.1"})
    finally:
        os.close(fd)
    assert done.returncode == 0 and world.calls() == []
    assert log_lines(world)[-1]["skipped"] == "another capture is running"


@needs_uv
@pytest.mark.slow
def test_waits_for_the_lock_then_continues(world):
    fd = held_lock(world)
    cmd = [
        *CAPTURE,
        "auto",
        "--trigger",
        "session-end",
        "--claude",
        str(world.fake),
    ]
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        env=env_of(world, extra={"MEM_CAPTURE_LOCK_WAIT": "20", "MEM_CAPTURE_LOCK_POLL": "0.1"}),
        text=True,
    )
    began = time.time()
    assert proc.stdin is not None
    proc.stdin.write(hook(world))
    proc.stdin.close()
    time.sleep(HOLD)
    os.close(fd)
    assert proc.wait(timeout=60) == 0
    assert time.time() - began >= HOLD  # it could not start before the lock was released
    assert (
        offset_of(world) == LINES
        and len(world.calls()) == 1
        and log_lines(world)[-1]["skipped"] is None
    )
    assert status(world)["started"] >= began + HOLD


@pytest.mark.slow
def test_pre_compact_waits_then_reads_the_memory(world):
    mem(world, "remember", "--kind", "lesson", "--claim", GOOD["claim"])
    began = time.time()
    assert auto(world, trigger="pre-compact", extra={"MEM_CAPTURE_DELAY": "1"}).returncode == 0
    assert time.time() - began >= 1
    assert (
        status(world)["started"] >= began + 1
    )  # `started` is when the lock was taken, after the delay
    assert log_lines(world)[-1]["trigger"] == "pre-compact"


def test_identical_claim_becomes_a_sighting(world):
    mem(world, "remember", "--kind", "lesson", "--claim", GOOD["claim"])
    assert auto(world).returncode == 0
    assert [c["same_as"] for c in window(world)["candidates"]] == [
        "m:do-not-mock-the-database-in-this-project"
    ]
    written = log_lines(world)[-1]["written"]
    assert written["remembered"] == 0 and written["sighting"] == 1


def test_data_folder_inside_a_repository_works(world, monkeypatch):
    repo = world.tmp / "repo"
    repo.mkdir()
    subprocess.run(["git", "init", "-q", str(repo)], check=True)
    monkeypatch.setenv("MEM_DATA", str(repo / "data"))
    world.data = repo / "data"
    world.cdir = capture_state.capture_dir(world.data)
    assert auto(world).returncode == 0
    assert (
        status(world)["state"] == "ok"
        and window(world)["reason"] is None
        and offset_of(world) == LINES
    )


def test_log_line_has_no_text(world):
    assert auto(world).returncode == 0
    raw = (world.cdir / "log.jsonl").read_text()
    assert GOOD["claim"][:30] not in raw and "never mock" not in raw and str(world.tmp) not in raw


def test_session_index_shows_the_failure_line(world):
    assert auto(world, mode="exit1").returncode == 0
    assert "Automatic capture failed on" in mem(world, "session-index")
    ack = run_main(["ack"], env_of(world))
    assert ack.returncode == 0
    assert "Automatic capture failed on" not in mem(world, "session-index")


def run_raw(world, stdin, cwd, extra=None):
    argv = ["auto", "--trigger", "session-end", "--claude", str(world.fake)]
    return run_main(argv, env_of(world, extra=extra), stdin, cwd=cwd)


@pytest.mark.parametrize("cwd", [None, "", 5, "NOPE"])
def test_a_missing_or_bad_cwd_ends_the_run(world, cwd):
    data = {"transcript_path": str(world.transcript)}
    if cwd is not None:
        data["cwd"] = str(world.tmp / "nope") if cwd == "NOPE" else cwd
    done = run_raw(
        world, json.dumps(data), world.project
    )  # the process's own folder is a project: it must not be used
    assert done.returncode == 0 and not done.stdout and world.calls() == []
    assert log_lines(world)[-1]["skipped"].startswith("hook input")


def test_a_path_stays_out_of_the_log_line(world):
    world.fake = Path("/nonexistent/claude")
    assert auto(world).returncode == 0
    (line,) = log_lines(world)
    assert line["failed"] and "/" not in line["failed"]
    assert str(world.fake) in status(world)["failure"]["reason"]


def stale_status(world, age, state="running"):
    jobs.private_dir(world.cdir)
    jobs.write_json(
        world.cdir / "status.json",
        {"state": state, "started": time.time() - age, "log": "somewhere"},
    )


def ack(world):
    assert run_main(["ack"], env_of(world)).returncode == 0


def test_ack_clears_a_run_that_did_not_finish(world):
    stale_status(world, jobs.STALE_RUNNING_SECONDS + 60)
    assert "did not finish" in failure(world)
    ack(world)
    assert capture_state.failure_line(world.data, time.time()) is None
    assert status(world)["state"] == "failed" and status(world)["log"] == "somewhere"


def test_ack_leaves_a_recent_running_state(world):
    stale_status(world, 60)
    ack(world)
    assert status(world)["state"] == "running"


def test_ack_without_a_status_creates_nothing(world):
    ack(world)
    assert not world.cdir.exists()


def test_an_unexpected_error_leaves_a_log_line(world):
    jobs.private_dir(world.cdir)
    (world.cdir / "runs").write_text("a file where the run folders go")
    assert auto(world).returncode == 0
    assert status(world)["state"] == "failed" and status(world)["failure"]["reason"]
    (line,) = log_lines(world)
    assert line["failed"] and "/" not in line["failed"] and world.calls() == []


def test_an_error_on_unusable_input_leaves_only_a_log_line(world):
    assert auto(world, stdin="[]").returncode == 0
    assert [p.name for p in world.cdir.iterdir()] == ["log.jsonl"] and len(log_lines(world)) == 1


def test_a_success_clears_an_earlier_failure(world):
    assert auto(world, mode="exit1").returncode == 0 and status(world)["state"] == "failed"
    assert auto(world).returncode == 0
    assert status(world)["state"] == "ok" and "failure" not in status(world)


# macOS: the process reads TMPDIR (the fixture's folder), where the in-process run keeps the real temp folder, so the project is no longer "temporary"
@pytest.mark.inprocess_only
def test_budget_option_reaches_the_session(world):
    assert auto(world, extra={capture_state.BUDGET_OPTION: "0.1"}).returncode == 0
    args = world.calls()[0]["args"]
    assert float(args[args.index("--max-budget-usd") + 1]) == pytest.approx(0.1)
    world.transcript.write_text(lines_for("OAOAOAOAOAAA"))
    capture_state.save_session(world.data, "abc", 0, 0)
    assert auto(world, extra={capture_state.BUDGET_OPTION: "lots"}).returncode == 0
    args = world.calls()[1]["args"]
    assert float(args[args.index("--max-budget-usd") + 1]) == pytest.approx(0.25)


def has_content(path):
    """Whether `path` exists with content: the detached process creates the file before it writes to it."""
    return path.exists() and path.stat().st_size > 0


@pytest.mark.inprocess_only
@pytest.mark.slow
def test_a_capture_that_wrote_starts_the_corroboration_pass(world, monkeypatch):
    started = world.tmp / "started"
    load_capture(monkeypatch, world, started, detached=True)
    capture_auto.auto_run("session-end", world.transcript, world.project, str(world.fake))
    wait_until(
        lambda: has_content(started), timeout=10, message="the corroboration pass never started"
    )
    assert started.read_text().split() == ["auto", "--claude", str(world.fake)]
    assert log_lines(world)[-1]["written"]["remembered"] == 1


@pytest.mark.slow
def test_a_capture_that_wrote_nothing_does_not_start_it(world, monkeypatch):
    started = world.tmp / "started"
    load_capture(monkeypatch, world, started, detached=True)
    set_cands(world, [])
    capture_auto.auto_run("session-end", world.transcript, world.project, str(world.fake))
    time.sleep(1)
    assert not started.exists() and log_lines(world)[-1]["written"] == {
        "remembered": 0,
        "sighting": 0,
        "skipped": 0,
    }


@pytest.mark.slow
def test_a_failed_capture_does_not_start_it(world, monkeypatch):
    started = world.tmp / "started"
    load_capture(monkeypatch, world, started, detached=True)
    monkeypatch.setenv("FAKE_MODE", "exit1")
    capture_auto.auto_run("session-end", world.transcript, world.project, str(world.fake))
    time.sleep(1)
    assert not started.exists() and status(world)["state"] == "failed"


def test_a_pass_that_cannot_start_leaves_the_capture_result_alone(world, monkeypatch):
    load_capture(monkeypatch, world, world.tmp / "started", detached=True)
    monkeypatch.setattr(capture_auto, "CORROBORATE", [str(world.tmp / "does-not-exist")])
    capture_auto.auto_run("session-end", world.transcript, world.project, str(world.fake))
    assert (
        status(world)["state"] == "ok"
        and log_lines(world)[-1]["failed"] is None
        and offset_of(world) == LINES
    )


@pytest.mark.inprocess_only
def test_the_pass_starts_after_the_lock_is_released(world, monkeypatch):
    started = world.tmp / "started"
    load_capture(monkeypatch, world, started)
    held = []
    monkeypatch.setattr(
        capture_auto, "start_corroboration", lambda claude: held.append(au_lock_free(world))
    )
    capture_auto.auto_run("session-end", world.transcript, world.project, str(world.fake))
    assert held == [True]


def au_lock_free(world):
    fd = jobs.take_run_lock(world.cdir)
    if fd is None:
        return False
    os.close(fd)
    return True


@pytest.mark.parametrize("trigger", ["pre-compact", "session-end"])
def test_the_older_triggers_keep_their_lock_wait(world, monkeypatch, trigger):
    load_capture(monkeypatch, world, world.tmp / "started")
    monkeypatch.delenv("MEM_CAPTURE_LOCK_WAIT", raising=False)
    asked = []
    real = capture_auto.seconds_env
    monkeypatch.setattr(
        capture_auto,
        "seconds_env",
        lambda name, default: (asked.append((name, default)), real(name, default))[1],
    )
    capture_auto.auto_run(trigger, world.transcript, world.project, str(world.fake))
    assert (
        "MEM_CAPTURE_LOCK_WAIT",
        capture_state.LOCK_WAIT_SECONDS,
    ) in asked and capture_state.LOCK_WAIT_SECONDS == DEFAULT_LOCK_WAIT
