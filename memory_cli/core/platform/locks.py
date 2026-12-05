"""File locks on every supported system: `fcntl.flock` on POSIX, `LockFileEx` on Windows (ctypes, no dependency).

One API for every lock of the engine: a lock is an open descriptor, taken without blocking and held until
`release`. A lock held by another handle, in this process or another, raises `BlockingIOError`, as
`flock(LOCK_NB)` does. The OS frees a lock when its holder process dies. Only the branch of the running system is
imported, so loading this module on Windows never touches `fcntl`.

Windows: one byte at offset 0, `LOCKFILE_FAIL_IMMEDIATELY`; `release` unlocks explicitly before it closes, because
closing a handle frees its locks only when the OS gets to it (ADR 0059 amendment A8)."""

from __future__ import annotations

import os
import sys
from pathlib import Path

from memory_cli.core.platform import files

if sys.platform == "win32":
    import ctypes
    import msvcrt
    from ctypes import wintypes

    # winnt.h / fileapi.h: https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-lockfileex
    _FAIL_IMMEDIATELY = 0x1  # LOCKFILE_FAIL_IMMEDIATELY
    _EXCLUSIVE = 0x2  # LOCKFILE_EXCLUSIVE_LOCK
    _BUSY_ERRORS = {33}  # ERROR_LOCK_VIOLATION: what a refused immediate lock reports

    class _Overlapped(ctypes.Structure):
        """OVERLAPPED: the 64-bit file offset of the locked region (the Offset/OffsetHigh union arm)."""

        _fields_ = (
            ("Internal", ctypes.c_size_t),  # ULONG_PTR
            ("InternalHigh", ctypes.c_size_t),
            ("Offset", wintypes.DWORD),
            ("OffsetHigh", wintypes.DWORD),
            ("hEvent", wintypes.HANDLE),
        )

    _kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _kernel32.LockFileEx.argtypes = (
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.DWORD,
        wintypes.DWORD,
        wintypes.DWORD,
        ctypes.POINTER(_Overlapped),
    )
    _kernel32.LockFileEx.restype = wintypes.BOOL
    _kernel32.UnlockFileEx.argtypes = (
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.DWORD,
        wintypes.DWORD,
        ctypes.POINTER(_Overlapped),
    )
    _kernel32.UnlockFileEx.restype = wintypes.BOOL

    def _lock(fd: int, shared: bool) -> None:
        flags = _FAIL_IMMEDIATELY | (0 if shared else _EXCLUSIVE)
        if not _kernel32.LockFileEx(msvcrt.get_osfhandle(fd), flags, 0, 1, 0, _Overlapped()):
            error = ctypes.get_last_error()
            if error in _BUSY_ERRORS:
                raise BlockingIOError(error, "the file is locked by another handle")
            raise ctypes.WinError(error)

    def _unlock(fd: int) -> None:
        _kernel32.UnlockFileEx(
            msvcrt.get_osfhandle(fd), 0, 1, 0, _Overlapped()
        )  # an unheld region only fails

else:
    import fcntl

    def _lock(fd: int, shared: bool) -> None:
        fcntl.flock(fd, (fcntl.LOCK_SH if shared else fcntl.LOCK_EX) | fcntl.LOCK_NB)

    def _unlock(fd: int) -> None:
        """Nothing to do: closing the descriptor releases the `flock`."""


def open_lock(path: str | Path, mode: int = 0o600) -> int:
    """Open `path` read-write, creating it with `mode` when missing: the descriptor to pass to `try_lock`. A symlink
    at `path` is refused with `OSError(ELOOP)`, never followed."""
    return files.open_nofollow(Path(path), os.O_RDWR | os.O_CREAT, mode)


def try_lock(fd: int, *, shared: bool = False) -> None:
    """Take the lock on `fd` without waiting, exclusive unless `shared`. `BlockingIOError` when another handle
    holds a conflicting lock; any other OSError is a failure to lock."""
    _lock(fd, shared)


def release(fd: int) -> None:
    """Unlock and close `fd`; also the way to drop a descriptor that never got the lock."""
    try:
        _unlock(fd)
    finally:
        os.close(fd)


def is_held(path: str | Path) -> bool:
    """True while another handle holds an exclusive lock on the file at `path`. Reads only: no file is made; any
    doubt (missing file, no permission, another error) answers False."""
    try:
        fd = os.open(path, os.O_RDWR)
    except OSError:
        return False
    try:
        try:
            _lock(fd, False)
        except BlockingIOError:
            return True
        except OSError:
            return False
        return False
    finally:
        release(fd)
