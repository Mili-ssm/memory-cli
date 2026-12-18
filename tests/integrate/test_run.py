"""`mem-integrate run`: two read-only sessions per synthesis (place, check) and one `mem synthesis integrate` call,
run with a fake `claude` that answers from a queue."""

from __future__ import annotations

import json
import subprocess

import pytest
from integrate_world import (  # ruff: ignore[unused-import]  (a fixture)
    flag_values,
    store_with_part,
    world,
)
from memory_cli.core import auto_state, jobs, mem_child
from memory_cli.entry import integrate as entry
from memory_cli.integrate import state as run_state

pytestmark = pytest.mark.slow

USAGE_ERROR = 2


@pytest.mark.parametrize("bad", ["abc", "0", "-1", "nan", "inf", ""])
def test_budget_that_is_not_a_positive_number_is_a_usage_error(world, bad, capsys):
    capsys.readouterr()
    with pytest.raises(SystemExit) as stop:
        world.run("--budget", bad)
    assert stop.value.code == USAGE_ERROR
    assert f"--budget: {bad!r}" in capsys.readouterr().err
    assert world.sessions == [] and world.commits() == []


def _failing_apply(monkeypatch) -> None:
    real = entry.mem_child.mem

    def mem_wrapper(store, env, *args, **kw):
        if args[:2] == ("synthesis", "integrate") and args[2] != "--candidates":
            return subprocess.CompletedProcess(args, 2, "", "boom")
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", mem_wrapper)


def test_failed_apply_marks_no_note_done(world, monkeypatch):
    _failing_apply(monkeypatch)
    row = world.row("n-new")
    world.answers(row, row)
    _, out = world.run()
    assert "failed: mem synthesis integrate failed" in out
    assert run_state.read_done(world.folder) == {}
    assert world.record().groups == [] and not world.attached("n-new")


def test_unexpected_exception_ends_with_failure_line_and_after_commit(world, monkeypatch):
    def boom(job):
        raise RuntimeError("unexpected")

    monkeypatch.setattr(entry, "candidates", boom)
    code, out = world.run()
    assert code == 0 and "failed: RuntimeError: unexpected" in out
    assert "history commit (mem-integrate: after)" in world.mem_log


def test_failing_before_commit_still_commits_after_and_releases_lock(world, monkeypatch):
    real = mem_child.history_commit
    messages: list[str] = []

    def commit(store, env, message, log):
        messages.append(message)
        if message.endswith("before"):
            raise OSError("no git")
        real(store, env, message, log)

    monkeypatch.setattr(mem_child, "history_commit", commit)
    code, out = world.run()
    assert code == 0 and "failed: OSError: no git" in out
    assert messages == ["mem-integrate: before", "mem-integrate: after"]
    lock = auto_state.auto_dir(jobs.state_dir(), world.store.root)
    assert not jobs.lock_held(lock)


@pytest.mark.parametrize("phase", ["place", "check"])
def test_oversized_input_refuses_phase_and_preserves_retry(world, monkeypatch, phase):
    original = getattr(entry, f"{phase}_input")

    def oversized(*args):
        data = original(*args)
        data["padding"] = "é" * (128 * 1024 // 2)
        return data

    monkeypatch.setattr(entry, f"{phase}_input", oversized)
    row = world.row("n-new")
    world.answers(row, row)
    before = {k: v for k, v in world.store.snapshot().items() if not k.startswith(".git/")}
    _, out = world.run()
    assert f"{phase} input" in out and "bytes" in out and "refus" in out
    assert len(world.sessions) == (0 if phase == "place" else 1)
    assert not world.work_file(f"{phase}.json").exists()
    assert {k: v for k, v in world.store.snapshot().items() if not k.startswith(".git/")} == before
    assert run_state.read_done(world.folder) == {} and world.record().groups == []
    monkeypatch.setattr(entry, f"{phase}_input", original)
    world.fake.count_file.unlink(missing_ok=True)
    world.answers(row, row)
    world.run()
    assert world.attached("n-new")


def test_input_limit_counts_serialized_utf8_bytes_at_boundary(world, monkeypatch):
    original = entry.place_input

    def boundary(cand):
        data = original(cand)
        data["padding"] = ""
        base = len(json.dumps(data, ensure_ascii=False, indent=1).encode("utf-8"))
        data["padding"] = "é" * ((128 * 1024 - base) // 2) + "x" * ((128 * 1024 - base) % 2)
        return data

    monkeypatch.setattr(entry, "place_input", boundary)
    world.answers("none")
    world.run()
    assert len(world.work_file("place.json").read_bytes()) == 128 * 1024
    assert len(world.sessions) == 1 and not world.record().failures


def test_stop_on_any_failure_is_optional(world, monkeypatch):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    original = entry.work_steps

    def unattended(job):
        job.stop_on_failure = True
        original(job)

    monkeypatch.setattr(entry, "work_steps", unattended)
    world.answers("malformed", "none")
    world.run()
    assert len(world.sessions) == 1
