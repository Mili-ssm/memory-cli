"""Differential test of the native `mem init` against the Python launcher (Task 12g of the Rust port plan).

One machine (a project, a home, no store) is built once; each case resets a copy, runs the command through `mem-py`,
resets again and runs the Rust binary. Compared: exit code, stdout, stderr, and every file and folder of the machine
with its mode and bytes. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral
cases show that the binary writes nothing and hands the call over. Not native: `--root`, any option or second word,
an empty folder, `~user`, no folder to default to, the sandbox, protocol and clock environments.
"""

from __future__ import annotations

import os
import stat
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "notes: {description: General notes}\n"


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("init-cli"))
    machine.env = pinned_env(machine)
    init_project(machine)
    return machine


def modes(work: Path) -> dict[str, int]:
    return {
        path.relative_to(work).as_posix(): stat.S_IMODE(path.lstat().st_mode)
        for path in sorted(work.rglob("*"))
        if ".git" not in path.relative_to(work).parts
    }


def run_both(command, machine, tmp_path, args, setup=None, **env):
    """The (code, stdout, stderr) of Python and of `command`, which must be equal, with the files they leave."""
    outcomes = []
    for launcher in ([str(LAUNCHER)], command):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        results = execute(launcher, machine, work, [Call(args, env=env)])
        outcomes.append((results, snapshot(work), modes(work), work))
    (py_results, py_files, py_modes, _), (rs_results, rs_files, rs_modes, work) = outcomes
    assert rs_results == py_results
    assert rs_files == py_files
    assert rs_modes == py_modes
    return py_results[0], work


def home(work: Path) -> Path:
    return work / "home"


def with_files(**files: str) -> Callable[[Path], None]:
    """Makes each `name` (a path under the home) with its text; a name ending in `/` is a folder."""

    def setup(work: Path) -> None:
        for name, text in files.items():
            path = home(work) / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if name.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.write_text(text, encoding="utf-8", newline="\n")

    return setup


# --- what is made -------------------------------------------------------------------------------------------------


def test_a_new_folder_becomes_a_store(lone, machine, tmp_path):
    (code, out, err), work = run_both(lone, machine, tmp_path, ["init", "~/fresh"])
    assert (code, out, err) == (0, "WORK/home/fresh\n", "")
    store = home(work) / "fresh"
    assert (store / "mem-store.yaml").read_text() == "format: 1\n"
    assert (store / "topics.yaml").read_text() == TOPICS
    assert sorted(p.name for p in (store / "templates").iterdir()) == [
        "knowledge.md",
        "literature.md",
        "research.md",
        "synthesis.md",
    ]
    assert (home(work) / "config" / "agent-memory" / "forbidden-terms").is_file()


@pytest.mark.skipif(os.name == "nt", reason="modes are POSIX")
def test_the_modes_follow_the_umask_as_python_does(lone, machine, tmp_path):
    before = os.umask(0o077)
    try:
        (code, _, _), _ = run_both(lone, machine, tmp_path, ["init", "~/private/store"])
    finally:
        os.umask(before)
    assert code == 0


def test_the_default_store_is_made_without_a_folder(lone, machine, tmp_path):
    (code, out, _), _ = run_both(
        lone, machine, tmp_path, ["init"], XDG_DATA_HOME=f"{machine.root}/home/xdg"
    )
    assert (code, out) == (0, "WORK/home/xdg/agent-memory/store\n")


def test_the_default_store_under_home_when_there_is_no_data_home(lone, machine, tmp_path):
    (code, out, _), _ = run_both(lone, machine, tmp_path, ["init"], XDG_DATA_HOME="")
    assert (code, out) == (0, "WORK/home/.local/share/agent-memory/store\n")


