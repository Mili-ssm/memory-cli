"""The automatic curation run: `bin/mem-auto`, its launch from the SessionEnd hook and the failure line."""

import importlib
import json
import os
import stat
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import pytest
from memory_cli import mem
from memory_cli.commands import hooks
from memory_cli.core import auto_state, jobs
from memory_cli.entry import auto as auto_entry
from memory_cli.synthesize import pipeline as sp
from support.launch import dispatch_mem, mem_run, run_entry, unique_run_folders
from support.markers import needs_uv
from support.paths import PLUGIN

PRIVATE_MODE = 0o700
RETRY_CALLS = 2  # the failed run's integration, then the retry
RETURN_LIMIT = 5  # seconds a hook may take to return: the run must be detached
AUTO = [sys.executable, str(PLUGIN / "engine" / "run.py"), "--bin", "mem-auto"]
SESSION_END = PLUGIN / "hooks" / "session-end.sh"


FAKE = """#!/bin/sh
echo call >> "$FAKE_CALLS"
if [ -n "$FAKE_FAIL" ]; then
  echo '{"type":"result","is_error":true,"result":"boom","total_cost_usd":0.02}'
else
  echo '{"type":"result","is_error":false,"result":"applied 0, left 0","total_cost_usd":0.05}'
fi
"""


@pytest.fixture(autouse=True)
def _unique_run_folders(monkeypatch):
    unique_run_folders(monkeypatch)


@pytest.fixture
def world(tmp_path, hub_root):
    """A temporary store with a few global memories, a fake claude, and the environment a hook would give."""
    store = tmp_path / "store"
    done = mem_run(
        "init",
        str(store),
        env={
            **os.environ,
            "XDG_CONFIG_HOME": str(tmp_path / "mem-config"),
            "XDG_DATA_HOME": str(tmp_path / "mem-share"),
            "MEM_DATA": str(tmp_path / "mem-data"),
        },
    )
    assert done.returncode == 0, done.stderr
    (store / "memories").mkdir(exist_ok=True)
    fake = tmp_path / "fake-claude"
    fake.write_text(FAKE)
    fake.chmod(0o755)
    home = tmp_path / "home"
    home.mkdir()
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(home),
        "MEM_DATA": os.environ["MEM_DATA"],
        "XDG_CONFIG_HOME": os.environ["XDG_CONFIG_HOME"],
        "XDG_DATA_HOME": os.environ["XDG_DATA_HOME"],
        "MEM_PROJECT": os.environ["MEM_PROJECT"],
        "FAKE_CALLS": str(tmp_path / "calls"),
        "CLAUDE_PLUGIN_OPTION_AUTO_CURATION": "true",
    }

    w = SimpleNamespace()
    w.store, w.fake, w.env, w.calls, w.tmp = store, fake, env, tmp_path / "calls", tmp_path
    w.data = Path(env["MEM_DATA"])
    w.state = auto_state.auto_dir(w.data, store)
    return w


def memories(w, n):
    for i in range(n):
        (w.store / "memories" / f"m{i}.md").write_text(
            f"---\nkind: lesson\nclaim: claim number {i} about topic {i}\ncreated: '2026-11-01'\nobserved: 1\n"
            "status: active\n---\n",
            encoding="utf-8",
        )


def auto(w, *args, **env):
    """`mem-auto *args` in process, as the shipped command (the split phase on), with `w.env` as its environment;
    its `bin/mem` calls run in process, the fake `claude` is spawned."""
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(auto_entry, "SPLIT_ENABLED", True)
        patch.setattr(subprocess, "run", dispatch_mem(subprocess.run))
        return run_entry(auto_entry.main, list(args), env={**w.env, **env})


def auto_process(w, *args, **env):
    return subprocess.run(
        [*AUTO, *args], env={**w.env, **env}, capture_output=True, text=True, check=False
    )


def run(w, threshold="3", **env):
    return auto(
        w, "run", "--store", str(w.store), "--claude", str(w.fake), "--threshold", threshold, **env
    )


def calls(w):
    return len(w.calls.read_text().split()) if w.calls.exists() else 0


def status(w):
    return json.loads((w.state / "status.json").read_text())


def session_text(w):
    os.environ["MEM_DATA"] = str(w.data)
    return hooks.session_index(
        w.store,
        None,
        None,
        __import__("datetime").date.today(),
        notice=auto_state.failure_line(w.data, w.store, time.time()),
    )


