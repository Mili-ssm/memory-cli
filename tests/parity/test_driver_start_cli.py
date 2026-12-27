"""Every start of a driver binary reaches Rust, which answers natively and hands to Python only what it must (the
same layout as `test_settle_stub_cli.py`).

A start site runs `<python> -P -m memory_cli --bin NAME ARGS`; with the binary beside that interpreter `__main__`
hands the start to it. The installation logs every Python start (`MEM_IMPL` and arguments): a routed start shows the
one start that handed over and no Python driver after it, a `MEM_IMPL=python` start shows the Python driver itself,
and the two end the same. The binary started with `MEM_IMPL=python` hands the argv to Python unchanged."""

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

# each driver's refused call: exit 2 and one line, with nothing to set up
NO_STORE = {
    "mem-auto": ["status", "--store", "nowhere"],
    "mem-integrate": ["status", "--store", "nowhere"],
    "mem-research": ["a question", "--store", "nowhere"],
    "mem-synthesize": ["--topic", "a", "--store", "nowhere"],
}
BAD_VALUE = {
    "mem-auto": ["--runner", "x"],
    "mem-integrate": ["--runner", "x"],
    "mem-research": ["--depth", "x"],
    "mem-synthesize": ["--budget", "x"],
}
CASES = ("a refused store", "a usage error", "help")
STARTS = [(name, case) for name in NO_STORE for case in CASES]
IDS = [f"{name}-{case}" for name, case in STARTS]


def args_of(name: str, case: str) -> list[str]:
    return {
        "a refused store": NO_STORE[name],
        "a usage error": BAD_VALUE[name],
        "help": ["--help"],
    }[case]


def entry_args(name: str) -> list[str]:
    return [*driver_install.PREFIX, "--bin", name]


def said_by(name: str, case: str, run_result: tuple[int, str, str]) -> str | None:
    """`python` or `rust` by the wording of `case`'s usage text (argparse prints `usage: NAME [-h] ...`, clap
    `Usage: NAME ...`); None for a case with the same words in both. A routed start leaves one logged Python start
    whether the binary or Python answered it, so the log alone cannot say."""
    if case == "a refused store":
        return None
    python_words = f"usage: {name}"
    rust_words = "try '--help'" if case == "a usage error" else f"Usage: {name} [OPTIONS]"
    text = run_result[1] + run_result[2]
    assert (python_words in text) != (rust_words in text), text
    return "python" if python_words in text else "rust"


class Install(NamedTuple):
    bin: Path
    log: Path
    env: dict[str, str]
    root: Path

    def starts(self, name: str) -> list[tuple[str, list[str]]]:
        prefix = entry_args(name)
        return [(i, a) for i, a in driver_install.starts(self.log) if a[: len(prefix)] == prefix]


