"""The lock contract: which primitive, on which files. The Agent-Skills plugin ships a frozen copy of this engine, and
both take the same locks (`flock`, exclusive, on the files below): renaming a file or changing the primitive here
breaks mutual exclusion with that copy while both are installed (ADR 0043 in Agent-Skills). Change one only together
with the other.

Each test takes the lock through the engine and then tries the same file through the lock seam (`flock` on POSIX):
that proves the file name and the primitive in one step, and a switch to `lockf` or `O_EXCL` files makes the second
attempt succeed."""

import os
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.capture import state as capture_state
from memory_cli.commands.split_transaction import split_status
from memory_cli.core import auto_state, jobs
from memory_cli.core.file_journal import FileJournal
from memory_cli.core.platform import locks
from memory_cli.core.store_history import commit as history_commit
from memory_cli.corroborate import state as corroborate_state
from memory_cli.settle import state as settle_state
from memory_cli.settle import verdicts

NAMES = {
    "run lock of a job folder": (jobs.LOCK_NAME, "run.lock"),
    "status file of a job folder": (jobs.STATUS_NAME, "status.json"),
    "commit lock in .git": (history_commit.LOCK_NAME, "mem-commit.lock"),
    "settle state lock in the store": (verdicts.LOCK_NAME, ".settle-lock"),
}


@pytest.mark.parametrize(("found", "pinned"), NAMES.values(), ids=NAMES)
def test_the_lock_file_names_are_pinned(found, pinned):
    assert found == pinned


def test_the_job_state_folders_are_pinned(monkeypatch, tmp_path):
    monkeypatch.delenv("MEM_DATA")
    monkeypatch.setenv("XDG_STATE_HOME", str(tmp_path / "state"))
    data = jobs.state_dir()
    assert data == tmp_path / "state" / "agent-memory"
    assert capture_state.capture_dir(data) == data / "capture"
    assert corroborate_state.corroborate_dir(data) == data / "corroborate"
    store = tmp_path / "store"
    assert settle_state.settle_dir(data, store).parent == data / "settle"
    assert auto_state.auto_dir(data, store).parent == data / "auto"


def _raw_flock_is_refused(path: Path) -> bool:
    """True when another descriptor of this process cannot take an exclusive lock on `path` without waiting,
    checked with the raw OS primitive, not the seam under test."""
    fcntl = pytest.importorskip(
        "fcntl", reason="no raw oracle on Windows: the seam is its only lock code"
    )
    fd = os.open(path, os.O_RDWR)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return True
    else:
        return False
    finally:
        os.close(fd)


def test_the_run_lock_is_an_exclusive_flock_on_run_lock(tmp_path):
    folder = tmp_path / "corroborate"
    fd = jobs.take_run_lock(folder)
    assert fd is not None
    try:
        assert _raw_flock_is_refused(folder / "run.lock")
        assert jobs.take_run_lock(folder) is None
        assert jobs.lock_held(folder)
    finally:
        locks.release(fd)
    assert not _raw_flock_is_refused(folder / "run.lock")


def test_the_settle_state_lock_is_an_exclusive_flock_on_settle_lock(tmp_path):
    with verdicts.locked(tmp_path):
        assert _raw_flock_is_refused(tmp_path / ".settle-lock")
        with pytest.raises(verdicts.BusyError), verdicts.locked(tmp_path):
            pass
    assert not _raw_flock_is_refused(tmp_path / ".settle-lock")


def test_the_commit_lock_is_an_exclusive_flock_on_the_git_folder(tmp_path):
    store = tmp_path / "store"
    assert mem.main(["init", str(store)]) == 0
    history_commit.init(store)
    fd = history_commit._lock(store)  # the lock of `_commit`, taken as it takes it
    try:
        assert _raw_flock_is_refused(store / ".git" / "mem-commit.lock")
    finally:
        locks.release(fd)
    assert not _raw_flock_is_refused(store / ".git" / "mem-commit.lock")


@pytest.mark.parametrize("folder", [".split-recovery", ".integrate-recovery"])
def test_a_file_journal_takes_run_lock_in_its_folder(tmp_path, folder):
    with FileJournal(tmp_path, folder).locked():
        assert _raw_flock_is_refused(tmp_path / folder / "run.lock")
        with pytest.raises(BlockingIOError), FileJournal(tmp_path, folder).locked():
            pass


def test_split_status_reads_under_a_shared_flock_on_the_same_file(tmp_path):
    folder = tmp_path / ".split-recovery"
    folder.mkdir()
    fd = locks.open_lock(folder / "run.lock")
    try:
        locks.try_lock(
            fd, shared=True
        )  # another reader: a shared lock does not block a shared read
        assert split_status(tmp_path) == (False, [])
    finally:
        locks.release(fd)
    with FileJournal(tmp_path, ".split-recovery").locked(), pytest.raises(BlockingIOError):
        split_status(tmp_path)  # a writer holds it exclusively: the read is refused, not waited for
