"""One lock for every command that loads a memory and writes it back.

`add_sighting` and `observe` compute `observed + 1` from a memory loaded before `write.update` rereads the file, so
the lock must span load, apply and write: a lock inside `update` alone would still lose a parallel update. The lock
file lives in the state folder, outside the synced store. It is taken before the commit lock of `core/store_history`
and is never held across a subprocess (the commands it wraps start none)."""

from __future__ import annotations

import fcntl
import functools
import os
import sys
import time
from typing import TYPE_CHECKING

from memory_cli.core import jobs

if TYPE_CHECKING:
    from collections.abc import Callable

LOCK_NAME = "memory-write.lock"
LOCK_WAIT = 2.0  # seconds; short enough for a hook
BUSY_EXIT = 6  # not 3, 4 or 5: `corroborate/run.py` reads those

_held: list[
    int
] = []  # the descriptor while this process holds the lock: a locked command that calls another
# one (restore, promote) must not wait for itself


def _take(wait: float) -> int | None:
    """The open descriptor of the exclusive lock (closing it releases it), or None when it stayed busy."""
    folder = jobs.state_dir()
    jobs.private_dir(folder)
    fd = os.open(folder / LOCK_NAME, os.O_RDWR | os.O_CREAT, 0o600)
    deadline = time.monotonic() + wait
    while True:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return fd
        except BlockingIOError:
            if time.monotonic() >= deadline:
                os.close(fd)
                return None
            time.sleep(0.02)


def locked[**P](command: Callable[P, int]) -> Callable[P, int]:
    """Run the command under the memory write lock; exit code `BUSY_EXIT` after `LOCK_WAIT` seconds without it."""

    @functools.wraps(command)
    def run(*args: P.args, **kwargs: P.kwargs) -> int:
        outer = not _held
        if outer:
            try:
                fd = _take(LOCK_WAIT)
            except OSError:  # no usable state folder: the command works as before, unlocked
                return command(*args, **kwargs)
            if fd is None:
                print(
                    f"mem: another mem command is writing memories (waited {LOCK_WAIT:g} s): run it again",
                    file=sys.stderr,
                )
                return BUSY_EXIT
            _held.append(fd)
        try:
            return command(*args, **kwargs)
        finally:
            if outer:
                os.close(_held.pop())  # closing releases the flock

    return run
