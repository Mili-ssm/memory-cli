"""`resources.sibling_binary`: the native binary of an entry that `python -m memory_cli --bin NAME` hands over to."""

import os
import sys

import pytest
from memory_cli.core import resources
from support import hatch_binaries

BINARY = "mem-settle.exe" if sys.platform == "win32" else "mem-settle"


def _installation(tmp_path, *, binary=True, mode=0o755):
    scripts = tmp_path / "scripts"
    scripts.mkdir()
    python = scripts / "python"
    python.write_text("", encoding="utf-8")
    if binary:
        (scripts / BINARY).write_text("", encoding="utf-8")
        (scripts / BINARY).chmod(mode)
    return scripts, str(python)


def test_the_binary_beside_the_interpreter_is_the_one(tmp_path):
    scripts, python = _installation(tmp_path)
    assert resources.sibling_binary("mem-settle", python, {}) == scripts / BINARY


def test_no_binary_beside_the_interpreter_is_none(tmp_path):
    _, python = _installation(tmp_path, binary=False)
    assert resources.sibling_binary("mem-settle", python, {}) is None


def test_the_path_is_never_searched(tmp_path):
    elsewhere = tmp_path / "elsewhere"
    elsewhere.mkdir()
    (elsewhere / BINARY).write_text("", encoding="utf-8")
    (elsewhere / BINARY).chmod(0o755)
    own = tmp_path / "own"
    own.mkdir()
    env = {"PATH": str(elsewhere)}
    assert resources.sibling_binary("mem-settle", str(own / "python"), env) is None


def test_mem_impl_python_forces_the_python_entry(tmp_path):
    _, python = _installation(tmp_path)
    assert resources.sibling_binary("mem-settle", python, {"MEM_IMPL": "python"}) is None


@pytest.mark.parametrize("value", ["rust", "python-process", ""])
def test_any_other_mem_impl_leaves_the_binary(tmp_path, value):
    scripts, python = _installation(tmp_path)
    assert resources.sibling_binary("mem-settle", python, {"MEM_IMPL": value}) == scripts / BINARY


@pytest.mark.skipif(sys.platform == "win32", reason="Windows has no execute bit")
def test_a_file_that_cannot_run_is_not_a_binary(tmp_path):
    _, python = _installation(tmp_path, mode=0o644)
    assert resources.sibling_binary("mem-settle", python, {}) is None
    assert not os.access(tmp_path / "scripts" / BINARY, os.X_OK)


def test_an_entry_without_a_native_binary_is_never_handed_over(tmp_path):
    """`mem-corroborate` has a console-script launcher beside the interpreter (an `.exe` trampoline on Windows), not a binary."""
    scripts, python = _installation(tmp_path)
    launcher = scripts / ("mem-corroborate.exe" if sys.platform == "win32" else "mem-corroborate")
    launcher.write_text("", encoding="utf-8")
    launcher.chmod(0o755)
    assert resources.sibling_binary("mem-corroborate", python, {}) is None


def test_the_native_entries_are_the_binaries_the_wheel_ships():
    assert set(hatch_binaries.read()) - {"mem"} == resources.NATIVE_ENTRIES
