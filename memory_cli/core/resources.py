"""The only module that derives a path from `__file__`: package data, the plugin folder and the child-process command.

Three kinds of lookup, so a caller names its need and never counts `parents[N]`:

- package data (`TEMPLATES`, the `*_BRIEFS` folders) ships inside the wheel and is always there;
- the plugin folder (`plugin_root`): `MEM_PLUGIN_ROOT`, else the folder the
  state record names, each only when it holds `hooks/`; an installed `memory-cli` that no plugin ever ran has none;
- a child entry point (`mem_command`, `child_env`) always starts from the running installation: its interpreter and
  `-m memory_cli`, never a `mem` found on `PATH`, which may be an older copy.
"""

import os
import sys
from collections.abc import Mapping
from pathlib import Path

from memory_cli.core import jobs
from memory_cli.core.platform import executables
from memory_cli.core.platform.system import WINDOWS

PACKAGE_DIR = Path(__file__).resolve().parents[1]
TEMPLATES = PACKAGE_DIR / "templates"
MEM_PY = PACKAGE_DIR / "mem.py"  # `mem stats` counts this file by name
INTEGRATE_BRIEFS = PACKAGE_DIR / "integrate" / "briefs"
SPLIT_BRIEFS = PACKAGE_DIR / "split" / "briefs"
SYNTHESIZE_BRIEFS = PACKAGE_DIR / "synthesize" / "briefs"
PLUGIN_RECORD = "plugin-root"  # file in the state dir; `mem session-index --hook` writes it


def _holds_hooks(root: Path) -> bool:
    return (root / "hooks").is_dir()


def _recorded_root() -> Path | None:
    """The folder `<state dir>/plugin-root` names (the session-start hook refreshes it), when it exists."""
    try:
        line = (jobs.state_dir() / PLUGIN_RECORD).read_text(encoding="utf-8").splitlines()[0]
    except (OSError, UnicodeDecodeError, IndexError):
        return None
    return Path(line) if line else None


def plugin_root() -> Path | None:
    """The plugin folder, first that holds `hooks/`: `MEM_PLUGIN_ROOT` (a plugin adapter starting an installed CLI),
    the folder the state record names (a bare installed `mem` run by an agent),
    else None."""
    for candidate in (
        Path(given) if (given := os.environ.get("MEM_PLUGIN_ROOT")) else None,
        _recorded_root(),
    ):
        if candidate is not None and _holds_hooks(candidate):
            return candidate
    return None


def mem_command(entry: str | None = None) -> list[str]:
    """argv prefix that runs `mem`, or the console script `entry` (`mem-settle`, ...), from this installation.

    `-P` keeps the working folder (a project or store) off `sys.path`, so a stray `yaml.py` there cannot shadow
    a dependency.

    The engine's children start the Python engine, not the Rust `mem` binary, on purpose (decided in Rust port Task 5):
    no command is ported yet, so the binary would only add a process hop in front of the same Python code, and a
    child must run the installation that started it. Revisit when the hot commands (`session-index`, `find`) are
    ported and children call them."""
    return [sys.executable, "-P", "-m", "memory_cli", *(["--bin", entry] if entry else [])]


# The entries the wheel ships as native binaries (`hatch_build.BINARIES` without `mem`). Any other entry's file beside
# the interpreter is its console-script launcher (on Windows an `.exe` trampoline into this Python), never a binary
# to hand over to: Windows cannot exec, so the hand-over would leave a waiting parent whose kill misses the real run.
NATIVE_ENTRIES = frozenset({
    "mem-settle",
    "mem-synthesize",
    "mem-research",
    "mem-integrate",
    "mem-auto",
    "mem-capture",
    "mem-corroborate",
})


def sibling_binary(name: str, executable: str, env: Mapping[str, str]) -> Path | None:
    """The native binary `name` of this installation, which `python -m memory_cli --bin NAME` hands over to, else None.

    It is the file `name` in the folder of the running interpreter, where the installer puts the console scripts and
    the wheel's binaries (never a `PATH` search: a child must run the installation that started it, as `mem_command`
    does). `MEM_IMPL=python` forces the Python entry: the binary sets it when it defers back, so the two never loop."""
    if name not in NATIVE_ENTRIES or env.get("MEM_IMPL") == "python":
        return None
    return executables.find_in(Path(executable).parent, name, allow_script=False)


def child_env(env: Mapping[str, str] | None = None) -> dict[str, str]:
    """`env` (the current one when None) with the folder that holds `memory_cli` first on `PYTHONPATH`.

    Harmless once installed; it is what lets `-m memory_cli` find the package when the plugin runs from source."""
    result = dict(os.environ if env is None else env)
    parts = [str(PACKAGE_DIR.parent), *filter(None, result.get("PYTHONPATH", "").split(os.pathsep))]
    result["PYTHONPATH"] = os.pathsep.join(parts)
    if WINDOWS:
        # a child's pipes and files are UTF-8, as the engine reads them (the Windows default is the ANSI code page)
        result.setdefault("PYTHONUTF8", "1")
    return executables.harden_env(result)


def shell_mem() -> str:
    """The `mem` a host agent or a shell should run: the plugin's `bin/mem`, else the console script that sits next
    to the running interpreter, else the bare name."""
    root = plugin_root()
    if root is not None:
        return str(root / "bin" / "mem")
    if WINDOWS:
        beside = executables.find_in(Path(sys.executable).parent, "mem") or executables.find_in(
            Path(sys.executable).parent / "Scripts", "mem"
        )
    else:
        # POSIX: a file named exactly `mem`, whatever its mode
        beside = Path(sys.executable).parent / "mem"
        beside = beside if beside.is_file() else None
    return str(beside) if beside else executables.resolve("mem") or "mem"
