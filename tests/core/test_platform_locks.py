"""The lock seam (`core/platform/locks.py`) on both systems: the same cases run on POSIX (`flock`) and on Windows
(`LockFileEx`). Windows-only cases skip elsewhere; the Windows CI probe runs them."""

import errno
import os
import subprocess
import sys

import pytest
from memory_cli.core.platform import locks
from support.waiting import wait_until


@pytest.fixture
def path(tmp_path):
    return tmp_path / "x.lock"


def _held(path, *, shared=False):
    fd = locks.open_lock(path)
    locks.try_lock(fd, shared=shared)
    return fd


def test_a_second_handle_in_the_same_process_conflicts(path):
    first = _held(path)
    second = locks.open_lock(path)
    try:
        with pytest.raises(BlockingIOError):
            locks.try_lock(second)
        locks.release(first)
        locks.try_lock(second)  # free once the holder released it
    finally:
        locks.release(second)


def test_shared_locks_coexist_on_read_only_handles_and_block_an_exclusive_one(path):
    writer = locks.open_lock(path)  # creates the file
    locks.release(writer)
    one = os.open(path, os.O_RDONLY)
    two = os.open(path, os.O_RDONLY)
    third = locks.open_lock(path)
    try:
        locks.try_lock(one, shared=True)
        locks.try_lock(two, shared=True)
        with pytest.raises(BlockingIOError):
            locks.try_lock(third)
    finally:
        for fd in (one, two, third):
            locks.release(fd)


def test_is_held_reports_a_holder_and_not_a_free_or_missing_file(path):
    assert not locks.is_held(path)  # missing: no file is made
    assert not path.exists()
    fd = _held(path)
    assert locks.is_held(path)
    locks.release(fd)
    assert not locks.is_held(path)


@pytest.mark.slow
def test_a_lock_is_free_after_its_holder_process_dies(path):
    code = (
        "import sys\n"
        "from memory_cli.core.platform import locks\n"
        "fd = locks.open_lock(sys.argv[1])\n"
        "locks.try_lock(fd)\n"
        "print('held', flush=True)\n"
        "sys.stdin.readline()\n"
    )
    proc = subprocess.Popen(
        [sys.executable, "-c", code, str(path)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        assert proc.stdout is not None
        assert proc.stdout.readline().strip() == "held"
        assert locks.is_held(path)
        proc.kill()
    finally:
        proc.communicate(timeout=30)
    # Windows frees a dead process's locks "depending on available system resources" (LockFileEx docs): the
    # exit that `communicate` saw can precede the unlock by a moment on a loaded runner, so wait for it, bounded.
    fd = locks.open_lock(path)

    def acquired():
        try:
            locks.try_lock(fd)
        except BlockingIOError:
            return False
        return True

    try:
        wait_until(acquired, message="the dead process's lock was never freed")
    finally:
        locks.release(fd)


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX file modes")
def test_a_new_lock_file_is_private_on_posix(path):
    locks.release(locks.open_lock(path))
    assert path.stat().st_mode & 0o777 == 0o600


@pytest.mark.skipif(sys.platform != "win32", reason="Windows-only: LockFileEx")
def test_importing_the_seam_loads_no_fcntl_on_windows():
    assert "fcntl" not in sys.modules


def test_a_lock_file_that_is_a_symlink_is_refused_and_its_target_left_alone(path, tmp_path):
    victim = tmp_path / "victim"
    victim.write_text("keep")
    path.symlink_to(victim)
    with pytest.raises(OSError) as refused:
        locks.open_lock(path)
    assert refused.value.errno == errno.ELOOP
    assert victim.read_text() == "keep"
