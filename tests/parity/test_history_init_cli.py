"""Differential test of the native `mem history init` against the Python launcher (Rust port, settle ack and history init).

One machine (a project and a store that is no repository yet) is built once; each case resets a copy, runs the command
through `mem-py`, resets again and runs the Rust binary. Compared: exit code, stdout (the commit id masked), stderr,
every file and folder of the machine, the repository (commits with their trees, the index, the status) and the local
git configuration `init` writes. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the
other cases show the binary changes nothing (no `.git`, no `.gitignore`).
"""

from __future__ import annotations

import os
import shutil
import sys
from typing import TYPE_CHECKING

import pytest
from parity.history_commit_world import ID, repository, store_of, write
from parity.usage_parity import handed_over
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
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

INIT = ["history", "init"]
ALL_LINES = (
    ".playwright-mcp/\n.pytest_cache/\n.sources/\n.venv/\n__pycache__/\nnode_modules/\ntarget/\n"
    "research/*/data/\n.*.tmp\n.merge_file_*\n.curation-log\n.settle-log\n.settle-state.json\n.settle-lock\n"
)


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    shutil.copytree(FIXTURE, store)
    shutil.copytree(PACKAGE / "templates", store / "templates")
    (store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("history-init-cli"))


def local_config(work: Path) -> str:
    config = store_of(work) / ".git" / "config"
    return config.read_text(encoding="utf-8") if config.is_file() else ""


def outcome(command, machine, tmp_path, calls, setup):
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    results = [
        (code, ID.sub("<id>\n", out), err)
        for code, out, err in execute(command, machine, work, calls)
    ]
    store_of(work).chmod(0o700)  # a case that made the store read-only must not stop the next reset
    return results, snapshot(work), repository(machine, work), local_config(work)


def compare(lone, machine, tmp_path, calls, setup=None):
    python = outcome([str(LAUNCHER)], machine, tmp_path, calls, setup)
    rust = outcome(lone, machine, tmp_path, calls, setup)
    assert rust[0] == python[0]
    assert rust[1] == python[1]
    assert rust[2] == python[2]
    assert rust[3] == python[3]
    return python[0]


def ignore_file(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (store_of(work) / ".gitignore").write_bytes(data)

    return setup


IGNORES = {
    "none": None,
    "empty": ignore_file(b""),
    "every-line": ignore_file(ALL_LINES.encode()),
    "some-lines": ignore_file(b"*.pyc\n.venv/\n.curation-log\n"),
    "no-final-newline": ignore_file(b"*.pyc"),
    "crlf": ignore_file(b"*.pyc\r\n.venv/\r\ntarget/"),
    "lone-cr": ignore_file(b"*.pyc\r.venv/\r"),
    "blank-lines": ignore_file(b"\n\n"),
    "unicode": ignore_file("café/\n".encode()),
}


@pytest.mark.parametrize("name", list(IGNORES))
def test_init_makes_the_store_a_repository_as_python_does(name, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(INIT)], IGNORES[name])
    assert (code, err) == (0, "")
    assert out == "<id>\n"


def test_the_store_given_as_a_word_or_as_the_root_is_the_same_call(lone, machine, tmp_path):
    store = os.path.join(
        "..", "store"
    )  # the system's separator: on Windows a `/` is a form the binary leaves to Python
    for args in (["history", "init", store], ["--root", store, *INIT]):
        compare(lone, machine, tmp_path, [Call(args)])


def test_a_file_over_the_size_limit_is_never_committed(lone, machine, tmp_path):
    def big(work: Path) -> None:
        write(store_of(work) / "big.bin", b"x" * (5 * 1024 * 1024 + 1))

    compare(lone, machine, tmp_path, [Call(INIT)], big)


def test_ignored_folders_and_files_are_not_committed(lone, machine, tmp_path):
    def ignored(work: Path) -> None:
        store = store_of(work)
        write(store / ".venv" / "x", "x")
        write(store / ".curation-log", "{}\n")
        write(store / "research" / "a" / "data" / "d.csv", "1\n")

    compare(lone, machine, tmp_path, [Call(INIT)], ignored)


def test_the_second_call_finds_a_repository(lone, machine, tmp_path):
    results = compare(lone, machine, tmp_path, [Call(INIT), Call(INIT)])
    assert [code for code, _, _ in results] == [0, 2]
    assert results[1][2].endswith("is a git repository already\n")


def test_a_read_only_store_is_refused(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(INIT)], read_only)
    assert (code, out) == (2, "")
    assert 'it has no mem-store.yaml (create a store with "mem init").' in err