def test_the_option_off_or_not_exactly_true_starts_nothing(world):
    memories(world, 5)
    for value in (None, "false", "True", "1", ""):
        env = {k: v for k, v in world.env.items() if k != "CLAUDE_PLUGIN_OPTION_AUTO_CURATION"}
        if value is not None:
            env["CLAUDE_PLUGIN_OPTION_AUTO_CURATION"] = value
        done = run_entry(
            auto_entry.main,
            ["run", "--store", str(world.store), "--claude", str(world.fake), "--threshold", "1"],
            env=env,
        )
        assert done.returncode == 0 and not done.stdout and not done.stderr
    assert calls(world) == 0 and not (world.state / "status.json").exists()


@pytest.mark.slow
@needs_uv
def test_a_run_works_as_a_process_calling_the_real_mem(world):
    memories(world, 3)
    r = auto_process(
        world, "run", "--store", str(world.store), "--claude", str(world.fake), "--threshold", "3"
    )
    assert r.returncode == 0 and not r.stdout and calls(world) == 1
    assert status(world)["state"] == "ok"
    out = auto_process(world, "due", "--store", str(world.store), "--threshold", "3").stdout
    assert "records since the last run or pass: 0" in out


@pytest.mark.slow
@needs_uv
def test_status_and_ack_work_as_a_process(world):
    memories(world, 3)
    store = str(world.store)
    ran = auto_process(
        world, "run", "--store", store, "--claude", str(world.fake), "--threshold", "3",
        FAKE_FAIL="1",
    )  # fmt: skip
    assert ran.returncode == 0 and status(world)["state"] == "failed"
    shown = auto_process(world, "status", "--store", store)
    assert shown.returncode == 0 and shown.stdout.count("unacknowledged failure: yes") == 1
    acked = auto_process(world, "ack", "--store", store)
    assert acked.returncode == 0 and "acknowledged: the failure line is cleared" in acked.stdout
    assert "unacknowledged failure: no" in auto_process(world, "status", "--store", store).stdout


@pytest.mark.slow
@needs_uv
def test_the_self_check_passes_as_a_process(world):
    done = auto_process(world, "--self-check")
    assert done.returncode == 0 and "self-check passed" in done.stdout


def test_under_the_threshold_nothing_runs_and_due_says_why(world):
    memories(world, 2)
    r = run(world)
    assert r.returncode == 0 and not r.stdout and calls(world) == 0
    out = auto(world, "due", "--store", str(world.store), "--threshold", "3").stdout
    assert (
        "records since the last run or pass: 2" in out
        and "threshold: 3" in out
        and "would not start" in out
    )


def test_at_the_threshold_one_run_records_status_and_cost_then_the_count_restarts(world):
    memories(world, 3)
    assert (
        "would start" in auto(world, "due", "--store", str(world.store), "--threshold", "3").stdout
    )
    r = run(world)
    assert r.returncode == 0 and not r.stdout and calls(world) == 1
    s = status(world)
    assert s["state"] == "ok" and s["cost"] == pytest.approx(0.05) and Path(s["log"]).is_file()
    out = auto(world, "due", "--store", str(world.store), "--threshold", "3").stdout
    assert "records since the last run or pass: 0" in out
    run(world)
    assert calls(world) == 1  # right after a run the count is 0
    text = auto(world, "status", "--store", str(world.store)).stdout
    assert "state ok" in text and "0.050 USD" in text


def test_a_run_that_holds_the_lock_makes_a_second_one_exit_silently(world):
    memories(world, 5)
    fd = jobs.take_run_lock(world.state)
    assert fd is not None
    try:
        r = run(world)
        assert r.returncode == 0 and not r.stdout and not r.stderr and calls(world) == 0
        assert not (world.state / "status.json").exists()
        assert (
            "a run holds the lock"
            in auto(world, "due", "--store", str(world.store), "--threshold", "1").stdout
        )
    finally:
        os.close(fd)


def test_a_failing_run_shows_one_line_in_the_session_text_until_ack(world):
    memories(world, 3)
    before = session_text(world)
    run(world, FAKE_FAIL="1")
    s = status(world)
    assert s["state"] == "failed" and "curator session failed" in s["reason"]
    shown = session_text(world)
    line = shown.splitlines()[len(before.splitlines())]
    assert line.startswith("Automatic curation failed on ") and "curator session failed" in line
    assert f"log: {s['log']} (mem-auto ack clears this)." in line
    assert (
        auto(world, "status", "--store", str(world.store)).stdout.count(
            "unacknowledged failure: yes"
        )
        == 1
    )
    assert auto(world, "ack", "--store", str(world.store)).returncode == 0
    assert session_text(world) == before  # byte-equal to the text with no failure


