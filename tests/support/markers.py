"""Markers shared by the suites that run the real `uv`."""

import shutil
import sys

import pytest
from support import process_mode

needs_uv = pytest.mark.skipif(shutil.which("uv") is None, reason="uv is not installed")

# Windows keeps no POSIX permission bits: `chmod` only toggles read-only, `stat` reports 0o666 or 0o777, a folder cannot
# be made unreadable, and there are no FIFOs. A test whose subject is one of those has nothing to check there.
posix_permissions = pytest.mark.skipif(
    sys.platform == "win32", reason="Windows has no POSIX permission bits"
)
posix_fifo = pytest.mark.skipif(sys.platform == "win32", reason="Windows has no FIFOs (os.mkfifo)")

# The capture worlds point TMPDIR at a folder of their own, and a process (unlike the test process, which cached its
# temp folder at start) reads it: a project that sits outside `TMPDIR`, `/tmp` and `/var/tmp` is then not a "temporary
# project" (`memories.locations.under_temp`), so the sighting counts differ. pytest's folders sit under `/tmp` on
# Linux, which is always a temp root; on macOS (`/var/folders`) and Windows they do not. Reproduced on Linux with
# `--basetemp` outside `/tmp`; seen failing in CI on macOS and Windows.
process_temp_roots = pytest.mark.skipif(
    process_mode.enabled() and sys.platform != "linux",
    reason="a process reads the world's TMPDIR, so the project is not under a temp folder (macOS, Windows)",
)