@pytest.mark.parametrize(
    "word", [os.path.join("..", "nowhere"), os.path.join("..", "store", "mem-store.yaml")]
)
def test_a_folder_that_is_none_is_refused(word, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["history", "init", word])])
    assert (code, out) == (2, "")
    assert err.startswith("mem: the store folder does not exist: ")


def test_a_store_that_is_a_git_file_is_a_repository(lone, machine, tmp_path):
    def gitfile(work: Path) -> None:
        write(store_of(work) / ".git", "gitdir: elsewhere\n")

    [(code, _, err)] = compare(lone, machine, tmp_path, [Call(INIT)], gitfile)
    assert (code, err.endswith("is a git repository already\n")) == (2, True)


@pytest.mark.parametrize("word", ["~/x", ""], ids=["tilde", "empty"])
def test_a_home_relative_or_empty_folder_word_is_read_as_python_reads_it(
    word, lone, machine, tmp_path
):
    compare(lone, machine, tmp_path, [Call(["history", "init", word])])


def test_no_store_is_refused(lone, machine, tmp_path):
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(INIT, env={"MEM_STORE": ""})])
    assert (code, out) == (2, "")


@pytest.mark.skipif(
    sys.platform == "win32" or os.geteuid() == 0, reason="needs a folder git cannot write"
)
def test_a_store_git_cannot_write_in_fails_in_the_words_of_python(lone, machine, tmp_path):
    def locked(work: Path) -> None:
        store_of(work).chmod(0o500)

    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(INIT)], locked)
    assert (code, out) == (1, "")
    assert err.startswith("mem: history: ")


@pytest.mark.skipif(
    sys.platform == "win32" or os.geteuid() == 0, reason="needs a file the user cannot append to"
)
def test_a_gitignore_that_cannot_be_appended_to_is_refused_before_any_write(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "lone")
    ignore = store_of(work) / ".gitignore"
    ignore.write_bytes(b"*.pyc\n")
    ignore.chmod(0o444)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(INIT)])
    assert (code, out) == (1, "") and ".gitignore cannot be written" in err, err
    assert snapshot(work) == before
    assert not (store_of(work) / ".git").exists()


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, args, setup=None, **options):
    """Python answers: the binary leaves the machine as it was (no repository, no `.gitignore`) and names `mem-py`."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err), (code, err)
    assert not (store_of(work) / ".git").exists()
    work_py = reset(machine, tmp_path / "beside")
    if setup is not None:
        setup(work_py)
    assert execute(beside, machine, work_py, calls) is not None


def link_ignore(work: Path) -> None:
    (store_of(work) / "elsewhere").write_text("x\n", encoding="utf-8", newline="\n")
    (store_of(work) / ".gitignore").symlink_to("elsewhere")


def folder_ignore(work: Path) -> None:
    (store_of(work) / ".gitignore").mkdir()


def odd_name(work: Path) -> None:
    write(store_of(work).joinpath(os.fsdecode(b"knowledge/odd-\xff.txt")), "x")


DEFERRED = {
    "dash-folder-word": (["history", "init", "-x"], None, {}),
    "abbreviated": (["history", "ini"], None, {}),
    "two-folders": (["history", "init", "../store", "../store"], None, {}),
    "help": (["history", "init", "-h"], None, {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup, env = DEFERRED[case]
    defers(rig, args, setup, env=env)


NOT_TEXT = "not UTF-8 text"
REFUSED = {
    "no-git-on-path": (ignore_file(b""), {"PATH": "/nonexistent"}, "git is not on the PATH"),
    "gitignore-invalid-utf8": (ignore_file(b"\xff\n"), {}, ".gitignore is not UTF-8 text"),
}
if sys.platform.startswith("linux"):  # other file systems refuse a name that is not UTF-8
    REFUSED["tree-name-not-text"] = (odd_name, {}, NOT_TEXT)
if sys.platform != "win32":
    REFUSED |= {
        "gitignore-link": (link_ignore, {}, ".gitignore is not a plain file"),
        "gitignore-folder": (folder_ignore, {}, ".gitignore is not a plain file"),
    }


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_store_that_cannot_be_initialised_exits_1_with_nothing_written(
    case, lone, machine, tmp_path
):
    setup, env, said = REFUSED[case]
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(INIT, env=env)])
    assert (code, out) == (1, "") and said in err, (code, err)
    assert snapshot(work) == before
    assert not (store_of(work) / ".git").exists()


def test_a_folder_word_with_a_trailing_slash_is_initialised(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "slash")
    [(code, _, err)] = execute(lone, machine, work, [Call(["history", "init", "../store/"])])
    assert code == 0, err
    assert (store_of(work) / ".git").is_dir()