def test_a_success_after_a_failure_keeps_the_failure_until_ack(world):
    memories(world, 3)
    run(world, FAKE_FAIL="1")
    memories(world, 3)
    for p in (world.store / "memories").glob("*.md"):
        os.utime(p, (time.time() + 5, time.time() + 5))
    run(world)
    assert status(world)["state"] == "ok", status(world)["reason"]
    assert "Automatic curation failed" in session_text(world)


def test_a_running_status_two_hours_old_counts_as_failed_and_a_recent_one_does_not(world):
    jobs.private_dir(world.state)
    status_file = world.state / "status.json"
    base = session_text(world)
    jobs.write_json(
        status_file, {"state": "running", "started": time.time() - 600, "log": "/x/log.txt"}
    )
    assert session_text(world) == base
    jobs.write_json(
        status_file, {"state": "running", "started": time.time() - 7200, "log": "/x/log.txt"}
    )
    assert "Automatic curation failed on" in session_text(
        world
    ) and "did not finish" in session_text(world)
    assert "failed" in auto(world, "status", "--store", str(world.store)).stdout
    auto(world, "ack", "--store", str(world.store))
    assert session_text(world) == base


def test_the_subagent_start_text_has_no_failure_line(world):
    jobs.private_dir(world.state)
    jobs.write_json(
        world.state / "status.json", {"failure": {"at": time.time(), "reason": "x", "log": "/l"}}
    )
    os.environ["MEM_DATA"] = str(world.data)
    assert "Automatic curation" not in hooks.signal_text([], [])


def test_state_folders_are_private(world):
    memories(world, 3)
    run(world)
    runs = list((world.state / "runs").iterdir())
    assert len(runs) == 1
    for folder in (world.state, world.state / "runs", runs[0]):
        assert stat.S_IMODE(folder.stat().st_mode) == PRIVATE_MODE, folder


def test_old_run_folders_are_pruned(world):
    memories(world, 3)
    old = world.state / "runs" / "19990101-000000"
    jobs.private_dir(old)
    past = time.time() - 31 * 86400
    os.utime(old, (past, past))
    run(world)
    assert not old.exists() and len(list((world.state / "runs").iterdir())) == 1


def test_a_run_over_its_budget_is_a_failure(world):
    memories(world, 3)
    auto(
        world,
        "run",
        "--store",
        str(world.store),
        "--claude",
        str(world.fake),
        "--threshold",
        "3",
        "--budget",
        "0.01",
    )
    s = status(world)
    assert s["state"] == "failed" and "over the budget" in s["reason"]


def test_curate_new_since_counts_memories_and_notes_and_honours_the_last_pass(
    world, monkeypatch, capsys
):
    for k, v in world.env.items():
        monkeypatch.setenv(k, v)
    monkeypatch.delenv("MEM_PROJECT", raising=False)
    monkeypatch.setenv("MEM_PROJECT", str(world.tmp / "p"))
    memories(world, 4)
    assert mem.main(["--root", str(world.store), "curate", "--new-since", "0"]) == 0
    assert capsys.readouterr().out.strip() == "4"
    assert (
        mem.main(["--root", str(world.store), "curate", "--new-since", str(time.time() + 10)]) == 0
    )
    assert capsys.readouterr().out.strip() == "0"
    assert (
        mem.main(["--root", str(world.store), "curate", "--done"]) == 0
    )  # a pass today: its day is passed
    capsys.readouterr()
    assert mem.main(["--root", str(world.store), "curate", "--new-since", "0"]) == 0
    assert capsys.readouterr().out.strip() == "0"


# ---- the SessionEnd hook launches it ----


def hook(w, **env):
    e = {
        **w.env,
        "CLAUDE_PLUGIN_OPTION_STORE": str(w.store),
        "CLAUDE_CODE_EXECPATH": str(w.fake),
        "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_THRESHOLD": "3",
        **env,
    }
    return subprocess.run(
        [str(SESSION_END)],
        input="{}",
        env=e,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )


