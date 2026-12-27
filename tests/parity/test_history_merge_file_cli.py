"""Differential test of the native `mem history merge-file` (git's merge driver for a memory file) against Python.

Each case writes BASE, OURS and THEIRS into a folder of a copy of the machine and runs the driver through `mem-py`,
then through the Rust binary beside it; the exit code, both streams and every file (OURS holds the merge or the
conflict markers) must be equal. A native case also passes with the binary alone (`lone`). Records the binary cannot
merge (an unreadable file, bytes that are not UTF-8, a counter beyond 128 bits) end with exit 1 and its own words.
"""

from __future__ import annotations

import shutil
from typing import TYPE_CHECKING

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

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = [pytest.mark.slow, pytest.mark.skipif(shutil.which("git") is None, reason="needs git")]

HEAD = "---\nkind: lesson\nclaim: Retries need keys.\nobserved: {observed}\nstatus: active\n{extra}---\n{body}"


def doc(observed: int = 1, extra: str = "", body: str = "Body.\n") -> str:
    return HEAD.format(observed=observed, extra=extra, body=body)


TRANSCRIPT = "origin: transcript\nweight: light\nvalid_until: '2026-12-01'\nsources:\n{sources}"


def sessions(*names: str) -> str:
    return TRANSCRIPT.format(sources="".join(f"- session {n}\n" for n in names))


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("history-merge-file"))
    machine.env = pinned_env(machine)
    init_project(machine)
    return machine


def files(**named: str | bytes | None) -> Callable[[Path], None]:
    """Setup: each file of `named` written in the folder the calls run in (`None`: left out)."""

    def setup(work: Path) -> None:
        for name, content in named.items():
            if content is None:
                continue
            path = work / "home" / "elsewhere" / name
            path.write_bytes(content if isinstance(content, bytes) else content.encode("utf-8"))

    return setup


def merge(*words: str) -> Call:
    return Call(["history", "merge-file", *words], where="elsewhere")


def native(lone, beside, machine, tmp_path, calls, setup):  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    """The call compared with Python, and the same call answered by the binary alone."""
    results = compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    assert execute(lone, machine, work, calls) == results
    # the binary alone must leave the same files as Python (OURS holds the merge or the markers)
    assert snapshot(work) == snapshot(tmp_path / "beside" / "m")
    return results


CLEAN = {
    "base": doc(1),
    "ours": doc(2, "sources:\n- a\n"),
    "theirs": doc(2, "sources:\n- b\n"),
}


def test_two_edits_of_a_record_merge_into_ours(lone, beside, machine, tmp_path):
    [(code, out, err)] = native(
        lone, beside, machine, tmp_path, [merge("base", "ours", "theirs")], files(**CLEAN)
    )
    assert (code, out, err) == (0, "", "")


def test_a_date_under_an_unknown_key_stays_a_date_and_the_bodies_are_joined(
    lone, beside, machine, tmp_path
):
    setup = files(
        base=doc(1),
        ours=doc(2, "foo: 2026-01-01\n", "Body.\nOurs.\n"),
        theirs=doc(2, "", "Body.\nTheirs.\n"),
    )
    native(lone, beside, machine, tmp_path, [merge("base", "ours", "theirs")], setup)
    text = (tmp_path / "lone" / "home" / "elsewhere" / "ours").read_text(encoding="utf-8")
    assert "foo: 2026-01-01\n" in text
    assert text.endswith("Body.\nOurs.\nTheirs.\n")


def test_both_sides_adding_the_file_merge_from_an_empty_base(lone, beside, machine, tmp_path):
    setup = files(base="", ours=doc(2), theirs=doc(5, "sources:\n- b\n"))
    [(code, _, _)] = native(
        lone, beside, machine, tmp_path, [merge("base", "ours", "theirs", "memories/a.md")], setup
    )
    assert code == 0


