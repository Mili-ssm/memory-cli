"""Markers shared by the suites that run the real `uv`."""

import shutil
import sys

import pytest

needs_uv = pytest.mark.skipif(shutil.which("uv") is None, reason="uv is not installed")

# Windows keeps no POSIX permission bits: `chmod` only toggles read-only, `stat` reports 0o666 or 0o777, a folder cannot
# be made unreadable, and there are no FIFOs. A test whose subject is one of those has nothing to check there.
posix_permissions = pytest.mark.skipif(
    sys.platform == "win32", reason="Windows has no POSIX permission bits"
)
posix_fifo = pytest.mark.skipif(sys.platform == "win32", reason="Windows has no FIFOs (os.mkfifo)")

# A wall-clock budget measured on Linux: a slow Windows runner exceeds it by scheduling alone (the reason it was raised, #44).
linux_timing = pytest.mark.skipif(
    sys.platform == "win32",
    reason="the 0.25 s budget is measured on Linux; slow Windows runners miss it (#44)",
)