def wait_status(w, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if (w.state / "status.json").exists() and status(w).get("state") in {"ok", "failed"}:
            return True
        time.sleep(0.2)
    return False


@pytest.mark.slow
@needs_uv
def test_session_end_hook_starts_the_run_detached_only_when_the_option_is_true(world):
    memories(world, 3)
    for value in ("false", ""):
        r = hook(world, CLAUDE_PLUGIN_OPTION_AUTO_CURATION=value)
        assert r.returncode == 0 and not r.stdout and not r.stderr
    time.sleep(1.5)
    assert calls(world) == 0 and not (world.state / "status.json").exists()
    started = time.time()
    r = hook(world)
    assert (
        r.returncode == 0 and not r.stdout and time.time() - started < RETURN_LIMIT
    )  # it returns: the run is detached
    assert wait_status(world) and status(world)["state"] == "ok" and calls(world) == 1


@pytest.mark.slow
@needs_uv
def test_session_end_hook_below_the_threshold_starts_no_model(world):
    memories(world, 1)
    hook(world)
    time.sleep(2)
    assert calls(world) == 0


def _session_end_done(w):
    path = w.data / "hooks" / "log.jsonl"
    if not path.exists():
        return []
    recs = [json.loads(x) for x in path.read_text().splitlines() if x.strip()]
    return [r for r in recs if r.get("hook") == "session-end" and r.get("phase") == "done"]


@pytest.mark.slow
@needs_uv
def test_session_end_commit_skips_while_a_run_holds_the_lock(world):
    env = {**world.env, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    init = subprocess.run(
        [str(PLUGIN / "bin" / "mem"), "history", "init"],
        env={**env, "MEM_STORE": str(world.store)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert init.returncode == 0, init.stderr
    (world.store / "scratch-x.txt").write_text(
        "x\n"
    )  # a valid change: an invalid note would be held back
    held = jobs.take_run_lock(world.state)
    assert held is not None
    try:
        hook(
            world,
            CLAUDE_PLUGIN_OPTION_AUTO_CURATION="false",
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_CONFIG_SYSTEM=os.devnull,
        )
        # the commit is detached: keep the lock until its run has logged that it looked and did not commit
        end = time.time() + 10
        while time.time() < end and not _session_end_done(world):
            time.sleep(0.1)
        done = _session_end_done(world)
        assert done and done[-1]["committed"] is False
    finally:
        os.close(held)
    log = subprocess.run(
        ["git", "-C", str(world.store), "log", "--format=%s"],
        capture_output=True,
        text=True,
        check=False,
    ).stdout
    assert "session end" not in log
    hook(
        world,
        CLAUDE_PLUGIN_OPTION_AUTO_CURATION="false",
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_CONFIG_SYSTEM=os.devnull,
    )
    deadline = time.time() + 5
    while time.time() < deadline and "session end" not in log:
        time.sleep(0.1)
        log = subprocess.run(
            ["git", "-C", str(world.store), "log", "--format=%s"],
            capture_output=True,
            text=True,
            check=False,
        ).stdout
    assert "session end" in log


# ---- unknown and partial spend, per-step caps ----

NO_RESULT = '#!/bin/sh\necho call >> "$FAKE_CALLS"\necho "$@" > "$FAKE_CALLS.args"\n'


def test_a_session_without_a_result_event_ends_the_run_failed_with_no_more_sessions(world):
    memories(world, 3)
    world.fake.write_text(NO_RESULT)
    run(world)
    s = status(world)
    assert s["state"] == "failed" and s["reason"] == "a session ended without a cost report"
    assert calls(world) == 1


def test_every_session_gets_the_run_budget_as_its_cap(world):
    memories(world, 3)
    world.fake.write_text(FAKE + 'echo "$@" > "$FAKE_CALLS.args"\n')
    auto(
        world,
        "run",
        "--store",
        str(world.store),
        "--claude",
        str(world.fake),
        "--threshold",
        "3",
        "--budget",
        "0.7",
    )
    args = Path(str(world.calls) + ".args").read_text(encoding="utf-8").split()
    assert args[args.index("--max-budget-usd") + 1] == "0.7000"


def _loop(monkeypatch, tmp_path, results, left):
    sessions, ran = [], []

    def fake_session(*a, **k):
        ran.append(k.get("max_budget"))
        return {
            "writes": 0,
            "write_errors": 0,
            "denied": 0,
            "tool_errors": 0,
            "model_usage": {},
            "cost": 0.0,
            "wall": 0.0,
            "error": False,
            "answer": "",
            "has_result": True,
            **results.pop(0),
        }

    monkeypatch.setattr(sp, "run_session", fake_session)
    work = tmp_path / "w"
    work.mkdir()
    done = sp.lean_loop(
        "claude",
        {},
        tmp_path,
        tmp_path / "s",
        work,
        settings=tmp_path / "set",
        topic="t",
        sessions=sessions,
        left=left,
    )
    return done, sessions, ran


def test_the_loop_stops_when_a_session_has_no_cost_report(monkeypatch, tmp_path):
    done, sessions, ran = _loop(monkeypatch, tmp_path, [{"has_result": False}], lambda: 1.0)
    assert (
        done["why"] == "a session ended without a cost report"
        and len(sessions) == 1
        and ran == [1.0]
    )


def test_the_loop_starts_no_step_without_budget_left(monkeypatch, tmp_path):
    done, sessions, ran = _loop(monkeypatch, tmp_path, [], lambda: 0.0)
    assert done["why"] == "budget spent" and sessions == [] and ran == []


def _auto_module():
    return importlib.import_module("memory_cli.entry.auto")


@pytest.fixture(autouse=True)
def _split_off(monkeypatch):
    """The split phase is on in the shipped module; the tests that call `cmd_run` or the phases directly run without
    it. `auto()` (the shipped command) turns it back on."""
    monkeypatch.setattr(_auto_module(), "SPLIT_ENABLED", False)


def test_a_failing_count_ends_in_a_failed_status_and_keeps_the_count_window(world, monkeypatch):
    mod = _auto_module()
    monkeypatch.setenv("MEM_DATA", str(world.data))
    monkeypatch.setenv("XDG_DATA_HOME", world.env["XDG_DATA_HOME"])
    monkeypatch.setenv(mod.OPTION, "true")
    monkeypatch.setattr(
        mod, "count_new", lambda *a: (_ for _ in ()).throw(RuntimeError("count broke"))
    )
    assert mod.cmd_run(world.store, str(world.fake), None, 1) == 0
    s = status(world)
    assert "count broke" in s["failure"]["reason"] and "started" not in s
    assert "Automatic curation failed" in session_text(world)
    assert not auto_state.run_lock_held(world.data, world.store)


def test_an_exception_after_a_session_still_records_what_was_spent(world, monkeypatch):
    mod = _auto_module()
    monkeypatch.setenv("MEM_DATA", str(world.data))
    monkeypatch.setenv("XDG_DATA_HOME", world.env["XDG_DATA_HOME"])
    monkeypatch.setenv(mod.OPTION, "true")
    monkeypatch.setenv("FAKE_CALLS", str(world.calls))
    monkeypatch.setattr(subprocess, "run", dispatch_mem(subprocess.run))
    memories(world, 3)
    monkeypatch.setattr(
        mod, "topics_due", lambda *a: (_ for _ in ()).throw(RuntimeError("notes broke"))
    )
    mod.cmd_run(world.store, str(world.fake), None, 3)
    s = status(world)
    assert (
        s["state"] == "failed" and "notes broke" in s["reason"] and s["cost"] == pytest.approx(0.05)
    )


# ---- the integration phase and its retry marker ----


def _inproc(world, monkeypatch, outcomes):
    """`mem-auto` in this process with `integrate.run_locked` replaced: the calls it gets, in order."""
    mod = _auto_module()
    monkeypatch.setenv("MEM_DATA", str(world.data))
    monkeypatch.setenv("XDG_DATA_HOME", world.env["XDG_DATA_HOME"])
    monkeypatch.setenv(mod.OPTION, "true")
    monkeypatch.setenv("FAKE_CALLS", str(world.calls))
    monkeypatch.setattr(
        subprocess, "run", dispatch_mem(subprocess.run)
    )  # its `bin/mem` calls run in process
    seen: list[tuple[float, bool]] = []

    def fake(store, claude, budget, *, stop_on_failure=False):
        seen.append((budget, stop_on_failure))
        return outcomes.pop(0)

    monkeypatch.setattr(mod.integrate, "run_locked", fake)
    return mod, seen


def _job(cost=0.1, failures=(), groups=()):
    record = SimpleNamespace(
        run_id="rid-1", cost=cost, failures=list(failures), groups=list(groups)
    )
    return SimpleNamespace(record=record, spend_halted=False, unresolved=False)


def _group(group_id="g1"):
    return SimpleNamespace(group_id=group_id, handles=["s:alpha", "n-new"], kind="integrate")


def _log(world):
    return Path(status(world)["log"]).read_text(encoding="utf-8")


def test_integration_runs_after_the_curator_with_the_remaining_budget(world, monkeypatch):
    memories(world, 3)
    mod, seen = _inproc(world, monkeypatch, [_job(0.1, groups=[_group()])])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert seen == [(pytest.approx(0.95), True)]
    s = status(world)
    assert s["state"] == "ok" and s["cost"] == pytest.approx(0.15) and s["retry"] == []
    assert "mem-integrate --undo rid-1" in _log(world) and "group g1" in _log(world)


def test_a_failed_integration_sets_retry_and_its_failure_shows_until_ack(world, monkeypatch):
    memories(world, 3)
    before = session_text(world)
    mod, _ = _inproc(world, monkeypatch, [_job(0.02, failures=["place session failed"])])
    mod.cmd_run(world.store, str(world.fake), None, 3)
    s = status(world)
    assert s["state"] == "failed" and "integrate: place session failed" in s["reason"]
    assert s["retry"] == ["integrate"]
    assert "integrate: place session failed" in session_text(world)
    assert "retry: integrate" in auto(world, "status", "--store", str(world.store)).stdout
    assert auto(world, "ack", "--store", str(world.store)).returncode == 0
    assert session_text(world) == before
    assert status(world)["retry"] == ["integrate"]  # the marker is not a failure line: ack keeps it


def test_a_retry_below_the_threshold_runs_only_integration_and_keeps_the_count_window(
    world, monkeypatch
):
    memories(world, 3)
    mod, seen = _inproc(
        world, monkeypatch, [_job(0.0, failures=["boom"]), _job(0.03, groups=[_group()])]
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert calls(world) == 1 and status(world)["retry"] == ["integrate"]
    for p in (world.store / "memories").glob("m0.md"):
        os.utime(p, (time.time() + 5, time.time() + 5))  # one new record: under the threshold
    counted = mod.count_new(mod.State(world.store), mod.synth_run.session_env(world.store))
    assert counted == 1
    due = auto(world, "due", "--store", str(world.store), "--threshold", "3").stdout
    assert "would start" in due and "retry: integrate" in due
    window = status(world).get("window")
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert calls(world) == 1  # the curator fake was not invoked again
    assert len(seen) == RETRY_CALLS and seen[1][0] == pytest.approx(1.0)
    s = status(world)
    assert s["state"] == "ok" and s["retry"] == [] and s["cost"] == pytest.approx(0.03)
    assert s.get("window") == window and window
    assert mod.count_new(mod.State(world.store), mod.synth_run.session_env(world.store)) == 1


def test_no_retry_marker_and_under_the_threshold_starts_nothing(world, monkeypatch):
    memories(world, 3)
    mod, seen = _inproc(world, monkeypatch, [])
    mod.cmd_run(world.store, str(world.fake), None, 1000)
    assert seen == [] and calls(world) == 0 and not (world.state / "status.json").exists()


def test_a_retry_with_the_option_off_starts_nothing(world, monkeypatch):
    mod, seen = _inproc(world, monkeypatch, [])
    jobs.private_dir(world.state)
    jobs.write_json(world.state / "status.json", {"state": "ok", "retry": ["integrate"]})
    monkeypatch.setenv(mod.OPTION, "false")
    mod.cmd_run(world.store, str(world.fake), None, 1000)
    assert seen == [] and calls(world) == 0


def test_unknown_spend_in_synthesis_prevents_integration(world, monkeypatch):
    memories(world, 3)
    mod, seen = _inproc(world, monkeypatch, [])
    monkeypatch.setattr(mod, "topics_due", lambda *a: ["t"])

    def synth(*a, rows_out, **k):
        rows_out.append({"topic": "t", "cost": 0.0, "status": f"failed: {mod.sp.NO_COST}"})

    monkeypatch.setattr(mod.synth_topics, "run", synth)
    mod.cmd_run(world.store, str(world.fake), None, 3)
    s = status(world)
    assert seen == [] and s["state"] == "failed" and mod.sp.NO_COST in s["reason"]
    assert s["retry"] == ["integrate"]  # not started because the run stopped: stays eligible


def test_unknown_curator_spend_stops_the_run_before_integration(world, monkeypatch):
    memories(world, 3)
    mod, seen = _inproc(world, monkeypatch, [])
    real = mod.sp.run_session

    def unknown(*a, **k):
        return {**real(*a, **k), "cost_known": False, "cost": 0.0}

    monkeypatch.setattr(mod.sp, "run_session", unknown)
    mod.cmd_run(world.store, str(world.fake), None, 3)
    s = status(world)
    assert seen == [] and s["state"] == "failed" and mod.sp.NO_COST in s["reason"]
    assert s["retry"] == ["integrate"]


def test_a_failed_retry_only_run_is_held_until_the_next_full_run(world, monkeypatch):
    memories(world, 3)
    mod, seen = _inproc(
        world,
        monkeypatch,
        [_job(0.0, failures=["boom"]), _job(0.0, failures=["boom"]), _job(0.03)],
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)  # full run: integration fails
    assert status(world)["retry"] == ["integrate"] and not status(world)["retry_held"]
    mod.cmd_run(world.store, str(world.fake), "1.0", 1000)  # retry-only run fails too
    s = status(world)
    assert len(seen) == RETRY_CALLS and s["retry_held"] is True and s["retry"] == ["integrate"]
    mod.cmd_run(world.store, str(world.fake), "1.0", 1000)  # held: nothing runs
    assert len(seen) == RETRY_CALLS
    out = auto(world, "status", "--store", str(world.store)).stdout
    assert "held until the next full run" in out
    due = auto(world, "due", "--store", str(world.store), "--threshold", "1000").stdout
    assert "would not start" in due and "held" in due
    for p in (world.store / "memories").glob("m*.md"):
        os.utime(p, (time.time() + 5, time.time() + 5))
    mod.cmd_run(
        world.store, str(world.fake), "1.0", 3
    )  # a full run runs the marked phase and clears the hold
    s = status(world)
    assert len(seen) == RETRY_CALLS + 1 and s["retry"] == [] and s["retry_held"] is False


def test_budget_spent_before_integration_sets_retry_without_an_integrate_failure(
    world, monkeypatch
):
    memories(world, 3)
    mod, seen = _inproc(world, monkeypatch, [])
    mod.cmd_run(world.store, str(world.fake), "0.05", 3)  # the curator spends all of it
    s = status(world)
    assert seen == [] and s["state"] == "ok" and s["retry"] == ["integrate"]
    assert "integrate" not in s["reason"]


def test_an_unresolved_integration_is_a_failure_and_keeps_the_retry(world, monkeypatch):
    memories(world, 3)
    job = _job(0.0, failures=["an intent could not be settled"])
    job.unresolved = True
    mod, _ = _inproc(world, monkeypatch, [job])
    mod.cmd_run(world.store, str(world.fake), None, 3)
    s = status(world)
    assert s["state"] == "failed" and s["retry"] == ["integrate"]


# ---- the split phase ----


def _split_result(cost=0.1, failures=(), group=None, cost_known=True):
    undo = f"mem synthesis split --undo {group}" if group else None
    return SimpleNamespace(
        cost=cost, failures=list(failures), group=group, undo=undo, cost_known=cost_known
    )


def _with_split(world, monkeypatch, integrations, splits, *, enabled=True):
    """`_inproc` plus `split_auto.run_locked` replaced: its budgets, in order."""
    mod, seen = _inproc(world, monkeypatch, integrations)
    monkeypatch.setattr(mod, "SPLIT_ENABLED", enabled)
    budgets: list[float] = []

    def fake(store, claude, budget):
        budgets.append(budget)
        return splits.pop(0)

    monkeypatch.setattr(mod.split_auto, "run_locked", fake)
    return mod, seen, budgets


def test_split_runs_after_integration_with_the_remaining_budget(world, monkeypatch):
    memories(world, 3)
    g = "a" * 32
    mod, _, budgets = _with_split(world, monkeypatch, [_job(0.1)], [_split_result(0.2, group=g)])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert budgets == [pytest.approx(0.85)]
    s = status(world)
    assert s["state"] == "ok" and s["cost"] == pytest.approx(0.35) and s["retry"] == []
    assert f"mem synthesis split --undo {g}" in _log(world)


def test_split_is_skipped_while_disabled(world, monkeypatch):
    memories(world, 3)
    mod, _, budgets = _with_split(world, monkeypatch, [_job(0.1)], [], enabled=False)
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert budgets == [] and status(world)["retry"] == []
    assert "split" not in _log(world)


def test_split_is_skipped_after_an_integration_stop_and_stays_marked(world, monkeypatch):
    memories(world, 3)
    mod, _, budgets = _with_split(world, monkeypatch, [_job(0.0, failures=["boom"])], [])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert budgets == [] and s["retry"] == ["integrate", "split"]


def test_a_failed_split_sets_retry_and_shows_in_the_session_text(world, monkeypatch):
    memories(world, 3)
    mod, _, _ = _with_split(
        world, monkeypatch, [_job(0.0)], [_split_result(0.02, failures=["editor session failed"])]
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert s["state"] == "failed" and "split: editor session failed" in s["reason"]
    assert s["retry"] == ["split"]
    assert "split: editor session failed" in session_text(world)


def test_a_clean_split_without_a_group_clears_the_retry(world, monkeypatch):
    """No candidate, ambiguous only or a checker abstention: a decision, not retried every session."""
    memories(world, 3)
    mod, _, _ = _with_split(
        world,
        monkeypatch,
        [_job(0.0), _job(0.0)],
        [_split_result(0.0, failures=["x"]), _split_result(0.03)],
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert status(world)["retry"] == ["split"]
    mod.cmd_run(world.store, str(world.fake), "1.0", 1000)  # retry-only run
    s = status(world)
    assert s["state"] == "ok" and s["retry"] == []


def test_a_retry_only_run_with_split_marked_runs_only_split(world, monkeypatch):
    memories(world, 3)
    mod, seen, budgets = _with_split(
        world,
        monkeypatch,
        [_job(0.0)],
        [_split_result(0.0, failures=["boom"]), _split_result(0.04)],
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    assert len(seen) == 1 and calls(world) == 1 and len(budgets) == 1
    mod.cmd_run(world.store, str(world.fake), "1.0", 1000)
    assert len(seen) == 1 and calls(world) == 1  # no curator, no integration
    assert budgets == [pytest.approx(0.95), pytest.approx(1.0)]
    s = status(world)
    assert s["state"] == "ok" and s["retry"] == [] and s["cost"] == pytest.approx(0.04)


def test_split_without_budget_left_is_marked_not_failed_and_spend_stays_in_budget(
    world, monkeypatch
):
    memories(world, 3)
    mod, _, budgets = _with_split(world, monkeypatch, [_job(0.0)], [], enabled=True)
    mod.cmd_run(world.store, str(world.fake), "0.05", 3)  # the curator spends all of it
    s = status(world)
    assert budgets == [] and s["state"] == "ok" and s["retry"] == ["integrate", "split"]
    assert s["cost"] <= 0.05 + 1e-9


def test_split_spend_over_the_run_budget_is_reported_and_marked(world, monkeypatch):
    memories(world, 3)
    mod, _, _ = _with_split(
        world, monkeypatch, [_job(0.1)], [_split_result(0.9, failures=["budget spent"])]
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert s["state"] == "failed" and s["cost"] > 1.0  # over budget is reported, never silent
    assert "over the budget" in s["reason"] and s["retry"] == ["split"]


def test_unknown_split_spend_stops_the_run_and_marks_retry(world, monkeypatch):
    memories(world, 3)
    mod, _, _ = _with_split(
        world,
        monkeypatch,
        [_job(0.0)],
        [_split_result(0.0, failures=[mod_no_cost()], cost_known=False)],
    )
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert s["state"] == "failed" and s["retry"] == ["split"]


def test_split_spend_over_its_budget_without_failures_stops_and_keeps_the_mark(world, monkeypatch):
    memories(world, 3)
    mod, _, _ = _with_split(world, monkeypatch, [_job(0.1)], [_split_result(0.95)])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert s["retry"] == ["split"] and s["state"] == "failed" and "over the budget" in s["reason"]


def test_integrate_spend_over_its_budget_stops_the_run_and_keeps_the_mark(world, monkeypatch):
    memories(world, 3)
    mod, _, budgets = _with_split(world, monkeypatch, [_job(2.0)], [])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert budgets == [] and "integrate" in s["retry"]


def test_split_spending_its_whole_budget_stays_within_the_run_budget(world, monkeypatch):
    memories(world, 3)
    mod, _, budgets = _with_split(world, monkeypatch, [_job(0.1)], [_split_result(0.85)])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert budgets == [pytest.approx(0.85)]
    assert s["state"] == "ok" and s["cost"] <= 1.0 + 1e-9 and s["retry"] == []


def test_a_split_abstention_clears_the_retry_without_a_failure(world, monkeypatch):
    memories(world, 3)
    declined = SimpleNamespace(**{**_split_result(0.03).__dict__, "declined": True})
    mod, _, _ = _with_split(world, monkeypatch, [_job(0.0)], [declined])
    mod.cmd_run(world.store, str(world.fake), "1.0", 3)
    s = status(world)
    assert s["state"] == "ok" and s["retry"] == [] and "split:" not in session_text(world)


def mod_no_cost():
    return sp.NO_COST
