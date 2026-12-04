"""Fake executables the engine starts, written as Python and runnable the platform's way.

The logic is Python in `name.py`. POSIX runs it through a `/bin/sh` script `name` that execs the interpreter (a
`#!` line would break on an interpreter path with a space). Windows gets a real `name.exe`, the launcher pip uses for
console scripts (distlib): a `.cmd` would cut arguments at a newline and re-read `& | < > ^ %`.
"""

from __future__ import annotations

import sys
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

WINDOWS = sys.platform == "win32"
if WINDOWS:
    from distlib.scripts import ScriptMaker  # pyright: ignore[reportMissingImports]  # a Windows-only dev dependency


def write_fake(folder: Path, name: str, python_source: str) -> Path:
    """Write the fake `name` in `folder` and return the path to give the engine (`name.exe` on Windows)."""
    source = python_source
    if source.startswith("#!"):
        source = source.split("\n", 1)[1] if "\n" in source else ""
    script = folder / f"{name}.py"
    if WINDOWS:
        script.write_text(f"#!{sys.executable}\n{source}", encoding="utf-8")
        maker = ScriptMaker(str(folder), str(folder))  # pyright: ignore[reportPossiblyUnboundVariable]
        maker.variants = {""}
        maker.clobber = True
        maker.make(str(script))
        return folder / f"{name}.exe"
    script.write_text(source, encoding="utf-8")
    launcher = folder / name
    launcher.write_text(f'#!/bin/sh\nexec "{sys.executable}" "$0.py" "$@"\n', encoding="utf-8")
    launcher.chmod(0o755)
    return launcher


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
