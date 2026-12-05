"""The seam between the engine and the operating system: each module holds one OS-specific subsystem, and nothing
else in `memory_cli` imports `fcntl` or `msvcrt` (`tests/architecture/test_platform_boundary.py`).

`locks`: file locks, `flock` on POSIX and `LockFileEx` on Windows.
`files`: opens that refuse symlinks, and a `replace` that retries on Windows.
`modes`: file modes, umask and owner checks (no-ops or fixed answers on Windows).
`executables`: finding `mem`, `claude`, `codex`, `git` by name in absolute PATH entries only (`.exe`, `.cmd`) and launchers for the engine's own stubs.
`processes`: detached children, killing a process tree, catchable signals.
`system`: the `WINDOWS` and `LINUX` flags; the only place that reads `sys.platform`.
"""

from memory_cli.core.platform import executables, files, locks, modes, processes, system

__all__ = ["executables", "files", "locks", "modes", "processes", "system"]
