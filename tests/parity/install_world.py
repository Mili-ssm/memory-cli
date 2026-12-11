"""A wheel-style installation for parity tests that need the binary's installation lookup."""

from __future__ import annotations

import os
import shutil
import subprocess
from typing import TYPE_CHECKING, NamedTuple

import memory_cli
import pytest
from parity.write_cli_world import write_launcher
from support import process_mode

if TYPE_CHECKING:
    from pathlib import Path

DEFERRED = 97  # the exit code of the stub `mem-py` beside the binary
STUB_SOURCE = f"fn main() {{ std::process::exit({DEFERRED}); }}\n"


class Install(NamedTuple):
    """A wheel-style installation: POSIX `bin/{mem,mem-py,python}` over `lib/python3.99/site-packages/memory_cli`,
    Windows a venv (`Scripts/{mem,mem-py,python}.exe`, `pyvenv.cfg`, `Lib/site-packages/memory_cli`)."""

    mem: list[str]
    site: Path


def build_install(root: Path, binary: Path) -> Install:
    """`mem-py` exits 97, so a call the binary hands over shows as that exit code."""
    if os.name == "nt":
        scripts, site = root / "Scripts", root / "Lib" / "site-packages"
        scripts.mkdir(parents=True)
        (root / "pyvenv.cfg").write_text("include-system-site-packages = false\n", encoding="utf-8")
        shutil.copy2(binary, scripts / "mem.exe")
        stub = compile_stub(
            root, scripts / "python.exe"
        )  # the binary only needs the interpreter to exist
        if process_mode.handover_allowed():
            shutil.copy2(stub, scripts / "mem-py.exe")
        mem = scripts / "mem.exe"
    else:
        (root / "bin").mkdir(parents=True)
        python = root / "bin" / "python"
        python.symlink_to("/bin/sh")
        write_launcher(root / "bin" / "mem-py", f"#!{python}\nexit {DEFERRED}\n")
        shutil.copy2(binary, root / "bin" / "mem")
        site = root / "lib" / "python3.99" / "site-packages"
        mem = root / "bin" / "mem"
    shutil.copytree(
        os.path.dirname(memory_cli.__file__),
        site / "memory_cli",
        ignore=shutil.ignore_patterns("__pycache__"),
    )
    return Install([str(mem)], site)


def compile_stub(work: Path, target: Path) -> Path:
    """A real executable that exits 97 (Windows cannot run a script as `mem-py.exe`), built with the `rustc` on `PATH`."""
    rustc = shutil.which("rustc")
    if rustc is None:
        pytest.skip("no rustc to build the stub mem-py.exe")
    source = work / "stub.rs"
    source.write_text(STUB_SOURCE, encoding="utf-8")
    subprocess.run([rustc, "-o", str(target), str(source)], check=True, capture_output=True)
    return target
