"""Parallel `mem confirm` calls on one memory lose nothing: the write lock spans load, apply and write."""

import contextlib
import multiprocessing
import os
import subprocess
import threading
from typing import Any, NamedTuple

import pytest
from memory_cli import mem
from memory_cli.core import write_lock
from memory_cli.memories import locations, records, write

CLAIM = "Retries need idempotency keys."
# `fork` carries the monkeypatched environment and modules into the child; Windows has only `spawn`, where the child
# re-imports this module and inherits the environment, which is all these tests rely on.
CONTEXT: Any = multiprocessing.get_context("fork" if hasattr(os, "fork") else "spawn")


@pytest.fixture
def handle(tmp_path, monkeypatch):
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    args = ["remember", "--global", "--kind", "lesson", "--claim", CLAIM, "--source", "session s"]
    assert mem.main(args) == 0
    return only().handle


def only() -> records.Memory:
    (m,) = records.load_memories(records.memories_root(os.environ, None), "global")
    return m


def confirm(handle: str, i: int) -> int:
    args = ["confirm", "--global", handle, "--source", f"session sess-{i}", "--outcome", "worked"]
    return mem.main(args)


def child(handle: str, i: int, barrier, codes) -> None:
    """A confirm that waits for its twin after loading the memory, as two real processes would overlap."""
    real = write.update
    paused = threading.Event()

    def update(*args, **kwargs):
        if not paused.is_set():
            paused.set()
            with contextlib.suppress(
                threading.BrokenBarrierError
            ):  # held by the lock: no overlap, go on
                barrier.wait()
        return real(*args, **kwargs)

    write.update = update
    records.update = update
    codes.put(confirm(handle, i))


def confirm_into(handle: str, i: int, codes, wait: float) -> None:
    write_lock.LOCK_WAIT = (
        wait  # a spawned child re-imports the module and loses the parent's monkeypatch
    )
    codes.put(confirm(handle, i))


def run_all(targets: list) -> None:
    for p in targets:
        p.start()
    for p in targets:
        p.join(30)
        assert p.exitcode == 0


# the child patches `write.update` in its own process, and `confirm()` reaches `mem.main`, which process mode runs as a subprocess: the patch never reaches it (and the 0.5 s barrier is shorter than a binary plus Python start)
@pytest.mark.inprocess_only
def test_two_confirms_overlapping_between_load_and_write_lose_nothing(handle):
    barrier = CONTEXT.Barrier(2, timeout=0.5)
    codes = CONTEXT.Queue()
    run_all([CONTEXT.Process(target=child, args=(handle, i, barrier, codes)) for i in (1, 2)])
    assert sorted(codes.get(timeout=5) for _ in range(2)) == [0, 0]
    m = only()
    assert m.observed == 3  # the remember, then one per confirm
    assert len(m.sources) == 3


def test_parallel_confirms_count_every_source(handle):
    n = 4
    wait = 30.0  # a slow runner queues the processes; none may give up
    codes = CONTEXT.Queue()
    run_all([CONTEXT.Process(target=confirm_into, args=(handle, i, codes, wait)) for i in range(n)])
    assert [codes.get(timeout=5) for _ in range(n)] == [0] * n
    m = only()
    assert m.observed == n + 1  # the remember, then one per confirm
    assert len(m.sources) == n + 1  # its source, then one per confirm


def test_a_busy_lock_exits_with_its_own_code(handle, monkeypatch, capsys):
    monkeypatch.setattr(write_lock, "LOCK_WAIT", 0.1)
    fd = write_lock._take(1)
    assert fd is not None
    try:
        assert confirm(handle, 1) == write_lock.BUSY_EXIT == 6
    finally:
        os.close(fd)
    assert "another mem command is writing memories" in capsys.readouterr().err
    assert confirm(handle, 1) == 0


class Child(NamedTuple):
    returncode: int


def retried(codes: list[int], monkeypatch) -> tuple[Child | None, list[str], int]:
    """`run_retrying` over a child that exits with `codes` in turn: its result, the notes, how many times it ran."""
    monkeypatch.setattr(write_lock, "BUSY_PAUSE", 0)
    calls: list[int] = []
    notes: list[str] = []

    def run() -> Child:
        calls.append(1)
        return Child(codes[min(len(calls), len(codes)) - 1])

    done = write_lock.run_retrying(run, exit_of=lambda d: d.returncode, note=notes.append)
    return done, notes, len(calls)


def test_a_child_that_was_busy_is_run_again_and_its_second_answer_counts(monkeypatch):
    done, notes, calls = retried([6, 0], monkeypatch)
    assert done is not None
    assert (done.returncode, calls) == (0, 2)
    assert notes == ["mem busy (exit 6): retry 1 of 2"]


def test_a_child_still_busy_after_the_retries_is_reported(monkeypatch):
    done, notes, calls = retried([6], monkeypatch)
    assert done is not None
    assert (done.returncode, calls) == (6, 1 + write_lock.BUSY_RETRIES)
    assert "after 2 retries" in notes[-1]


def test_another_exit_code_is_never_retried(monkeypatch):
    done, notes, calls = retried([3], monkeypatch)
    assert done is not None
    assert (done.returncode, calls, notes) == (3, 1, [])


def test_a_flock_failure_closes_the_descriptor_and_does_not_run_unlocked(monkeypatch, tmp_path):
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "state"))
    closed: list[int] = []
    real_close = os.close

    def failing(fd):
        raise OSError("flock failed")

    def close(fd):
        closed.append(fd)
        real_close(fd)

    monkeypatch.setattr(write_lock.locks, "try_lock", failing)
    monkeypatch.setattr(os, "close", close)
    ran: list[int] = []
    with pytest.raises(OSError, match="flock failed"), write_lock.held():
        ran.append(1)
    assert not ran and len(closed) == 1


@pytest.mark.inprocess_only
def test_remember_links_the_project_before_it_takes_the_lock(tmp_path, monkeypatch):
    """The linking runs `git`: it must not happen while the write lock is held."""
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    seen: list[bool] = []

    def auto_link(*args, **kwargs):
        seen.append(bool(write_lock._held))

    monkeypatch.setattr(locations, "auto_link", auto_link)
    args = ["remember", "--kind", "lesson", "--claim", CLAIM, "--source", "session s"]
    assert mem.main(args) == 0
    assert seen == [False]
