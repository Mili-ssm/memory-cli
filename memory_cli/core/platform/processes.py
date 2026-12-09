"""Detached children, killing a process tree and catchable signals, which differ between POSIX and Windows.

POSIX: a child detached with `start_new_session` leads its own process group, and `killpg` takes the whole tree.
Windows: `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` detaches the child from the console, and
`CREATE_BREAKAWAY_FROM_JOB` takes it out of the host's job object, which would otherwise kill it when the host
closes the job (stage 0 of ADR 0059, task 0a: without breakaway permission a detached grandchild dies with the
job). A job that forbids breakaway makes CreateProcess fail with access denied, so `popen_detached` retries once
without the flag. `kill_tree` runs `taskkill /T /F`, which walks the parent links, and falls back to the process. It uses
no job object (simpler): a timed-out child is alive when killed, so the walk reaches its descendants; a grandchild
whose parent already exited is not reached.

`parent_executable` reads `/proc` and answers only on Linux.

Signals: Windows defines SIGTERM, SIGINT and SIGBREAK (delivered on Ctrl+Break; Python does not promise delivery
when the console closes) but no SIGHUP, so SIGBREAK is the nearest stand-in for the hang-up of a closing terminal.
An external `TerminateProcess` skips Python handlers and `finally`, so a detached child may outlive its parent
there. `os.kill(os.getpid(), signum)` on Windows ends the process
through `TerminateProcess` with `signum` as exit code: the re-raise a handler does is a plain termination there."""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import sys
import threading
from typing import TYPE_CHECKING, Any

from memory_cli.core.platform.executables import system_program
from memory_cli.core.platform.system import LINUX, WINDOWS

if TYPE_CHECKING:
    from collections.abc import Sequence
    from pathlib import Path

_TASKKILL_TIMEOUT = 10  # seconds
_WANTED_SIGNALS = ("SIGTERM", "SIGINT", "SIGHUP", "SIGBREAK")
_ACCESS_DENIED = 5  # winerror of a CreateProcess refused by the job


def detached_kwargs(*, breakaway: bool = True) -> dict[str, Any]:
    """`Popen` keyword arguments that start the child outside the caller's session (POSIX) or console and job
    (Windows). `breakaway=False` leaves out `CREATE_BREAKAWAY_FROM_JOB`; it only matters on Windows."""
    if not WINDOWS:
        return {"start_new_session": True}
    flags = subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.CREATE_NO_WINDOW  # pyright: ignore[reportAttributeAccessIssue]
    if breakaway:
        flags |= subprocess.CREATE_BREAKAWAY_FROM_JOB  # pyright: ignore[reportAttributeAccessIssue]
    return {"creationflags": flags}


def popen_detached(cmd: Sequence[str], **kwargs: Any) -> subprocess.Popen[Any]:
    """`subprocess.Popen(cmd, **kwargs)` detached per `detached_kwargs()`. On Windows a job that forbids breakaway
    (access denied) makes it retry once without `CREATE_BREAKAWAY_FROM_JOB`; any other error propagates."""
    try:
        return subprocess.Popen(cmd, **kwargs, **detached_kwargs())
    except OSError as exc:
        if not WINDOWS or getattr(exc, "winerror", None) != _ACCESS_DENIED:
            raise
    return subprocess.Popen(cmd, **kwargs, **detached_kwargs(breakaway=False))


def kill_tree(process: subprocess.Popen[Any], *, ignore_permission: bool = True) -> None:
    """Kill `process` and its descendants; a tree that is already gone is not an error. On POSIX a
    `PermissionError` is ignored too unless `ignore_permission` is False; Windows ignores every `OSError`."""
    if not WINDOWS:
        with contextlib.suppress(
            ProcessLookupError, *((PermissionError,) if ignore_permission else ())
        ):
            os.killpg(process.pid, signal.SIGKILL)
        return
    with contextlib.suppress(OSError, subprocess.SubprocessError):
        subprocess.run(
            [system_program("taskkill"), "/T", "/F", "/PID", str(process.pid)],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=_TASKKILL_TIMEOUT,
            check=False,
        )
    with contextlib.suppress(OSError):
        process.kill()  # the child itself, when taskkill is missing or timed out


def hand_over(binary: Path, args: Sequence[str]) -> None:
    """Runs `binary args` in place of this process: POSIX `exec`s it; Windows has no `exec`, so it waits for the
    binary and ends with its exit code (Ctrl+C is ignored here: the binary shares the console and decides).
    Returns only when the binary cannot be started (not executable, removed since it was found): the caller runs
    the Python entry then, as it does with no binary."""
    if not WINDOWS:
        with contextlib.suppress(OSError):
            os.execv(binary, [str(binary), *args])
        return
    previous = signal.signal(signal.SIGINT, signal.SIG_IGN)
    try:
        code = subprocess.call([str(binary), *args])
    except OSError:
        signal.signal(signal.SIGINT, previous)
        return
    sys.exit(code)


def parent_executable() -> str | None:
    """The executable path of the parent process, read from `/proc` on Linux; None elsewhere or when unreadable."""
    if not LINUX:
        return None
    try:
        return os.readlink(f"/proc/{os.getppid()}/exe")
    except OSError:
        return None


def catchable_signals() -> list[signal.Signals]:
    """The signals a long operation cleans up on that this system defines and the process has not ignored; none
    off the main thread, where handlers cannot be set."""
    if threading.current_thread() is not threading.main_thread():
        return []
    found = [getattr(signal, name, None) for name in _WANTED_SIGNALS]
    return [
        signum
        for signum in found
        if signum is not None and signal.getsignal(signum) != signal.SIG_IGN
    ]
