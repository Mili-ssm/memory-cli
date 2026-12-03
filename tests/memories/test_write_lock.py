"""Parallel `mem confirm` calls on one memory lose nothing: the write lock spans load, apply and write."""

import contextlib
import multiprocessing
import os
import subprocess
import threading

import pytest
from memory_cli import mem
from memory_cli.memories import records, write, write_lock

CLAIM = "Retries need idempotency keys."
CONTEXT = multiprocessing.get_context("fork")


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


def run_all(targets: list) -> None:
    for p in targets:
        p.start()
    for p in targets:
        p.join(30)
        assert p.exitcode == 0


def test_two_confirms_overlapping_between_load_and_write_lose_nothing(handle):
    barrier = CONTEXT.Barrier(2, timeout=0.5)
    codes = CONTEXT.Queue()
    run_all([CONTEXT.Process(target=child, args=(handle, i, barrier, codes)) for i in (1, 2)])
    assert sorted(codes.get(timeout=5) for _ in range(2)) == [0, 0]
    m = only()
    assert m.observed == 3  # the remember, then one per confirm
    assert len(m.sources) == 3


def test_parallel_confirms_count_every_source(handle):
    n = 8
    codes = CONTEXT.Queue()
    run_all([CONTEXT.Process(target=lambda i=i: codes.put(confirm(handle, i))) for i in range(n)])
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
