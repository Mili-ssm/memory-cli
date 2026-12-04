"""The memory write lock: one lock for every load, apply and write of memory files.

`add_sighting` and `observe` compute `observed + 1` from a memory loaded before `write.update` rereads the file, so
the lock must span load, apply and write: a lock inside `update` alone would still lose a parallel update. The lock
file lives in the state folder, outside the synced store.

Rules:
- The hold is short: load, apply, write. Nothing that can wait runs inside it: linking, remote lookups, the
  history commit and a push run before the lock is taken or after it is released. What may run inside: local `git`
  plumbing that takes milliseconds and touches no network (resolving the project, `exclude`, the sync merge's
  `hash-object`, `cat-file` and `read-tree`, which is the write), the local file move of `mem projects link` and
  `unlink` (it empties or fills the folder a parallel `confirm` writes to), and the detached start of a settle run, which
  does not wait for its child (the child retries on `BUSY_EXIT`).
- It is the innermost lock: code holding it never acquires another. The only nesting is commit lock
  (`core/store_history`) then write lock, taken by the sync merge around each write of memory files; no command
  holds the write lock while it commits.
- A caller that cannot get it within `LOCK_WAIT` exits with `BUSY_EXIT`; an engine caller that starts a `mem`
  child retries it with `run_retrying` before it counts the pass as skipped or failed."""

from __future__ import annotations

import contextlib
import fcntl
import functools
import os
import sys
import time
from typing import TYPE_CHECKING, Any

from memory_cli.core import jobs

if TYPE_CHECKING:
    from collections.abc import Callable, Generator

LOCK_NAME = "memory-write.lock"
LOCK_WAIT = 2.0  # seconds; hooks time out at 5-10 s, so a hook call never waits longer than this
BUSY_EXIT = 6  # not 3, 4 or 5: `corroborate/run.py` reads those
BUSY_RETRIES = 2  # extra tries of a `mem` child that exited `BUSY_EXIT`
BUSY_PAUSE = 1.0  # seconds before each of them

_held: list[
    int
] = []  # the descriptor while this process holds the lock: a locked command that calls another
# one (restore, promote) must not wait for itself


class BusyError(Exception):
    """The lock stayed held by another process for the whole wait."""

    def __init__(self, wait: float):
        super().__init__(
            f"another mem command is writing memories (waited {wait:g} s): run it again"
        )


class _UnusableError(OSError):
    """The state folder or the lock file cannot be opened."""


def _take(wait: float) -> int | None:
    """The open descriptor of the exclusive lock (closing it releases it), or None when it stayed busy.
    `_UnusableError` when the lock file cannot be opened; another OSError when `flock` failed (the descriptor is
    closed first)."""
    try:
        folder = jobs.state_dir()
        jobs.private_dir(folder)
        fd = os.open(folder / LOCK_NAME, os.O_RDWR | os.O_CREAT, 0o600)
    except OSError as exc:
        raise _UnusableError(str(exc)) from exc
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
        except BaseException:
            os.close(fd)
            raise


@contextlib.contextmanager
def held(wait: float | None = None) -> Generator[None]:
    """Hold the write lock for the block; `BusyError` when it stays busy for `wait` seconds (default `LOCK_WAIT`).
    Re-entrant within a process. With no usable state folder the block runs unlocked, as before the lock existed;
    any other failure to lock raises instead of running unlocked."""
    if _held:
        yield
        return
    try:
        fd = _take(LOCK_WAIT if wait is None else wait)
    except _UnusableError:
        yield
        return
    if fd is None:
        raise BusyError(LOCK_WAIT if wait is None else wait)
    _held.append(fd)
    try:
        yield
    finally:
        os.close(_held.pop())  # closing releases the flock


def exits_busy[**P](command: Callable[P, int]) -> Callable[P, int]:
    """Turn a `BusyError` raised inside the command into the message and exit code `BUSY_EXIT`."""

    @functools.wraps(command)
    def run(*args: P.args, **kwargs: P.kwargs) -> int:
        try:
            return command(*args, **kwargs)
        except BusyError as exc:
            print(f"mem: {exc}", file=sys.stderr)
            return BUSY_EXIT

    return run


def locked[**P](command: Callable[P, int]) -> Callable[P, int]:
    """Run the whole command under the write lock: for a command that loads, applies and writes and starts nothing
    slow. A command with work before or after that (linking, a child) takes `held` around the write part only."""

    @exits_busy
    @functools.wraps(command)
    def run(*args: P.args, **kwargs: P.kwargs) -> int:
        with held():
            return command(*args, **kwargs)

    return run


def run_retrying[T: Any](
    run: Callable[[], T | None],
    *,
    exit_of: Callable[[T], int],
    note: Callable[[str], None] | None = None,
    sleep: Callable[[float], None] = time.sleep,
) -> T | None:
    """`run()` (a `mem` child; None when it could not start), again after `BUSY_PAUSE` seconds while its exit is
    `BUSY_EXIT`, at most `BUSY_RETRIES` more times. A result still busy goes to `note` and is returned: the caller
    counts it as a failure of this pass, never as a refusal or a skip of the memory."""
    done = run()
    for attempt in range(BUSY_RETRIES):
        if done is None or exit_of(done) != BUSY_EXIT:
            return done
        if note is not None:
            note(f"mem busy (exit {BUSY_EXIT}): retry {attempt + 1} of {BUSY_RETRIES}")
        sleep(BUSY_PAUSE)
        done = run()
    if done is not None and exit_of(done) == BUSY_EXIT and note is not None:
        note(
            f"mem busy (exit {BUSY_EXIT}) after {BUSY_RETRIES} retries: the write lock stayed held"
        )
    return done
