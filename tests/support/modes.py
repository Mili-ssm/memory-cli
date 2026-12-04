"""POSIX permission bits in assertions. Windows reports 0o666 or 0o777 whatever the engine asked for, so there the
check is skipped; a test whose whole subject is a mode uses `markers.posix_permissions` instead."""

import stat
import sys
from pathlib import Path


def assert_mode_value(actual: int, expected: int) -> None:
    """For a mode read while the file existed (`mode_of`); the file itself may be gone by now."""
    if sys.platform != "win32":
        assert actual == expected, f"{oct(actual)} != {oct(expected)}"


def mode_of(path: Path) -> int:
    return stat.S_IMODE(path.stat().st_mode)


def assert_mode(path: Path, expected: int) -> None:
    if sys.platform != "win32":
        assert_mode_value(mode_of(path), expected)
