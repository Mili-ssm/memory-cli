"""The Windows hand-over of `mem init` (#194): the binary answers no `init` there (`installation::install` returns
None), so Python runs every call. The rest of `init` is compared in `test_init_cli.py`, which is POSIX-only; here the
binary beside `mem-py` must equal Python, and a lone binary must refuse naming `mem-py` and leave nothing behind.
"""

from __future__ import annotations

import os

import pytest
from parity.write_cli_world import (
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(os.name != "nt", reason="the hand-over of `init` is Windows-only"),
]


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("init-handover"))
    machine.env = pinned_env(machine)
    home = machine.env["HOME"]  # Windows expands `~` from USERPROFILE: keep it inside the test root
    machine.env |= {
        "USERPROFILE": home,
        "APPDATA": f"{home}/appdata",
        "LOCALAPPDATA": f"{home}/local",
    }
    init_project(machine)
    return machine


def test_init_goes_to_python_on_windows(lone, beside, machine, tmp_path):
    calls = [Call(["init", "~/fresh"])]
    [(code, out, _)] = compare(beside, machine, tmp_path / "beside", calls)
    assert code == 0 and out.startswith("WORK")  # Python prints the folder with `\\` on Windows
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, calls)
    assert code != 0 and not out and "mem-py" in err
    assert snapshot(work) == before