def test_the_path_of_the_record_picks_its_scope(lone, beside, machine, tmp_path):
    # two sessions establish a light transcript record in a project, which then loses its end date; a global one
    # also needs two projects, so it keeps it
    setup = files(
        base=doc(1, sessions("a")),
        ours=doc(2, sessions("a", "b")),
        theirs=doc(2, sessions("a", "c")),
    )
    calls = [merge("base", "ours", "theirs", path) for path in ("projects/x/a.md", "memories/a.md")]
    results = native(lone, beside, machine, tmp_path, calls, setup)
    assert [code for code, _, _ in results] == [0, 0]
    # a Windows separator is read as a slash, a missing path is global
    native(
        lone,
        beside,
        machine,
        tmp_path,
        [merge("base", "ours", "theirs", "projects\\x\\a.md")],
        setup,
    )
    native(lone, beside, machine, tmp_path, [merge("base", "ours", "theirs")], setup)


@pytest.mark.parametrize(
    "named",
    [
        pytest.param(
            {
                "base": doc(1),
                "ours": doc(1).replace("Retries", "Ours"),
                "theirs": doc(1).replace("Retries", "Theirs"),
            },
            id="claim-changed-on-both-sides",
        ),
        pytest.param(
            {"base": doc(1), "ours": doc(2).replace("\n", "\r\n"), "theirs": doc(3)},
            id="crlf-is-not-normalized",
        ),
        pytest.param(
            {"base": doc(1), "ours": doc(2), "theirs": "no frontmatter\n"},
            id="a-side-that-does-not-read",
        ),
        pytest.param(
            {"base": doc(3), "ours": doc(2), "theirs": doc(4)},
            id="a-counter-below-its-base",
        ),
    ],
)
def test_a_conflict_falls_back_to_git_with_markers_and_exit_1(
    lone, beside, machine, tmp_path, named
):
    [(code, out, err)] = native(
        lone, beside, machine, tmp_path, [merge("base", "ours", "theirs")], files(**named)
    )
    assert code == 1 and not out
    assert not err  # git ran: nothing to say beyond the exit code


def test_equal_sides_and_a_side_equal_to_the_base_need_no_rules(lone, beside, machine, tmp_path):
    setup = files(base=doc(1), ours=doc(2), theirs=doc(2), same=doc(1), other="not a record\n")
    calls = [
        merge("base", "ours", "theirs"),
        merge("base", "ours", "same"),
        merge("base", "other", "same"),
    ]
    native(lone, beside, machine, tmp_path, calls, setup)


@pytest.mark.parametrize(
    "named",
    [
        pytest.param({"base": doc(1), "ours": doc(2), "theirs": None}, id="a-missing-file"),
        pytest.param({"base": doc(1), "ours": doc(2), "theirs": b"\xff\xfe---\n"}, id="not-utf-8"),
        pytest.param(
            {
                "base": doc(1),
                "ours": doc(2),
                "theirs": doc(3).replace("observed: 3", "observed: " + "9" * 60),
            },
            id="a-counter-beyond-128-bits",
        ),
        pytest.param(
            {"base": doc(1), "ours": doc(2, "1: x\n"), "theirs": doc(3)},
            id="a-key-that-is-not-text",
        ),
        pytest.param(
            {"base": doc(1), "ours": doc(2, "note: !!binary aGk=\n"), "theirs": doc(3)},
            id="a-binary-tag-pyyaml-builds",
        ),
        pytest.param(
            {"base": doc(1), "ours": doc(2), "theirs": doc(3, "tags: !!set {a: null}\n")},
            id="a-set-tag-pyyaml-builds",
        ),
    ],
)
def test_records_that_cannot_be_merged_are_left_as_a_conflict(lone, machine, tmp_path, named):
    work = reset(machine, tmp_path / "lone")
    files(**named)(work)
    (ours,) = work.rglob("ours")
    before = ours.read_bytes()
    [(code, out, err)] = execute(lone, machine, work, [merge("base", "ours", "theirs")])
    assert (code, out) == (1, "") and err.startswith("mem history merge-file: "), (code, err)
    after = ours.read_bytes()
    if named["theirs"] is None:
        assert after == before
        return
    theirs = named["theirs"]
    theirs = theirs if isinstance(theirs, bytes) else theirs.encode()
    kept = (
        after.splitlines()
    )  # git merged the text: each line of both sides is there, between its marks
    assert b"<<<<<<< ours" in kept and b">>>>>>> theirs" in kept
    assert not {*before.splitlines(), *theirs.splitlines()} - {*kept}
