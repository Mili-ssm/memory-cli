"""Every start of `mem-settle` reaches the Rust binary, which defers to the Python entry (Task 14 R0).

A start site runs `<python> -P -m memory_cli --bin mem-settle ARGS` (`resources.mem_command`); with the binary beside
that interpreter `__main__` hands the start to it, and the binary runs the same Python entry again with
`MEM_IMPL=python`, so nothing loops and nothing a caller sees changes. Each case builds a small installation (a venv with
the engine on `PYTHONPATH`, the binary and a `mem-py` beside the interpreter), starts `mem-settle status` from one
start site and compares its outcome with the same start under `MEM_IMPL=python`, which no binary can reach. The
interpreter the binary defers to is a logging wrapper (the `mem-py` shebang names it), so the log proves the start
went through the binary, with `MEM_IMPL=python` set. Unix only: the fixture needs a venv with symlinks and `sh`; the
decision to hand over is also tested without processes (`tests/core/test_sibling_binary.py`)."""

from __future__ import annotations

import os
import shutil
import subprocess
import sysconfig
import venv
from pathlib import Path
from typing import NamedTuple

import memory_cli
import pytest
from support import process_mode
from support.isolation import child_basics

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(os.name == "nt", reason="the fixture installation needs symlinks and sh"),
]

TIMEOUT = 120
NO_STORE = (
    2  # `mem-settle status` without a store: a fixed message on stderr, nothing else to set up
)
REFUSED = 78  # `MEM_REQUIRE_PROTOCOL` names a revision `mem` does not speak
SITES = {
    "settle.state.BIN": (
        "import subprocess, sys\n"
        "from memory_cli.core import resources\n"
        "from memory_cli.settle import state\n"
        "done = subprocess.run([*state.BIN, 'status'], env=resources.child_env(None),\n"
        "                      capture_output=True, text=True, check=False)\n"
        "sys.stdout.write(f'{done.returncode}|{done.stdout}|{done.stderr}')\n"
    ),
    "hooks.detached.spawn": (
        "import os, sys\n"
        "from memory_cli.hooks import detached\n"
        "sys.stdout.write(str(detached.spawn('mem-settle', ['status'], os.environ).wait()))\n"
    ),
    "hooks.session_end._start": (
        "import sys\n"
        "from memory_cli.hooks import session_end\n"
        "child = session_end._start('mem-settle', ['status'], '')\n"
        "sys.stdout.write(str(child.wait() if child else 'not started'))\n"
    ),
}


class Install(NamedTuple):
    root: Path
    python: Path
    log: Path
    env: dict[str, str]

    @property
    def bin(self) -> Path:
        return self.python.parent


@pytest.fixture(scope="module")
def stub(tmp_path_factory) -> Path:
    try:
        built = process_mode._build_rust_binaries()["mem-settle"]
        private = tmp_path_factory.mktemp("settle-stub") / built.name
        shutil.copy2(built, private)  # a private copy per worker: a relink unlinks the shared path
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        pytest.skip(f"the Rust binary is not available: {exc}")
    return private


def make_install(root: Path) -> Install:
    """A venv holding no packages, the engine reached through `PYTHONPATH`, and `mem-py` whose shebang names a wrapper
    that logs how it was called (`MEM_IMPL|arguments`) and runs the venv's Python."""
    venv.EnvBuilder(with_pip=False, symlinks=True).create(root)
    bin_dir = root / "bin"
    log = root / "calls.log"
    wrapper = bin_dir / "python-logged"
    wrapper.write_text(
        f'#!/bin/sh\nprintf \'%s|%s\\n\' "$MEM_IMPL" "$*" >> "{log}"\nexec "{bin_dir / "python"}" "$@"\n',
        encoding="utf-8",
        newline="\n",
    )
    launcher = bin_dir / "mem-py"
    launcher.write_text(f"#!{wrapper}\n", encoding="utf-8", newline="\n")
    for script in (wrapper, launcher):
        script.chmod(0o755)
    home = root / "home"
    home.mkdir()
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "share"),
        "XDG_STATE_HOME": str(home / "state"),
        "PYTHONPATH": os.pathsep.join([
            str(Path(memory_cli.__file__).resolve().parents[1]),
            sysconfig.get_path("purelib"),
        ]),
    }
    return Install(root, bin_dir / "python", log, env)


