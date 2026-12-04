"""Fake executables the engine starts, written as Python and runnable the platform's way.

POSIX starts a script through its `#!` line; Windows cannot, so the logic goes to `name.py` and a `name.cmd`
launches it: `shutil.which(name)` finds the `.cmd` through PATHEXT and a direct path to it runs too.
"""

from __future__ import annotations

import stat
import sys
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

WINDOWS = sys.platform == "win32"


def write_fake(folder: Path, name: str, python_source: str) -> Path:
    """Write the fake `name` in `folder` and return the path to give the engine (the `.cmd` on Windows)."""
    source = python_source
    if source.startswith("#!"):
        source = source.split("\n", 1)[1] if "\n" in source else ""
    if WINDOWS:
        (folder / f"{name}.py").write_text(source, encoding="utf-8")
        launcher = folder / f"{name}.cmd"
        launcher.write_text(f'@"{sys.executable}" "%~dp0{name}.py" %*\r\n', encoding="utf-8")
        return launcher
    script = folder / name
    script.write_text(f"#!{sys.executable}\n{source}", encoding="utf-8")
    script.chmod(script.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return script


def write_wrapper(folder: Path, name: str, real: list[str], body: str) -> Path:
    """A fake that runs `body` (Python; `argv` is the call's arguments, `sys` and `Path` are in scope), then hands
    the call to the `real` command with the same stdio and returns its exit code. `body` may exit first."""
    source = (
        "import subprocess, sys\nfrom pathlib import Path\n"
        f"argv = sys.argv[1:]\n{body}\n"
        "sys.stdout.flush()\n"
        f"sys.exit(subprocess.run([*{real!r}, *argv], check=False).returncode)\n"
    )
    return write_fake(folder, name, source)
