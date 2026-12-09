"""Every start of `mem-settle` reaches the Rust binary, which defers to the Python entry (Task 14 R0).

A start site runs `<python> -P -m memory_cli --bin mem-settle ARGS` (`resources.mem_command`); with the binary beside
that interpreter `__main__` hands the start to it, and the binary runs the same Python entry again with
`MEM_IMPL=python`, so nothing loops and nothing a caller sees changes. Each case builds a small installation
(`support.driver_install`: a venv holding the binary beside its `python`, the engine on its `sys.path`), starts
`mem-settle status` from one start site and compares its outcome with the same start under `MEM_IMPL=python`, which
no binary can reach. The venv logs every Python start (`MEM_IMPL` and arguments), so the log proves the start went
through the binary: the first Python (no `MEM_IMPL`) handed over, and the binary started the second with
`MEM_IMPL=python`. The decision to hand over is also tested without processes (`tests/core/test_sibling_binary.py`).
Runs on every system; only the fake binary needs a POSIX script."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from typing import TYPE_CHECKING, NamedTuple

import pytest
from memory_cli.core.platform import executables
from support import driver_install, process_mode
from support.isolation import child_basics

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

TIMEOUT = 120
NO_STORE = (
    2  # `mem-settle status` without a store: a fixed message on stderr, nothing else to set up
)
REFUSED = 78  # `MEM_REQUIRE_PROTOCOL` names a revision `mem` does not speak
# the child of a start site, with its output kept (a start site discards it) and printed as `code|stdout|stderr`
CAPTURE = (
    "import subprocess, sys\n"
    "from memory_cli.core.platform import processes\n"
    "real = processes.popen_detached\n"
    "processes.popen_detached = lambda cmd, **kw: real(\n"
    "    cmd, **{**kw, 'stdout': subprocess.PIPE, 'stderr': subprocess.PIPE})\n"
    "def show(child):\n"
    "    out, err = child.communicate()\n"
    "    text = lambda data: data.decode('utf-8').replace('\\r\\n', '\\n')\n"
    "    sys.stdout.write(f'{child.returncode}|{text(out)}|{text(err)}')\n"
)
SITES = {
    "settle.state.BIN": (
        "import subprocess, sys\n"
        "from memory_cli.core import resources\n"
        "from memory_cli.settle import state\n"
        "done = subprocess.run([*state.BIN, 'status', '--store=nowhere'], env=resources.child_env(None),\n"
        "                      capture_output=True, text=True, check=False)\n"
        "sys.stdout.write(f'{done.returncode}|{done.stdout}|{done.stderr}')\n"
    ),
    "hooks.detached.spawn": (
        CAPTURE + "import os\n"
        "from memory_cli.hooks import detached\n"
        "show(detached.spawn('mem-settle', ['status', '--store=nowhere'], os.environ))\n"
    ),
    "hooks.session_end._start": (
        CAPTURE + "from memory_cli.hooks import session_end\n"
        "child = session_end._start('mem-settle', ['status', '--store=nowhere'], '')\n"
        "show(child) if child else sys.stdout.write('not started')\n"
    ),
}
# `status` and `ack` run natively (Task 14 R2); an `=` value is read by Python alone, so these argv still cross
PROBE = ["status", "--store=nowhere"]
ENTRY = [*driver_install.PREFIX, "--bin", "mem-settle"]


class Install(NamedTuple):
    root: Path
    bin: Path
    log: Path
    env: dict[str, str]

    @property
    def python(self) -> Path:
        return driver_install.python_in(self.bin)

    @property
    def starts(self) -> list[tuple[str, list[str]]]:
        """The starts of `mem-settle` itself (`--self-check` starts other entries of the engine)."""
        return [(i, a) for i, a in driver_install.starts(self.log) if a[: len(ENTRY)] == ENTRY]


@pytest.fixture(scope="module")
def stub(tmp_path_factory) -> Path:
    try:
        built = process_mode._build_rust_binaries()["mem-settle"]
        private = tmp_path_factory.mktemp("settle-stub") / built.name
        shutil.copy2(built, private)  # a private copy per worker: a relink unlinks the shared path
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise  # the run that proves the binaries must not pass without one
        pytest.skip(f"the Rust binary is not available: {exc}")
    return private


def make_install(root: Path) -> Install:
    """A venv holding the binaries' `python` and no packages, the engine reached through its `.pth`, and on POSIX a
    `mem-py` whose shebang names that `python` (the binary reads it there; Windows keeps the `python` beside it)."""
    log = root.parent / f"{root.name}-starts.log"
    scripts = driver_install.create(root, log)
    if os.name != "nt":
        launcher = scripts / "mem-py"
        launcher.write_text(f"#!{scripts / 'python'}\n", encoding="utf-8", newline="\n")
        launcher.chmod(0o755)
    home = root / "home"
    home.mkdir()
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(home),
        "USERPROFILE": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "share"),
        "XDG_STATE_HOME": str(home / "state"),
        "APPDATA": str(home / "appdata"),
        "LOCALAPPDATA": str(home / "localappdata"),
    }
    return Install(root, scripts, log, env)


def place_stub(install: Install, stub: Path) -> None:
    shutil.copy2(stub, install.bin / stub.name)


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
    return [install.python, *ENTRY[:3], "--bin", "mem-settle", *args]


def forget(install: Install) -> None:
    install.log.unlink(missing_ok=True)


@pytest.mark.parametrize("site", SITES)
def test_a_start_site_reaches_the_binary_and_ends_as_python_alone(tmp_path, stub, site):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, [install.python, "-c", SITES[site]], MEM_IMPL="python")
    assert install.starts == [
        ("python", [*ENTRY, *PROBE])
    ]  # `MEM_IMPL=python`: no binary in the way
    forget(install)
    routed = run(install, [install.python, "-c", SITES[site]])
    assert routed == alone
    # the Python entry ran, not an error of the chain
    assert routed[1].startswith(f"{NO_STORE}|") and "mem-settle: no store" in routed[1], routed
    assert install.starts == [("", [*ENTRY, *PROBE]), ("python", [*ENTRY, *PROBE])]


@pytest.mark.parametrize(
    ("args", "env"),
    [
        (PROBE, {}),
        (["ack", "--store=nowhere"], {}),
        (
            ["run", "--minutes=0", "--store", "a b"],
            {},
        ),  # `=` value, a space: the argv crosses unchanged
        (["--self-check"], {}),
        (
            PROBE,
            {"MEM_REQUIRE_PROTOCOL": "999"},
        ),  # Python refuses it: the binary does not decide
        (PROBE, {"MEM_REQUIRE_PROTOCOL": "2"}),
    ],
)
def test_the_binary_ends_as_the_python_entry_for_any_argv(tmp_path, stub, args, env):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, entry(install, *args), MEM_IMPL="python", **env)
    forget(install)
    through = run(install, entry(install, *args), **env)
    assert through == alone
    # the argv reaches the Python entry word for word (`--store "a b"` stays one argument)
    assert install.starts == [("", [*ENTRY, *args]), ("python", [*ENTRY, *args])]


def test_the_binary_alone_defers_the_way_a_start_does(tmp_path, stub):
    """Started by name, as the plugin's launcher does: the binary finds the interpreter of its installation."""
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    alone = run(install, entry(install, *PROBE), MEM_IMPL="python")
    forget(install)
    started = run(install, [install.bin / stub.name, *PROBE])
    assert started == alone
    assert started[0] == NO_STORE
    assert install.starts == [("python", [*ENTRY, *PROBE])]