def place_stub(install: Install, stub: Path) -> None:
    shutil.copy2(stub, install.bin / "mem-settle")


def run(install: Install, argv: list[str | Path], **env: str) -> tuple[int, str, str]:
    done = subprocess.run(
        [str(a) for a in argv],
        env={**install.env, **env},
        capture_output=True,
        text=True,
        check=False,
        timeout=TIMEOUT,
        cwd=install.root,
    )
    return done.returncode, done.stdout, done.stderr


def entry(install: Install, *args: str) -> list[str | Path]:
    return [install.python, "-P", "-m", "memory_cli", "--bin", "mem-settle", *args]


def calls(install: Install) -> list[str]:
    return install.log.read_text(encoding="utf-8").splitlines() if install.log.exists() else []


@pytest.mark.parametrize("site", SITES)
def test_a_start_site_reaches_the_binary_and_ends_as_python_alone(tmp_path, stub, site):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, [install.python, "-c", SITES[site]], MEM_IMPL="python")
    assert calls(install) == []  # `MEM_IMPL=python`: no binary in the way
    routed = run(install, [install.python, "-c", SITES[site]])
    assert routed == alone
    assert routed[1].startswith(str(NO_STORE)), (
        routed
    )  # the Python entry ran, not an error of the chain
    assert calls(install) == ["python|-P -m memory_cli --bin mem-settle status"]


@pytest.mark.parametrize(
    ("args", "env"),
    [
        (["status"], {}),
        (["ack"], {}),
        (
            ["run", "--minutes=0", "--store", "a b"],
            {},
        ),  # `=` value, a space: the argv crosses unchanged
        (["--self-check"], {}),
        (
            ["status"],
            {"MEM_REQUIRE_PROTOCOL": "999"},
        ),  # Python refuses it: the binary does not decide
        (["status"], {"MEM_REQUIRE_PROTOCOL": "2"}),
    ],
)
def test_the_binary_ends_as_the_python_entry_for_any_argv(tmp_path, stub, args, env):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, entry(install, *args), MEM_IMPL="python", **env)
    through = run(install, entry(install, *args), **env)
    assert through == alone
    assert calls(install) == ["python|-P -m memory_cli --bin mem-settle " + " ".join(args)]


def test_the_binary_alone_defers_the_way_a_start_does(tmp_path, stub):
    """Started by name, as the plugin's launcher does: the binary reads the interpreter off the `mem-py` beside it."""
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, entry(install, "status"), MEM_IMPL="python")
    started = run(install, [install.bin / "mem-settle", "status"])
    assert started == alone
    assert started[0] == NO_STORE
    assert calls(install) == ["python|-P -m memory_cli --bin mem-settle status"]


def test_the_protocol_refusal_is_pythons(tmp_path, stub):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    code, _, err = run(install, [install.bin / "mem-settle", "status"], MEM_REQUIRE_PROTOCOL="999")
    assert code == REFUSED
    assert "the plugin needs 999" in err


def test_mem_impl_python_runs_the_python_entry_even_with_a_binary_beside(tmp_path, stub):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    code, _, err = run(install, entry(install, "status"), MEM_IMPL="python")
    assert (code, err.startswith("mem-settle: no store")) == (NO_STORE, True)
    assert calls(install) == []


def test_without_a_binary_beside_the_interpreter_python_runs_as_before(tmp_path):
    """An editable install ships no binary: the start runs the Python entry directly."""
    install = make_install(tmp_path / "install")
    code, _, err = run(install, entry(install, "status"))
    assert (code, err.startswith("mem-settle: no store")) == (NO_STORE, True)
    assert calls(install) == []


def test_a_fake_binary_beside_the_interpreter_gets_the_argv_and_ends_the_start(tmp_path):
    install = make_install(tmp_path / "install")
    fake = install.bin / "mem-settle"
    fake.write_text(
        f'#!/bin/sh\nprintf \'%s|%s\\n\' "$MEM_IMPL" "$*" >> "{install.log}"\nexit 7\n',
        encoding="utf-8",
        newline="\n",
    )
    fake.chmod(0o755)
    code, out, _ = run(install, entry(install, "run", "--minutes", "0"))
    assert (code, out) == (7, "")
    assert calls(install) == ["|run --minutes 0"]
