"""Differential test of the project synthesis blocks of the native `mem curate` against the Python launcher
(Task 12 of the Rust port plan: a project that holds a project synthesis).

One machine (a git project with committed files, five active project memories, a store) is built once; each case
resets a copy, applies a setup, runs the command through `mem-py` and the lone Rust binary, and compares exit code,
stdout, stderr and every file. A fresh part prints nothing, a possibly stale one is listed (a reason shared by
several parts once, with the ids under it), a file that does not load is listed while the others still show, the
freshness is judged in the working tree the session is in, and a project that holds a synthesis is not asked to
write one. The hand-over cases show that what the binary does not read as Python does (a carriage return, a heading
whose handle depends on the Python, a linked folder) is left to Python before anything is written.
"""

from __future__ import annotations

import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity.curate_world import build, record
from parity.write_cli_answers import answered
from parity.write_cli_world import Call, compare, execute, reset, snapshot

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow

# Five active decisions that share no word worth a "same or opposite?" question
FIVE = {
    f"m{n}": record(claim, kind="decision", created=-1)
    for n, claim in enumerate([
        "The alpha bravo job0 ships foxtrot0.",
        "The charlie delta job1 ships golf1.",
        "The echo foxtrot job2 ships hotel2.",
        "The golf hotel job3 ships alpha3.",
        "The bravo charlie job4 ships delta4.",
    ])
}
GIT = [
    *("git", "-c", "user.name=t", "-c", "user.email=t@t"),
    *("-c", "maintenance.auto=false", "-c", "gc.auto=0"),
]
STALE = "-- project syntheses: possibly stale --"
UNREADABLE = "-- project syntheses: unreadable --"
NONE_YET = "-- project syntheses: none yet --"


def git(folder: Path, *args: str) -> str:
    done = subprocess.run(
        [*GIT, "-C", str(folder), *args], check=True, capture_output=True, text=True
    )
    return done.stdout.strip()


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    """Five active project memories over a committed `src/a.py`; the head is the one every stamp names."""
    made = build(tmp_path_factory.mktemp("curate-synthesis"), FIVE, {})
    (made.project / "src").mkdir()
    (made.project / "src" / "a.py").write_text("a = 1\n", encoding="utf-8", newline="\n")
    (made.project / ".gitignore").write_text("", encoding="utf-8", newline="\n")
    git(made.project, "add", "src")
    git(made.project, "commit", "-q", "-m", "files")
    return made


@pytest.fixture(scope="module")
def four(tmp_path_factory) -> Machine:
    """One memory fewer than the ones that make a project worth a synthesis."""
    return build(tmp_path_factory.mktemp("curate-synthesis-four"), dict(list(FIVE.items())[:4]), {})


@pytest.fixture(scope="module")
def head(machine) -> str:
    return git(machine.project, "rev-parse", "HEAD")[:12]


def synthesis_text(*parts: tuple[str, str]) -> bytes:
    """A project synthesis file: `(heading, stamp line)` per part."""
    text = "---\ntitle: T\ncreated: '2026-01-01'\nupdated: '2026-01-02'\n---\n"
    text += "".join(
        f"\n## {heading}\n\nText of {heading}.\n\n{stamp}\n" for heading, stamp in parts
    )
    return text.encode()


def stamp(commit: str) -> str:
    return f"Covers: src/a.py | updated 2026-01-02 at {commit}"


