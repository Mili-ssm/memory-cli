"""The seam between the engine and the operating system: each module holds one OS-specific subsystem, and nothing
else in `memory_cli` imports `fcntl` or `msvcrt` (`tests/architecture/test_platform_boundary.py`).

`locks`: file locks, `flock` on POSIX and `LockFileEx` on Windows.
`files`: opens that refuse symlinks, and a `replace` that retries on Windows.
`modes`: file modes, umask and owner checks (no-ops or fixed answers on Windows).
`processes`: detached children, killing a process tree, catchable signals.
"""

from memory_cli.core.platform import files, locks, modes, processes

__all__ = ["files", "locks", "modes", "processes"]
