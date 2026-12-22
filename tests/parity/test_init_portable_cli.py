"""Differential test of the native `mem init` on every system, Windows included: a lone binary (no `mem-py` beside it)
against the Python launcher. `test_init_cli.py` holds the POSIX-only cases, whose installation is made of symlinks."""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import Call, Machine, compare, init_project, pinned_env

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("init-portable"))
    # `~` and the default folders of Windows stay inside the machine, not in the runner's profile
    home = machine.root / "home"
    machine.env = pinned_env(machine) | {
        "USERPROFILE": str(home),
        "APPDATA": str(home / "config"),
        "LOCALAPPDATA": str(home / "local"),
    }
    init_project(machine)
    return machine


def stray(work: Path) -> None:
    (work / "home" / "full").mkdir()
    (work / "home" / "full" / "stray.txt").write_text("x\n", encoding="utf-8", newline="\n")


@pytest.mark.parametrize(
    "folder", ["~/fresh", "rel//deep/./store/", "~"], ids=["home", "relative", "bare-home"]
)
def test_the_binary_makes_the_store_python_makes(folder, lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["init", folder])])


def test_the_binary_refuses_the_folder_python_refuses(lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(["init", "~/full"])], stray)
    assert (code, out) == (2, "")