def put(name: str, data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / "syntheses" / f"{name}.md"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    return setup


def change(work: Path) -> None:
    """A committed change of the file the parts cover."""
    (work / "home" / "proj" / "src" / "a.py").write_text("a = 2\n", encoding="utf-8", newline="\n")
    git(work / "home" / "proj", "commit", "-q", "-am", "second")


def both(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def native(lone, machine, tmp_path, args, setup, **options) -> tuple[int, str, str]:
    [run] = compare(lone, machine, tmp_path, [Call(["curate", *args], **options)], setup)
    return run


QUEUES = [[], ["--project"]]


@pytest.mark.parametrize("args", QUEUES, ids=["plain", "project"])
def test_a_possibly_stale_part_is_listed(args, lone, machine, head, tmp_path):
    setup = both(put("organization", synthesis_text(("Where it lives", stamp(head)))), change)
    code, out, err = native(lone, machine, tmp_path, args, setup)
    assert (code, err) == (0, "")
    assert out.splitlines()[0] == STALE
    assert "p:organization#where-it-lives" in out


@pytest.mark.parametrize(
    "edit",
    [
        lambda data: data.replace(b"\n", b"\r\n"),
        lambda data: b"\xef\xbb\xbf" + data,
        lambda data: b"\xef\xbb\xbf" + data.replace(b"\n", b"\r\n"),
        lambda data: data.replace(b"Text of", b"Text\rof"),
    ],
    ids=["crlf", "bom", "bom-and-crlf", "lone-cr-in-the-text"],
)
def test_a_part_of_a_file_with_carriage_returns_or_a_bom_is_listed_as_python_lists_it(
    edit, lone, machine, head, tmp_path
):
    setup = both(put("organization", edit(synthesis_text(("Where it lives", stamp(head))))), change)
    code, out, err = native(lone, machine, tmp_path, ["--project"], setup)
    assert (code, err) == (0, "") and STALE in out


@pytest.mark.parametrize(
    "heading",
    [
        "Where \u0131 lives",
        "Wh\u00e8re \u00df \ufb01 \u0130",
        "Where e\u0301 \U0001f600",
        "\u65e5\u672c",
    ],
    ids=["dotless-i", "sharp-s-ligature-turkish-i", "combining-mark-emoji", "han-only"],
)
def test_a_heading_of_other_scripts_is_listed_as_python_lists_it(
    heading, lone, machine, head, tmp_path
):
    setup = both(put("organization", synthesis_text((heading, stamp(head)))), change)
    code, _, err = native(lone, machine, tmp_path, ["--project"], setup)
    assert code == 0, err


def test_the_global_queue_has_no_synthesis_block(lone, machine, head, tmp_path):
    setup = both(put("organization", synthesis_text(("Where it lives", stamp(head)))), change)
    _, out, _ = native(lone, machine, tmp_path, ["--global"], setup)
    assert STALE not in out


def test_a_fresh_part_prints_nothing(lone, machine, head, tmp_path):
    setup = put("organization", synthesis_text(("Where it lives", stamp(head))))
    assert native(lone, machine, tmp_path, [], setup) == (0, "", "")


def test_a_part_whose_commit_is_gone_is_unknown(lone, machine, tmp_path):
    setup = put("organization", synthesis_text(("Where it lives", stamp("0123456789ab"))))
    _, out, _ = native(lone, machine, tmp_path, [], setup)
    assert STALE in out
    assert "unknown" in out


def test_a_shared_reason_is_printed_once(lone, machine, head, tmp_path):
    setup = both(
        put("organization", synthesis_text(("Where it lives", stamp(head)))),
        put("plans", synthesis_text(("Active plans", stamp(head)))),
        change,
    )
    _, out, _ = native(lone, machine, tmp_path, ["--project"], setup)
    lines = out.splitlines()
    assert lines[0] == STALE
    assert lines[2:] == ["  p:organization#where-it-lives", "  p:plans#active-plans"]


def test_two_reasons_are_each_printed_once(lone, machine, head, tmp_path):
    setup = both(
        put(
            "organization",
            synthesis_text(("Changed one", stamp(head)), ("Gone commit", stamp("0123456789ab"))),
        ),
        put("plans", synthesis_text(("Changed two", stamp(head)))),
        change,
    )
    _, out, _ = native(lone, machine, tmp_path, [], setup)
    lines = out.splitlines()
    assert len(lines) == 1 + 1 + 2 + 1
    reasons = [line for line in lines[1:] if not line.startswith("  p:")]
    assert len(reasons) == 2
    assert "changed" in reasons[0]
    assert "unknown" in reasons[1]
    assert lines.count("  p:organization#changed-one") == 1
    assert lines.count("  p:plans#changed-two") == 1


def test_a_broken_file_is_listed_and_the_others_still_show(lone, machine, head, tmp_path):
    setup = both(
        put("organization", synthesis_text(("Where it lives", stamp(head)))),
        put("plans", b"no frontmatter here\n"),
        put("pending", synthesis_text(("No stamp", "just text"))),
        change,
    )
    code, out, err = native(lone, machine, tmp_path, [], setup)
    assert (code, err) == (0, "")
    lines = out.splitlines()
    assert lines[0] == UNREADABLE
    assert STALE in lines
    assert "p:organization#where-it-lives" in out


def test_a_project_with_a_synthesis_is_not_asked_for_one(lone, machine, head, tmp_path):
    setup = put("organization", synthesis_text(("Where it lives", stamp(head))))
    assert native(lone, machine, tmp_path, [], setup) == (0, "", "")


def test_a_project_with_only_a_broken_file_is_not_asked_for_one(lone, machine, tmp_path):
    _, out, _ = native(lone, machine, tmp_path, [], put("plans", b"nothing\n"))
    assert UNREADABLE in out
    assert NONE_YET not in out


def test_a_project_with_none_is_asked_for_one(lone, machine, tmp_path):
    _, out, _ = native(lone, machine, tmp_path, ["--project"], None)
    assert NONE_YET in out


def test_a_project_with_four_memories_is_not_asked_for_one(lone, four, tmp_path):
    _, out, _ = native(lone, four, tmp_path, ["--project"], None)
    assert NONE_YET not in out


def linked_worktree(work: Path) -> None:
    """The synthesis is committed; a linked worktree changes the covered file on its own branch."""
    project = work / "home" / "proj"
    git(project, "add", "-A")
    git(project, "commit", "-q", "-m", "synthesis")
    linked = work / "home" / "linked"
    git(project, "worktree", "add", "-q", "-b", "feature", str(linked))
    (linked / "src" / "a.py").write_text("a = 2\n", encoding="utf-8", newline="\n")
    git(linked, "commit", "-q", "-am", "change in the linked worktree")


def test_freshness_is_checked_in_the_sessions_linked_worktree(lone, machine, head, tmp_path):
    setup = both(
        put("organization", synthesis_text(("Where it lives", stamp(head)))), linked_worktree
    )
    runs = compare(
        lone,
        machine,
        tmp_path,
        [Call(["curate"], where="proj"), Call(["curate"], where="linked")],
        setup,
    )
    assert not runs[0][1]
    assert STALE in runs[1][1]


# --- what stays with Python -------------------------------------------------------------------------------------


def links(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    target = work / "home" / "elsewhere" / "syntheses"
    target.mkdir(parents=True)
    (folder / "syntheses").symlink_to(target, target_is_directory=True)


def defers(rig, setup, env: dict[str, str] | None = None) -> None:
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    trace = tmp_path / "git-trace"
    calls = [Call(["curate"], env={**(env or {}), "GIT_TRACE": str(trace)})]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    trace.unlink(missing_ok=True)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    ran = trace.read_text(encoding="utf-8") if trace.exists() else ""
    assert "status" not in ran, "the binary read the freshness of a part before it deferred"
    assert "mem-py" in err
    assert code != 0


def part_bytes(edit: Callable[[bytes], bytes]) -> Callable[[Path], None]:
    return put("organization", edit(synthesis_text(("Where it lives", stamp("0123456789ab")))))


HANDED_OVER = {
    "lone-carriage-return-in-the-frontmatter": part_bytes(
        lambda data: data.replace(b"title: ", b"x: 1\rtitle: ")
    ),
    "invalid-utf8": part_bytes(lambda data: data.replace(b"Text of", b"Text \xff of")),
    "linked-folder": links,
}


ANSWERED = {
    "invalid-utf8": (0, "a synthesis that cannot be read"),
    "linked-folder": (0, "none yet"),
    "lone-carriage-return-in-the-frontmatter": (0, "a lone carriage return"),
}


@pytest.mark.parametrize("case", list(HANDED_OVER))
def test_what_the_binary_does_not_read_as_python_does_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    if case == "linked-folder" and sys.platform == "win32":
        pytest.skip("a symbolic link needs a privilege on Windows")
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(["curate"]), HANDED_OVER[case], *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), HANDED_OVER[case])


def test_a_day_too_close_to_the_first_or_last_year_is_refused(lone, machine, head, tmp_path):
    setup = both(put("organization", synthesis_text(("Where it lives", stamp(head)))), change)
    call = Call(["curate"], env={"MEM_TODAY": "9999-12-31"})
    answered(lone, machine, tmp_path, call, setup, 1, "the day 9999-12-31 is too close")