@pytest.mark.parametrize(
    "folder",
    ["rel", "a//b/./c/", "x/../y", "./", ".", "~", "~/deep/er/store", "~//x/"],
)
def test_a_folder_is_printed_as_pathlib_prints_it(folder, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (home(work) / "proj" / "x").mkdir()

    (code, _, err), _ = run_both(lone, machine, tmp_path, ["init", folder], setup)
    assert code in {0, 2}, err


def test_what_exists_stays_when_the_folder_is_partly_made(lone, machine, tmp_path):
    setup = with_files(**{
        "new/memories/": "",
        "new/templates/x.md": "mine\n",
        "new/README.md": "readme\n",
        "new/.gitignore": "x\n",
    })
    (code, out, _), work = run_both(lone, machine, tmp_path, ["init", "~/new"], setup)
    assert (code, out) == (0, "WORK/home/new\n")
    assert (home(work) / "new" / "README.md").read_text() == "readme\n"
    assert not (home(work) / "new" / "templates" / "knowledge.md").exists()


def test_an_empty_existing_folder_becomes_a_store(lone, machine, tmp_path):
    (code, _, _), _ = run_both(
        lone, machine, tmp_path, ["init", "~/empty"], with_files(**{"empty/": ""})
    )
    assert code == 0


def test_a_store_that_has_its_marker_is_only_named(lone, machine, tmp_path):
    setup = with_files(**{"s/mem-store.yaml": "{}\n", "s/knowledge/": ""})
    (code, out, _), work = run_both(lone, machine, tmp_path, ["init", "~/s"], setup)
    assert (code, out) == (0, "WORK/home/s\n")
    assert not (home(work) / "s" / "templates").exists()


def test_an_existing_terms_list_is_kept(lone, machine, tmp_path):
    setup = with_files(**{"config/agent-memory/forbidden-terms": "mine\n"})
    _, work = run_both(lone, machine, tmp_path, ["init", "~/fresh"], setup)
    assert (home(work) / "config" / "agent-memory" / "forbidden-terms").read_text() == "mine\n"


def test_no_config_folder_means_no_terms_list(lone, machine, tmp_path):
    (code, _, _), _ = run_both(lone, machine, tmp_path, ["init", "~/fresh"], XDG_CONFIG_HOME="")
    assert code == 0


def test_a_terms_list_that_cannot_be_made_does_not_fail_the_call(lone, machine, tmp_path):
    setup = with_files(config="a file where the folder should be\n")
    (code, _, err), _ = run_both(lone, machine, tmp_path, ["init", "~/fresh"], setup)
    assert (code, err) == (0, "")


# --- what is refused ----------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    ("folder", "files"),
    [
        ("f", {"f": "text\n"}),
        ("s", {"s/stray.txt": "x\n"}),
        ("s", {"s/stray.txt": "x\n", "s/mem-store.yaml": "{}\n"}),
        ("s", {"s/knowledge/": ""}),
        ("s", {"s/research/": ""}),
        ("s", {"s/literature/": ""}),
        ("s", {"s/topics.yaml": "a: {}\n"}),
    ],
    ids=["file", "stray", "stray-with-marker", "knowledge", "research", "literature", "topics"],
)
def test_a_folder_that_cannot_be_a_store_is_refused_before_any_write(
    folder, files, lone, machine, tmp_path
):
    (code, out, err), _ = run_both(
        lone, machine, tmp_path, ["init", f"~/{folder}"], with_files(**files)
    )
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: WORK/home/{folder} ")


# --- what Python answers ------------------------------------------------------------------------------------------

DEFERRED = {
    "root": (["--root", "x", "init", "~/fresh"], {}),
    "root-equals": (["--root=x", "init", "~/fresh"], {}),
    "help": (["init", "--help"], {}),
    "option": (["init", "-x"], {}),
    "double-dash": (["init", "--", "~/fresh"], {}),
    "two-folders": (["init", "~/a", "~/b"], {}),
    "empty-folder": (["init", ""], {}),
    "other-user": (["init", "~root/x"], {}),
    "abbreviated-help": (["init", "--he"], {}),
    "no-folder-to-default-to": (["init"], {"HOME": "", "XDG_DATA_HOME": ""}),
    "sandbox": (["init", "~/fresh"], {"MEM_SANDBOX": "1"}),
    "protocol": (["init", "~/fresh"], {"MEM_REQUIRE_PROTOCOL": "1"}),
    "bad-clock-pin": (["init", "~/fresh"], {"MEM_TODAY": "not-a-day"}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    run_both(beside, machine, tmp_path / "beside", args, **env)
    work = reset(machine, tmp_path / "lone")
    before = (snapshot(work), modes(work))
    [(code, _, err)] = execute(lone, machine, work, [Call(args, env=env)])
    assert (snapshot(work), modes(work)) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
