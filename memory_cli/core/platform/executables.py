"""Finding and launching executables by name: the Windows suffixes, and launchers for the engine's own stubs.

POSIX: a program is a file named `name` with the execute bit. Windows: the same program is `name.exe`, or a
`name.cmd`/`name.bat` script (npm installs `claude` and `codex` that way); there is no execute bit to test.
A `.cmd` or `.bat` is run by `cmd.exe`, which cuts an argument at its first newline and re-reads `& | < > ^ %`,
so a caller passes long text to one on standard input (`is_script`)."""

from __future__ import annotations

import errno
import os
import sys
from pathlib import Path

from memory_cli.core.platform.system import WINDOWS

SCRIPT_SUFFIXES = (".cmd", ".bat")
_SUFFIXES = (".exe", *SCRIPT_SUFFIXES)
# `NoDefaultCurrentDirectoryInExePath`, upper case: Windows folds variable names to upper case, so `os.environ`
# round-trips this one unchanged (a test that runs an entry in process compares the two)
_NO_CWD_EXE = "NODEFAULTCURRENTDIRECTORYINEXEPATH"
_CMD_SPECIAL = frozenset('&|<>^%!"\n\r')


def candidates(name: str, *, allow_script: bool = True) -> list[str]:
    """The file names a program `name` can have in one folder, in preference order (without `.cmd`/`.bat` when
    `allow_script` is False)."""
    if not WINDOWS:
        return [name]
    return [name + s for s in _SUFFIXES if allow_script or s not in SCRIPT_SUFFIXES]


def is_executable(path: str | Path) -> bool:
    """`path` is a file the system can run: the execute bit on POSIX, an `.exe`/`.cmd`/`.bat` name on Windows."""
    try:
        target = Path(path)
        if not target.is_file():
            return False
        if WINDOWS:
            return target.suffix.lower() in _SUFFIXES
        return os.access(target, os.X_OK)
    except OSError:
        return False


def find_in(folder: str | Path, name: str, *, allow_script: bool = True) -> Path | None:
    """The executable `name` in the absolute `folder` (`mem` there is `mem.exe` on Windows), or None. A folder
    that is not absolute is never searched."""
    if not Path(
        folder
    ).is_absolute():  # on Windows `\bin` and `C:bin` are not: both need a drive and a root
        return None
    for file_name in candidates(name, allow_script=allow_script):
        found = Path(folder) / file_name
        if is_executable(found):
            return found
    return None


def resolve(name: str, path: str | None = None, *, allow_script: bool = False) -> str | None:
    """The absolute path of program `name`, found only in the absolute entries of `path` (the `PATH` variable when
    None), or None.

    The current folder and relative entries (`.`, `bin`, an empty entry) are never searched: on Windows
    `CreateProcess` and `shutil.which` look in the current folder first, and a hook runs with the user's project
    there, so a repository could plant `git.exe` or `claude.bat` and have it run.

    A Windows `.cmd`/`.bat` matches only with `allow_script=True`: `cmd.exe` re-reads `& | ^` in an argument (a project
    folder named `x&evil` in `git -C`), so only a launch that goes through `refuse_unsafe_script` (claude,
    codex) asks for one."""
    entries = os.environ.get("PATH", "") if path is None else path
    for raw in entries.split(os.pathsep):
        entry = raw.strip('"') if WINDOWS else raw
        if entry and (found := find_in(entry, name, allow_script=allow_script)):
            return str(found)
    return None


def program(name: str, path: str | None = None, *, allow_script: bool = False) -> str:
    """`resolve(name, path, allow_script=...)`, or `FileNotFoundError` where a bare name that is missing would raise
    the same."""
    found = resolve(name, path, allow_script=allow_script)
    if found is None:
        raise FileNotFoundError(errno.ENOENT, "program not found on an absolute PATH entry", name)
    return found


def system_program(name: str) -> str:
    r"""The Windows system program `name` (`taskkill`) in `%SystemRoot%\System32`, never searched for."""
    root = os.environ.get("SYSTEMROOT") or os.environ.get("WINDIR") or r"C:\Windows"
    return str(Path(root) / "System32" / f"{name}.exe")


def harden_env(env: dict[str, str]) -> dict[str, str]:
    """`env` (changed in place) with `NoDefaultCurrentDirectoryInExePath=1` on Windows, so a `cmd.exe` the child
    runs does not look in the current folder first for a program; unchanged on POSIX."""
    if WINDOWS:
        env[_NO_CWD_EXE] = "1"
    return env


def script_unsafe_char(args: list[str]) -> str | None:
    """The first character in `args` that `cmd.exe` would re-read when it runs a `.cmd`/`.bat` (`& | < > ^ % ! "` or a
    newline), or None. Python quotes only spaces and tabs, so these cannot be passed safely."""
    for arg in args:
        for char in arg:
            if char in _CMD_SPECIAL:
                return char
    return None


def is_script(path: str | Path) -> bool:
    """`path` names a Windows `.cmd` or `.bat` script (False on POSIX, where no suffix means a script type)."""
    return WINDOWS and Path(path).suffix.lower() in SCRIPT_SUFFIXES


def write_python_launcher(folder: Path, name: str, python_source: str) -> Path:
    """Write a program `name` in `folder` that runs `python_source` with this interpreter; return the path to run.

    The code sits in `name.py`. POSIX gets a `/bin/sh` file `name` that execs the interpreter (a `#!` line would
    break on an interpreter path with a space); Windows gets `name.cmd`, which runs it from `%~dp0`."""
    (folder / f"{name}.py").write_text(python_source, encoding="utf-8", newline="\n")
    if WINDOWS:
        launcher = folder / f"{name}.cmd"
        # bytes, not text mode: `cmd.exe` wants CRLF line ends
        launcher.write_bytes(f'@"{sys.executable}" "%~dp0{name}.py" %*\r\n'.encode())
        return launcher
    launcher = folder / name
    launcher.write_text(
        f'#!/bin/sh\nexec "{sys.executable}" "$0.py" "$@"\n', encoding="utf-8", newline="\n"
    )
    launcher.chmod(0o755)
    return launcher


def refuse_unsafe_script(cmd: list[str]) -> None:
    """`OSError` when `cmd` runs a Windows `.cmd`/`.bat` and the program path or an argument holds a character that
    `cmd.exe` would re-read as syntax; any other `cmd` passes."""
    if is_script(cmd[0]) and (char := script_unsafe_char(cmd)):
        raise OSError(
            f"cannot launch {cmd[0]} through cmd.exe: its path or an argument holds {char!r}, which cmd.exe would re-read as syntax; "
            "use a native .exe instead of the npm .cmd launcher (claude: install the native claude.exe, https://claude.ai/install.ps1)"
        )
