"""File opens and replaces that differ between POSIX and Windows.

POSIX: `O_NOFOLLOW` refuses a symlink and `O_NONBLOCK` keeps a FIFO from hanging an open, both in the kernel.
Windows has neither, and no FIFOs on the filesystem, so a symlink or junction is refused from `lstat` and the
race between the check and the open is closed by comparing `(st_dev, st_ino)` of both. Only symlink and junction
reparse tags are refused: others (OneDrive placeholders) stay readable (ADR 0059 amendment A6).

A refused link raises `OSError(ELOOP)`, as `O_NOFOLLOW` does, so callers map one error on both systems.

`relpath` returns the absolute path when the two paths are on different drives, where `os.path.relpath` raises
`ValueError` (A7).

`replace` retries a bounded number of times on Windows, where a file held open by another process (an antivirus
scan, an indexer) makes `os.replace` raise `PermissionError` for a moment."""

from __future__ import annotations

import errno
import os
import stat
import sys
import time
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

_WINDOWS = sys.platform == "win32"
_RETRIES = 5
_RETRY_DELAY = 0.05  # seconds between two tries of `replace` on Windows


def is_link(path: Path) -> bool:
    """`path` is a symlink, or on Windows a junction."""
    return path.is_symlink() or (_WINDOWS and path.is_junction())


def _link_error(path: Path | str) -> OSError:
    return OSError(errno.ELOOP, "Too many levels of symbolic links", str(path))


def _is_windows_link(info: os.stat_result) -> bool:
    if sys.platform != "win32":
        return False
    return getattr(info, "st_reparse_tag", 0) in {
        stat.IO_REPARSE_TAG_SYMLINK,
        stat.IO_REPARSE_TAG_MOUNT_POINT,
    }


def _lstat_refusing_links(path: Path) -> os.stat_result | None:
    """The `lstat` of `path`, `None` when it does not exist yet; a symlink or junction raises."""
    try:
        before = os.lstat(path)
    except FileNotFoundError:
        return None  # a creating open makes a regular file
    if _is_windows_link(before):
        raise _link_error(path)
    return before


def _open_windows(path: Path, flags: int, mode: int, *, follow_symlinks: bool) -> int:
    before = None if follow_symlinks else _lstat_refusing_links(path)
    fd = os.open(path, flags, mode)
    if before is not None:
        opened = os.fstat(fd)
        if (before.st_dev, before.st_ino) != (opened.st_dev, opened.st_ino):
            os.close(fd)  # the path changed between the check and the open
            raise _link_error(path)
    return fd


def open_read(path: Path, *, follow_symlinks: bool) -> int:
    """A read-only descriptor that never blocks on a FIFO (POSIX) and, unless `follow_symlinks`, never opens
    through a symlink: `OSError(ELOOP)`. A missing file raises `FileNotFoundError`."""
    if _WINDOWS:
        return _open_windows(path, os.O_RDONLY, 0o666, follow_symlinks=follow_symlinks)
    flags = os.O_RDONLY | os.O_NONBLOCK | (0 if follow_symlinks else os.O_NOFOLLOW)
    return os.open(path, flags)


def open_nofollow(path: Path, flags: int, mode: int = 0o666) -> int:
    """`os.open(path, flags, mode)` that raises `OSError(ELOOP)` instead of opening through a symlink."""
    if _WINDOWS:
        return _open_windows(path, flags, mode, follow_symlinks=False)
    return os.open(path, flags | os.O_NOFOLLOW, mode)


def relpath(path: Path | str, start: Path | str) -> str:
    """`os.path.relpath(path, start)`; the absolute path of `path` when they are on different drives (Windows)."""
    try:
        return os.path.relpath(path, start)
    except ValueError:
        if not path:
            raise  # "no path specified": `os.path.relpath`'s own error, not a drive difference
        return os.path.abspath(path)


def replace(src: Path | str, dst: Path | str) -> None:
    """`os.replace`; on Windows retried up to five times, 50 ms apart, while `PermissionError` says the target is held."""
    for attempt in range(_RETRIES if _WINDOWS else 1):
        try:
            os.replace(src, dst)
        except PermissionError:
            if attempt == _RETRIES - 1 or not _WINDOWS:
                raise
            time.sleep(_RETRY_DELAY)
        else:
            return