def test_the_protocol_refusal_is_pythons(tmp_path, stub):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    code, _, err = run(install, [install.bin / stub.name, "status"], MEM_REQUIRE_PROTOCOL="999")
    assert code == REFUSED
    assert "the plugin needs 999" in err


def test_the_binary_that_cannot_find_a_python_says_so_by_its_name(tmp_path, stub):
    """No interpreter beside it (nor a `mem-py`): the error names `mem-settle`, not `mem`."""
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(stub, lone / stub.name)
    code, out, err = run(make_install(tmp_path / "install"), [lone / stub.name, *PROBE])
    assert (code, out) == (1, "")
    assert err == "mem-settle: cannot find the Python of this installation\n"


def test_mem_impl_python_runs_the_python_entry_even_with_a_binary_beside(tmp_path, stub):
    install = make_install(tmp_path / "install")
    place_stub(install, stub)
    code, _, err = run(install, entry(install, "status"), MEM_IMPL="python")
    assert (code, err.startswith("mem-settle: no store")) == (NO_STORE, True)
    assert len(install.starts) == 1  # a handed-over start would log the binary's child too


def test_without_a_binary_beside_the_interpreter_python_runs_as_before(tmp_path):
    """An editable install ships no binary: the start runs the Python entry directly."""
    install = make_install(tmp_path / "install")
    code, _, err = run(install, entry(install, "status"))
    assert (code, err.startswith("mem-settle: no store")) == (NO_STORE, True)
    assert install.starts == [("", [*ENTRY, "status"])]


@pytest.mark.skipif(
    os.name == "nt", reason="a fake binary is a script, and Windows hands over only to an .exe"
)
def test_a_fake_binary_beside_the_interpreter_gets_the_argv_and_ends_the_start(tmp_path):
    install = make_install(tmp_path / "install")
    seen = install.root / "fake.log"
    source = (
        "import json, os, sys\n"
        f"open({json.dumps(str(seen))}, 'w').write(json.dumps([os.environ.get('MEM_IMPL', ''), sys.argv[1:]]))\n"
        "sys.exit(7)\n"
    )
    executables.write_python_launcher(install.bin, "mem-settle", source)
    code, out, _ = run(install, entry(install, "run", "--minutes", "0"))
    assert (code, out) == (7, "")
    assert json.loads(seen.read_text(encoding="utf-8")) == ["", ["run", "--minutes", "0"]]
    # the start is handed over before the entry is imported: it would only be paid for, then started again
    argv = [install.python, "-X", "importtime", *ENTRY[:3], "--bin", "mem-settle", "status"]
    code, _, err = run(install, argv)
    assert code == 7
    assert "memory_cli.core.resources" in err
    assert "memory_cli.entry" not in err
