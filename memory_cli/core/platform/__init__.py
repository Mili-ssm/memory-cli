"""The seam between the engine and the operating system: each module holds one OS-specific subsystem, and nothing
else in `memory_cli` imports `fcntl` or `msvcrt` (`tests/architecture/test_platform_boundary.py`).

`locks`: file locks, `flock` on POSIX and `LockFileEx` on Windows.
`files`: opens that refuse symlinks, and a `replace` that retries on Windows.
"""

from memory_cli.core.platform import files, locks

__all__ = ["files", "locks"]
