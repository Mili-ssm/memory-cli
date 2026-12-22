"""Every start of `mem-synthesize` reaches the Rust binary, which answers natively and hands to Python only what it
must (S2 flip; the same layout as `test_settle_stub_cli.py`).

A start site runs `<python> -P -m memory_cli --bin mem-synthesize ARGS`; with the binary beside that interpreter
`__main__` hands the start to it. The installation logs every Python start (`MEM_IMPL` and arguments): a routed start
shows the one start that handed over and no Python driver after it, a `MEM_IMPL=python` start shows the Python driver
itself, and the two end the same. The binary started with `MEM_IMPL=python` hands the argv to Python unchanged."""

from __future__ import annotations

import os
import shutil
import subprocess
from typing import TYPE_CHECKING, NamedTuple

import pytest
from parity.write_cli_world import write_launcher
from support import driver_install, process_mode
from support.isolation import child_basics

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

ENTRY = [*driver_install.PREFIX, "--bin", "mem-synthesize"]
NO_STORE = ["--topic", "a", "--store", "nowhere"]  # exit 2 and one line: nothing to set up
CASES = {"a refused store": NO_STORE, "a usage error": ["--budget", "x"], "help": ["--help"]}
# What tells the two implementations apart: argparse prints `usage: mem-synthesize [-h] ...`, clap `Usage: ... [OPTIONS]`.
# A routed start leaves one logged Python start whether the binary or Python answered it, so the log alone cannot say.
WORDING = {
    "a usage error": ("python", "usage: mem-synthesize", "rust", "try '--help'"),
    "help": ("python", "usage: mem-synthesize", "rust", "Usage: mem-synthesize [OPTIONS]"),
}


def said_by(case: str, run_result: tuple[int, str, str]) -> str | None:
    """`python` or `rust` by the wording of `case`'s usage text; None for a case with the same words in both."""
    if case not in WORDING:
        return None
    python, python_words, rust, rust_words = WORDING[case]
    text = run_result[1] + run_result[2]
    assert (python_words in text) != (rust_words in text), text
    return python if python_words in text else rust


class Install(NamedTuple):
    bin: Path
    log: Path
    env: dict[str, str]
    root: Path

    def starts(self) -> list[tuple[str, list[str]]]:
        return [(i, a) for i, a in driver_install.starts(self.log) if a[: len(ENTRY)] == ENTRY]


@pytest.fixture(scope="module")
def binary(tmp_path_factory) -> Path:
    try:
        built = process_mode._build_rust_binaries()["mem-synthesize"]  # pyright: ignore[reportPrivateUsage]
        private = tmp_path_factory.mktemp("synthesize-start") / built.name
        shutil.copy2(built, private)
    except (OSError, subprocess.CalledProcessError, RuntimeError, KeyError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary is not available: {exc}")
    return private


def make_install(root: Path, binary: Path) -> Install:
    log = root.parent / f"{root.name}-starts.log"
    scripts = driver_install.create(root, log)
    if os.name != "nt":
        write_launcher(scripts / "mem-py", f"#!{scripts / 'python'}\n")
    home = root / "home"
    home.mkdir()
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "USERPROFILE": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "share"),
        "APPDATA": str(home / "appdata"),
        "LOCALAPPDATA": str(home / "localappdata"),
    }
    shutil.copy2(binary, scripts / binary.name)
    return Install(scripts, log, env, root)


def run(install: Install, argv: list[str | Path], **env: str) -> tuple[int, str, str]:
    done = subprocess.run(
        [str(a) for a in argv],
        env={**install.env, **env},
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
        timeout=120,
        cwd=install.root,
    )
    return done.returncode, done.stdout, done.stderr


def entry(install: Install, *args: str) -> list[str | Path]:
    return [driver_install.python_in(install.bin), *ENTRY[:3], "--bin", "mem-synthesize", *args]


@pytest.mark.parametrize("case", CASES)
def test_a_routed_start_runs_rust_and_no_python_driver(tmp_path, binary, case):
    """Under `MEM_IMPL=python` the Python driver is the second start; routed, there is only the one that handed over.
    The outcome is the same in meaning: the exit code, the stream, and the named value."""
    install = make_install(tmp_path / "install", binary)
    args = CASES[case]
    python = run(install, entry(install, *args), MEM_IMPL="python")
    assert install.starts() == [("python", [*ENTRY, *args])]
    install.log.unlink()
    routed = run(install, entry(install, *args))
    assert install.starts() == [("", [*ENTRY, *args])], "a Python driver ran after the hand-over"
    assert said_by(case, python) in {None, "python"} and said_by(case, routed) in {None, "rust"}
    assert routed[0] == python[0] and bool(routed[1]) == bool(python[1])
    assert bool(routed[2]) == bool(python[2])
    if case == "a refused store":
        assert routed[0] == 2 and "no writable store at" in routed[2] and "nowhere" in routed[2]


@pytest.mark.parametrize("case", CASES)
def test_the_binary_with_mem_impl_python_hands_the_argv_to_python(tmp_path, binary, case):
    """The one form the binary leaves to Python on purpose: the argv reaches the Python entry word for word."""
    install = make_install(tmp_path / "install", binary)
    args = CASES[case]
    python = run(install, entry(install, *args), MEM_IMPL="python")
    install.log.unlink()
    through = run(install, [install.bin / binary.name, *args], MEM_IMPL="python")
    assert through == python and said_by(case, through) in {None, "python"}
    assert install.starts() == [("python", [*ENTRY, *args])]
