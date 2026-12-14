"""Differential test of the native `mem terms list` and `mem terms add` against the Python launcher (Task 12m).

One machine is built once; each case resets a copy, runs the command through `mem-py`, resets it again and runs the
Rust binary. Compared: exit code, stdout, stderr and every file under the machine (the list byte for byte). The native
cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show it writes nothing.
Not native: `remove`, `--kind`, `=` forms, abbreviations, `--help`, `--root` and a list the port cannot look up.
"""

from __future__ import annotations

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

HEADER = "# Terms that must not reach the global scope, one per line; matching ignores case and accents.\n"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("terms-cli"))


def listed(content: bytes | str | None) -> Callable[[Path], None]:
    """Setup: the list holds `content` (`None`: no list)."""

    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        if content is None:
            return
        path.write_bytes(content if isinstance(content, bytes) else content.encode("utf-8"))

    return setup


def outcome(command, machine, tmp_path, calls, setup):
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    return execute(command, machine, work, calls), snapshot(work)


def run(lone, machine, tmp_path, args, setup=None, **options):
    calls = (
        [Call(args, **options)] if args and isinstance(args[0], str) else [Call(a) for a in args]
    )
    python = outcome([str(LAUNCHER)], machine, tmp_path / "m", calls, setup)
    native = outcome(lone, machine, tmp_path / "m", calls, setup)
    assert native == python
    return python[0]


LIST = "# c\nacme\nsoft: beta\nsoft[note]: gamma\n\n  padded  \nSoft: Upper\n"
CONTENTS = {
    "none": None,
    "header-only": HEADER,
    "terms": LIST,
    "crlf": "acme\r\nsoft: beta\r\n",
    "no-final-newline": "acme\nsoft: beta",
    "final-cr": "acme\r",
    "bom": "﻿acme\n",
    "empty": "",
    "unicode": "café\nsoft: ñandú\n",
    "unicode-breaks": "a\u2028b\x0bc\n",
}


@pytest.mark.parametrize("case", list(CONTENTS))
def test_the_list_is_printed_as_python_does(case, lone, machine, tmp_path):
    [(code, _, _)] = run(lone, machine, tmp_path, ["terms", "list"], listed(CONTENTS[case]))
    assert code == 0


ADDS = [
    ["acme"],
    ["new term"],
    ["  spaced \t out  "],
    ["beta"],
    ["beta", "--soft"],
    ["acme", "--soft"],
    ["--soft", "fresh"],
    ["Acme"],
    ["café"],
    ["x" * 300],
    ["", "--soft"],
    ["   "],
    ["# comment"],
    ["soft: x"],
    ["soft[note]: x"],
    ["Soft: x"],
    ["--", "x"],
    ["--soft", "--", "new term"],
    ["--sof", "--", "beta"],
]


@pytest.mark.parametrize("words", ADDS, ids=[repr(w) for w in ADDS])
@pytest.mark.parametrize(
    "case", ["none", "terms", "no-final-newline", "crlf", "final-cr", "empty", "bom"]
)
def test_a_term_is_added_as_python_does(case, words, lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", *words], listed(CONTENTS[case]))


def test_adding_twice_lists_the_second_time(lone, machine, tmp_path):
    results = run(
        lone, machine, tmp_path, [["terms", "add", "t"], ["terms", "add", "t"], ["terms", "list"]]
    )
    assert [out for _, out, _ in results][1] == "already listed\n"


def test_no_place_for_the_list_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    env = {"HOME": "", "XDG_CONFIG_HOME": ""}
    results = [
        run(lone, machine, tmp_path, ["terms", *sub], env=env) for sub in (["list"], ["add", "x"])
    ]
    assert all(code == 2 for [(code, _, _)] in results)


def test_an_unreadable_list_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    for content in (b"\xff\xfe bad\n", b"ok\n\xc3("):
        [(code, out, err)] = run(lone, machine, tmp_path, ["terms", "list"], listed(content))
        assert (code, out) == (2, "") and "cannot be used" in err


def test_a_list_that_is_a_folder_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    def folder(work: Path) -> None:
        (work / "home" / "config" / "agent-memory" / "forbidden-terms").mkdir(parents=True)

    [(code, _, err)] = run(lone, machine, tmp_path, ["terms", "add", "x"], folder)
    assert code == 2 and "cannot be used" in err


def defers(rig, args, setup=None, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    python = outcome([str(LAUNCHER)], machine, tmp_path / "m", calls, setup)
    relayed = outcome(beside, machine, tmp_path / "m", calls, setup)
    assert relayed == python
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0


DEFERRED = {
    "remove": (["terms", "remove", "acme"], {}),
    "kind": (["terms", "add", "x", "--soft", "--kind", "note"], {}),
    "kind-without-soft": (["terms", "add", "x", "--kind", "note"], {}),
    "help": (["terms", "--help"], {}),
    "list-help": (["terms", "list", "--help"], {}),
    "list-extra": (["terms", "list", "x"], {}),
    "add-without-term": (["terms", "add"], {}),
    "add-two-terms": (["terms", "add", "a", "b"], {}),
    "dash-term": (["terms", "add", "-x"], {}),
    "no-subcommand": (["terms"], {}),
    "root-option": (["--root", "STORE", "terms", "list"], {}),
}


def test_an_abbreviated_soft_flag_is_read_as_python_reads_it(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", "x", "--sof"], listed(LIST))


def test_a_repeated_soft_flag_is_read_as_python_reads_it(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", "x", "--soft", "--soft"], listed(LIST))


def test_a_sandboxed_list_prints_what_python_prints(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "list"], listed(LIST), env={"MEM_SANDBOX": "1"})


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, listed(LIST), env=env)