@pytest.fixture(scope="module")
def binaries(tmp_path_factory) -> dict[str, Path]:
    try:
        built = process_mode._build_rust_binaries()  # pyright: ignore[reportPrivateUsage]
        private = tmp_path_factory.mktemp("driver-start")
        found = {
            name: private / built[name].name
            for name in (*NO_STORE, "mem", "mem-capture", "mem-corroborate")
        }
        for name, copy in found.items():
            shutil.copy2(built[name], copy)
    except (OSError, subprocess.CalledProcessError, RuntimeError, KeyError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binaries are not available: {exc}")
    return found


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


def entry(install: Install, name: str, *args: str) -> list[str | Path]:
    return [driver_install.python_in(install.bin), *entry_args(name)[:3], "--bin", name, *args]


@pytest.mark.parametrize(("name", "case"), STARTS, ids=IDS)
def test_a_routed_start_runs_rust_and_no_python_driver(tmp_path, binaries, name, case):
    """Under `MEM_IMPL=python` the Python driver is the second start; routed, there is only the one that handed over.
    The outcome is the same in meaning: the exit code, the stream, and the named value."""
    install = make_install(tmp_path / "install", binaries[name])
    args = args_of(name, case)
    python = run(install, entry(install, name, *args), MEM_IMPL="python")
    assert install.starts(name) == [("python", [*entry_args(name), *args])]
    install.log.unlink()
    routed = run(install, entry(install, name, *args))
    assert install.starts(name) == [("", [*entry_args(name), *args])], (
        "a Python driver ran after the hand-over"
    )
    assert said_by(name, case, python) in {None, "python"} and said_by(name, case, routed) in {
        None,
        "rust",
    }
    assert routed[0] == python[0] and bool(routed[1]) == bool(python[1])
    assert bool(routed[2]) == bool(python[2])
    if case == "a refused store":
        assert routed[0] == 2 and "store at" in routed[2] and "nowhere" in routed[2]


@pytest.mark.parametrize(("name", "case"), STARTS, ids=IDS)
def test_the_binary_with_mem_impl_python_hands_the_argv_to_python(tmp_path, binaries, name, case):
    """The one form the binary leaves to Python on purpose: the argv reaches the Python entry word for word."""
    install = make_install(tmp_path / "install", binaries[name])
    args = args_of(name, case)
    python = run(install, entry(install, name, *args), MEM_IMPL="python")
    install.log.unlink()
    through = run(install, [install.bin / binaries[name].name, *args], MEM_IMPL="python")
    assert through == python and said_by(name, case, through) in {None, "python"}
    assert install.starts(name) == [("python", [*entry_args(name), *args])]


CAPTURE = "mem-capture"
# each command of the capture that needs nothing set up: a hook's two, the owner's two and a `run` with no transcript
CAPTURE_COMMANDS = {
    "run": ["run", "--transcript", "nowhere", "--out", "out.json"],
    "auto": ["auto", "--trigger", "session-end"],
    "pre-compact": ["auto", "--trigger", "pre-compact"],
    "sweep": ["sweep"],
    "exclude": ["exclude", "--transcript", "nowhere"],
    "ack": ["ack"],
}


@pytest.mark.parametrize("command", CAPTURE_COMMANDS)
def test_each_capture_command_starts_rust_and_no_python_driver(tmp_path, binaries, command):
    install = make_install(tmp_path / "install", binaries[CAPTURE])
    driver_install.forbid_python_entry(install.root, "capture")
    args = CAPTURE_COMMANDS[command]
    option = {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true", "MEM_CAPTURE_DELAY": "0"}
    routed = run(install, entry(install, CAPTURE, *args), **option)
    assert install.starts(CAPTURE) == [("", [*entry_args(CAPTURE), *args])]
    install.log.unlink()
    python = run(install, entry(install, CAPTURE, *args), MEM_IMPL="python", **option)
    assert install.starts(CAPTURE) == [("python", [*entry_args(CAPTURE), *args])]
    assert routed[0] == python[0] and bool(routed[1]) == bool(python[1])
    assert bool(routed[2]) == bool(python[2]) and "Traceback" not in routed[2]


CORROBORATE = "mem-corroborate"
# every command of the pass, in a form that needs nothing set up and can start no model session
CORROBORATE_COMMANDS = {
    "run": ["run", "--claude", "nowhere"],
    "fill": ["fill"],
    "reword": ["reword", "--every"],
    "digest": ["digest", "--claude", "nowhere"],
    "auto": ["auto", "--claude", "nowhere"],
    "undo": ["undo", "none"],
    "status": ["status"],
    "ack": ["ack"],
    "self-check": ["--self-check"],
}


@pytest.mark.parametrize("command", CORROBORATE_COMMANDS)
def test_each_corroborate_command_starts_rust_and_no_python_driver(tmp_path, binaries, command):
    install = make_install(tmp_path / "install", binaries[CORROBORATE])
    driver_install.forbid_python_entry(install.root, "corroborate")
    if command == "self-check":  # it asks about the `mem` an installation has beside the driver
        shutil.copy2(binaries["mem"], install.bin / binaries["mem"].name)
    args = CORROBORATE_COMMANDS[command]
    option = {"CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true"}
    routed = run(install, entry(install, CORROBORATE, *args), **option)
    assert install.starts(CORROBORATE) == [("", [*entry_args(CORROBORATE), *args])]
    install.log.unlink()
    python = run(install, entry(install, CORROBORATE, *args), MEM_IMPL="python", **option)
    assert install.starts(CORROBORATE) == [("python", [*entry_args(CORROBORATE), *args])]
    assert routed[0] == python[0] and bool(routed[1]) == bool(python[1]), (routed, python)
    assert bool(routed[2]) == bool(python[2]) and "Traceback" not in routed[2], (routed, python)
