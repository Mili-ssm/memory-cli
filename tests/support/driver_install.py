"""A small installation for the driver binaries (`mem-settle`): a venv whose scripts folder holds the binary and the
`python` it defers to, as a real install has them, on every system (a venv with symlinks on POSIX, a copied launcher
on Windows).

The venv holds no packages: a `.pth` file lays the dependencies of the test environment and the engine on its
`sys.path`, and another logs every Python start (`MEM_IMPL` and `sys.orig_argv`, one JSON line each) to `log`, which
`starts` reads."""

import json
import os
import sysconfig
import venv
from pathlib import Path

import memory_cli

PREFIX = ["-P", "-m", "memory_cli"]  # what `resources.mem_command` starts, before `--bin NAME ARGS`
EXE = ".exe" if os.name == "nt" else ""


def _site_packages(root: Path) -> Path:
    where = {"base": str(root), "platbase": str(root)}
    return Path(sysconfig.get_path("purelib", scheme="venv", vars=where))


def forbid_python_entry(root: Path, module: str) -> None:
    """In the venv at `root`, a start that is not `MEM_IMPL=python` cannot import the Python entry `module`: a start
    the binary did not take over then fails, which the start log cannot tell apart (one line either way)."""
    block = (
        "import os, sys; os.environ.get('MEM_IMPL') != 'python' and sys.modules.__setitem__("
        + repr(f"memory_cli.entry.{module}")
        + ", None)"
    )
    (_site_packages(root) / "_driver_forbid.pth").write_text(block + "\n", encoding="utf-8")


def create(root: Path, log: Path) -> Path:
    """Creates the venv at `root` and returns its scripts folder."""
    venv.EnvBuilder(with_pip=False, symlinks=os.name != "nt").create(root)
    site = _site_packages(root)
    outer = {sysconfig.get_path("purelib"), sysconfig.get_path("platlib")}
    engine = Path(memory_cli.__file__).resolve().parents[1]
    (site / "_driver_outer.pth").write_text(
        "\n".join([*sorted(outer), str(engine)]) + "\n", encoding="utf-8"
    )
    # `site` runs a venv's `.pth` files twice on some Pythons (3.12: `venv()`, then `addsitepackages()`), so a flag
    # on `sys` keeps it to one line per start; a `.pth` line that runs code must be a single line
    record = (
        "import os, sys, json; not hasattr(sys, '_driver_logged') and (setattr(sys, '_driver_logged', 1)"
        " or open(" + json.dumps(str(log)) + ", 'a', encoding='utf-8')"
        ".write(json.dumps([os.environ.get('MEM_IMPL', ''), sys.orig_argv[1:]]) + '\\n'))"
    )
    (site / "_driver_log.pth").write_text(record + "\n", encoding="utf-8")
    return root / ("Scripts" if os.name == "nt" else "bin")


def python_in(scripts: Path) -> Path:
    return scripts / f"python{EXE}"


def starts(log: Path) -> list[tuple[str, list[str]]]:
    """The Python starts of the engine (`-P -m memory_cli ...`) in `log`, as (`MEM_IMPL`, arguments after `python`)."""
    if not log.exists():
        return []
    found = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
    return [(impl, argv) for impl, argv in found if argv[:3] == PREFIX]
