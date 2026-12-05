"""File modes and owner checks that differ between POSIX and Windows.

POSIX: `chmod_fd` is `os.fchmod`, `umask` reads the process mask and `owned_by_me` compares `st_uid` with the
user id.

Windows: `os.fchmod` does not exist before Python 3.13 and `os.chmod` only toggles the read-only bit, so
`chmod_fd` does nothing: privacy comes from the ACL of the per-user profile folder where the engine keeps its
files. There is no process umask, so `umask` returns the usual 0o022 and a computed `0o666 & ~umask` stays sane.
`has_mode` is True there. `st_uid` is always 0, so `owned_by_me` is True: ownership is not checked on Windows, for the same reason (a
folder under the user profile is private by ACL; a folder elsewhere is not vetted)."""

from __future__ import annotations

import os
from pathlib import Path

from memory_cli.core.platform.system import WINDOWS

_WINDOWS_UMASK = 0o022


def chmod_fd(fd: int, mode: int) -> None:
    """Set the permission bits of the open file `fd`; a no-op on Windows."""
    if not WINDOWS:
        os.fchmod(fd, mode)


def umask() -> int:
    """The process umask without changing it (POSIX), or 0o022 (Windows)."""
    if WINDOWS:
        return _WINDOWS_UMASK
    mask = os.umask(0)
    os.umask(mask)
    return mask


def has_mode(path: str | Path, mode: int) -> bool:
    """The permission bits of `path` equal `mode`; always True on Windows, which has no POSIX bits."""
    return WINDOWS or (Path(path).stat().st_mode & 0o777) == mode


def owned_by_me(info: os.stat_result) -> bool:
    """`info` belongs to the current user; always True on Windows."""
    if WINDOWS:
        return True
    return info.st_uid == os.getuid()
