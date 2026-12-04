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
        # ScriptMaker copies source to target and skips a copy that is not newer, so the source lives apart: with
        # one folder for both it would compare the file with itself and write no `.exe`.
        sources = folder / ".fake-sources"
        sources.mkdir(exist_ok=True)
        script = sources / f"{name}.py"
        # A generic `#!python` line is what ScriptMaker recognizes as a Python script (it does not match
        # `python.exe`); `executable` names the interpreter its launcher runs.
        script.write_text(f"#!python\n{source}", encoding="utf-8")
        maker = ScriptMaker(str(sources), str(folder))  # pyright: ignore[reportPossiblyUnboundVariable]
        maker.executable = sys.executable
        maker.variants = {""}
        maker.clobber = True
        made = maker.make(str(script))
        exe = folder / f"{name}.exe"
        if not exe.is_file():
            raise RuntimeError(f"ScriptMaker wrote {made}, not {exe}")
        return exe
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
