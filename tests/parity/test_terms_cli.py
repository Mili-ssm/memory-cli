"""Differential test of the native `mem terms list` and `mem terms add` against the Python launcher (Task 12m).

One machine is built once; each case resets a copy, runs the command through `mem-py`, resets it again and runs the
Rust binary. Compared: exit code, stdout, stderr and every file under the machine (the list byte for byte). The native
cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show it writes nothing.
Not native: `=` forms, abbreviations, `--help`, `--root` and a list the port cannot look up; what argparse refuses
(no subcommand, an unknown kind) is a byte-exact hand-over: only its wording is Python's. `--kind` without `--soft` is
refused by the binary itself.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import assert_same_outcome, handed_over, parser_exit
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


KINDS = [
    ["--soft", "--kind", "note", "x"],
    ["x", "--kind", "pitfall", "--soft"],
    ["--kind", "synthesis", "--soft", "gamma"],
    ["--soft", "--kind", "note", "gamma"],
    ["--soft", "--kind", "decision", "beta"],
    ["--soft", "--kind", "state", "soft: x"],
    ["--soft", "--kind", "lesson", "   "],
]


@pytest.mark.parametrize("words", KINDS, ids=[repr(w) for w in KINDS])
@pytest.mark.parametrize("case", ["none", "terms", "no-final-newline"])
def test_a_soft_term_for_one_kind_is_added_as_python_does(case, words, lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", *words], listed(CONTENTS[case]))


REMOVES = [
    "acme",
    "beta",
    "gamma",
    "  acme ",
    "Acme",
    "padded",
    "nope",
    "",
    "café",
    "# c",
    "soft: beta",
]


@pytest.mark.parametrize("term", REMOVES, ids=repr)
@pytest.mark.parametrize(
    "case", ["none", "terms", "no-final-newline", "crlf", "final-cr", "bom", "empty", "unicode"]
)
def test_a_term_is_removed_as_python_does(case, term, lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "remove", term], listed(CONTENTS[case]))


def test_every_line_of_a_term_is_removed_and_counted(lone, machine, tmp_path):
    content = "acme\nsoft: acme\n# keep\n\nsoft[note]: acme\nother\n"
    [(code, out, _)] = run(lone, machine, tmp_path, ["terms", "remove", "acme"], listed(content))
    assert (code, out) == (0, "removed 3\n")


def test_removing_from_a_list_that_cannot_be_used_is_refused_in_the_words_of_python(
    lone, machine, tmp_path
):
    [(code, _, err)] = run(
        lone, machine, tmp_path, ["terms", "remove", "x"], listed(b"\xff\xfe bad\n")
    )
    assert code == 2 and "cannot be used" in err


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


def defers(rig, args, setup=None, kind="unported", **options):
    """Python answers: the binary leaves the machine as it was, names the missing launcher and the kind of hand-over."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    python = outcome([str(LAUNCHER)], machine, tmp_path / "m", calls, setup)
    relayed = outcome(beside, machine, tmp_path / "m", calls, setup)
    if parser_exit(args) is None:
        assert relayed == python
    else:  # a line argparse refuses or helps keeps its properties only (`usage_parity`)
        assert_same_outcome(args, relayed[0][0], python[0][0])
        assert relayed[1] == python[1], "the relay changed the files"
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)
    if parser_exit(args) is None:
        assert f"hand-over ({kind})" in err


DEFERRED = {
    "kind-without-soft": (["terms", "add", "x", "--kind", "note"], {}),
    "kind-unknown": (["terms", "add", "x", "--soft", "--kind", "bogus"], {}),
    "no-subcommand": (["terms"], {}),
    "help": (["terms", "--help"], {}),
    "list-help": (["terms", "list", "--help"], {}),
    "list-extra": (["terms", "list", "x"], {}),
    "add-without-term": (["terms", "add"], {}),
    "add-two-terms": (["terms", "add", "a", "b"], {}),
    "dash-term": (["terms", "add", "-x"], {}),
}


def test_an_abbreviated_soft_flag_is_read_as_python_reads_it(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", "x", "--sof"], listed(LIST))


def test_a_repeated_soft_flag_is_read_as_python_reads_it(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "add", "x", "--soft", "--soft"], listed(LIST))


def test_a_root_before_terms_is_read_as_python_reads_it(lone, machine, tmp_path):
    [(code, _, err)] = run(
        lone, machine, tmp_path, ["--root", "STORE", "terms", "list"], listed(LIST)
    )
    assert code == 0, err


def test_a_sandboxed_list_prints_what_python_prints(lone, machine, tmp_path):
    run(lone, machine, tmp_path, ["terms", "list"], listed(LIST), env={"MEM_SANDBOX": "1"})


def run_refused(lone, machine, tmp_path, args):
    """Python refuses the call with a usage error and so does the binary, writing nothing."""
    calls = [Call(args)]
    python, _ = outcome([str(LAUNCHER)], machine, tmp_path, calls, listed(LIST))
    work = reset(machine, tmp_path / "m")
    listed(LIST)(work)
    before = snapshot(work)
    [rust] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert_same_outcome(args, rust, python[0])
    assert "mem-py" not in rust[2] and "--kind needs --soft" in rust[2], rust


BYTE_EXACT = {  # argparse refuses these: only its usage text is left to Python
    "kind-unknown",
    "no-subcommand",
    "add-without-term",
    "add-two-terms",
    "help",
    "list-help",
    "dash-term",
    "list-extra",
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    if case == "kind-without-soft":  # a usage error the binary answers itself
        run_refused(lone, machine, tmp_path, args)
        return
    kind = "byte-exact" if case in BYTE_EXACT else "unported"
    defers((lone, beside, machine, tmp_path), args, listed(LIST), kind=kind, env=env)
