"""`python -m memory_cli [--bin NAME] ARGS`, started the way the engine starts its own children."""

import os
import re
import subprocess

import pytest
from memory_cli.core import resources
from support.paths import PACKAGE

pytestmark = pytest.mark.slow

USAGE_ERROR = 2
MAIN = PACKAGE / "__main__.py"


def _mem(*args, env, cwd):
    return subprocess.run(
        [*resources.mem_command(), *args],
        env=resources.child_env(env),
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )


def _env(tmp_path, **extra):
    return {**os.environ, "XDG_DATA_HOME": str(tmp_path / "share"), **extra}


@pytest.mark.parametrize("folder", ["store", "my store"])
def test_mem_searches_the_configured_store_even_with_spaces_in_its_path(hub_root, tmp_path, folder):
    store = tmp_path / folder
    hub_root.rename(store)
    r = _mem("search", "attention", env=_env(tmp_path, MEM_STORE=str(store)), cwd=tmp_path)
    assert r.returncode == 0, r.stderr
    assert "attention" in r.stdout.lower()


def test_mem_without_a_store_says_so(tmp_path):
    r = _mem("search", "x", env=_env(tmp_path), cwd=tmp_path)
    assert r.returncode == USAGE_ERROR and r.stderr.startswith("mem: no store is set.")


def test_an_unknown_bin_name_is_rejected():
    done = subprocess.run(
        [*resources.mem_command("mem-nope")],
        env=resources.child_env(None),
        capture_output=True,
        text=True,
        check=False,
    )
    assert (done.returncode, done.stdout) == (USAGE_ERROR, "")
    assert "unknown --bin name" in done.stderr


def test_every_console_script_entry_has_a_bin_name_and_vice_versa():
    names = set(re.findall(r'name == "([^"]+)"', MAIN.read_text(encoding="utf-8")))
    pyproject = (PACKAGE.parent / "pyproject.toml").read_text(encoding="utf-8")
    scripts = set(re.findall(r'^(mem-[a-z]+) = "memory_cli', pyproject, re.MULTILINE))
    scripts.discard("mem-py")  # the launcher behind the Rust `mem`, not an entry with a bin name
    assert scripts, "no console scripts found in pyproject.toml"
    hatch = (PACKAGE.parent / "hatch_build.py").read_text(encoding="utf-8")
    [binaries] = re.findall(r"^BINARIES = \((.*?)\)", hatch, re.MULTILINE)
    driver_binaries = set(
        re.findall(r'"(mem-[a-z]+)"', binaries)
    )  # a native binary that defers to its entry
    assert driver_binaries, "no driver binaries found in hatch_build.py"
    assert names == scripts | driver_binaries


def test_a_closed_pipe_ends_quietly_with_the_sigpipe_status(tmp_path):
    reader_closed = subprocess.Popen(
        [*resources.mem_command(), "diagnostics"],
        env=resources.child_env(_env(tmp_path)),
        cwd=tmp_path,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert reader_closed.stdout
    reader_closed.stdout.close()  # `mem ... | head` after head has read its lines
    _, err = reader_closed.communicate()
    assert not err
    assert reader_closed.returncode == 141  # 128 + SIGPIPE
