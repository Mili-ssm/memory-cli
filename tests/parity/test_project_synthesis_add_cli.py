"""Differential test of the native `mem project-synthesis add` against the Python launcher (Task 12l of the Rust port plan).

Same method as `test_new_cli.py`: one machine (a git project with committed files, a store, a data folder) is built once;
each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust binary; exit code, stdout,
stderr and every file and folder under the machine are compared. The native cases run a binary with no `mem-py` beside
it, so a deferral fails; the deferral cases show that the binary writes nothing (no file, no folder) and hands the call
over. Native: every successful `add` (a file or standard input as the text, a new file or a part added or replaced).
Native too: the refusals of the paths and of the heading and text (Python's words, exit 2) and a symlink on the way to
the file (`mem: refused: <path> is a symlink`, exit 2). Python's: `list`, `confirm`, every other refusal (name, a file
that does not load).
"""

from __future__ import annotations

import os
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    LAUNCHER,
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

pytestmark = pytest.mark.slow

FILES = {
    "src/a.py": "print('a')\n",
    "src/b.py": "print('b')\n",
    "docs/guide.md": "# Guide\n",
    "README.md": "readme\n",
}
GIT = [
    "git",
    "-c",
    "user.name=t",
    "-c",
    "user.email=t@t",
    "-c",
    "maintenance.auto=false",
    "-c",
    "gc.auto=0",
]
BODY = "The plan in one paragraph.\n"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    for rel, text in FILES.items():
        (machine.project / rel).parent.mkdir(parents=True, exist_ok=True)
        (machine.project / rel).write_text(text, encoding="utf-8", newline="\n")
    (machine.project / ".gitignore").write_text("ignored/\n", encoding="utf-8", newline="\n")
    run = [*GIT, "-C", str(machine.project)]
    subprocess.run([*run, "add", "-A"], check=True, capture_output=True)
    subprocess.run([*run, "commit", "-q", "-m", "files"], check=True, capture_output=True)
    (machine.store).mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (machine.root / "home" / "plain").mkdir()
    (machine.root / "home" / "plain" / "f.txt").write_text("f\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("project-synthesis-add-cli"))


def add(
    name="plans", heading="The plan", paths="src/a.py", body="body.txt", **more: str
) -> list[str]:
    args = ["project-synthesis", "add", name, heading, "--paths", paths, "--body-file", body]
    return [*args, *(w for k, v in more.items() for w in (f"--{k}", v))]


def body_of(text: str, rel: str = "home/proj/body.txt") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / rel).write_bytes(text.encode("utf-8"))

    return setup


def both(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", body_of(BODY))
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def project_file(tmp_path: Path, rel: str) -> Path:
    return tmp_path / "m" / "home" / "proj" / rel


# --- what is written ------------------------------------------------------------------------------------------------


def test_a_part_is_written_into_a_new_file_stamped_with_the_commit(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, add())
    assert (code, out, err) == (0, "p:plans#the-plan\n", "")
    text = project_file(tmp_path, ".memory/syntheses/plans.md").read_text("utf-8")
    assert text.startswith(
        "---\ntitle: Plans\ncreated: '2026-12-06'\nupdated: '2026-12-06'\n---\n\n## The plan\n"
    )
    assert " | updated 2026-12-06 at " in text


@pytest.mark.parametrize("name", ["organization", "plans", "pending", "conventions"])
def test_each_name_has_its_file(name, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, add(name=name))
    assert (code, out) == (0, f"p:{name}#the-plan\n")


def test_parts_are_added_and_one_with_the_same_heading_is_replaced_in_place(
    lone, machine, tmp_path
):
    calls = [
        Call(add(heading="First", body="body.txt")),
        Call(add(heading="Second part", paths="docs")),
        Call(add(heading="First", paths="src/b.py,docs/guide.md")),
        Call(add(heading="  first  ")),
        Call(add(name="pending", heading="Elsewhere")),
    ]
    results = compare(lone, machine, tmp_path, calls, body_of(BODY))
    assert [code for code, _, _ in results] == [0] * 5
    text = project_file(tmp_path, ".memory/syntheses/plans.md").read_text("utf-8")
    assert (text.count("## first"), text.count("## First")) == (1, 0)
    assert text.index("## first") < text.index("## Second part")


@pytest.mark.parametrize(
    "paths",
    [
        "src",
        "src/a.py,src/b.py",
        " src/a.py , docs/guide.md,, src/a.py ",
        ".",
        "./src/a.py",
        "src/",
        "README.md,docs",
    ],
)
def test_the_covered_paths_are_stamped_as_python_stamps_them(paths, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, add(paths=paths))
    assert code == 0, err


@pytest.mark.parametrize(
    "heading",
    [
        "Plan: the \"first\" 'one'",
        "  many   spaces\there ",
        "Plan 2 (draft) / v1",
        "ALL CAPS",
        "7",
        "Año nuevo",
        "Ñandú ü",
        "Plan 日本語 B",
        "Plan 😀",
        "\uff30\uff2c\uff21\uff2e",
        "Straße İstanbul ǅ",
        "Plan \u0131 \u00df \ufb01 e\u0301 \u0130",
    ],
)
def test_the_heading_is_squashed_and_gives_the_handle(heading, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, add(heading=heading))
    assert code == 0, err


@pytest.mark.parametrize("heading", ["Añ", "Old", "OLD", "Ñandú", "Pla\u0131 ß ﬁ é 😀", "Plan"])
def test_a_file_with_accented_headings_takes_a_part_as_python_takes_it(
    heading, lone, machine, tmp_path
):
    file = (
        GOOD_FILE
        + (
            "\n## Añ\n\nx\n\nCovers: README.md | updated 2026-01-02 at no-commit\n"
            "\n## Ñandú 日本語\n\nx\n\nCovers: README.md | updated 2026-01-02 at no-commit\n"
            "\n## Pla\u0131 \u00df \ufb01 e\u0301 \U0001f600\n\nx\n\nCovers: README.md | updated 2026-01-02 at no-commit\n"
        ).encode()
    )
    setup = with_body(BODY, memory_file("syntheses/plans.md", file))
    code, _, err = run_one(lone, machine, tmp_path, add(heading=heading), setup=setup)
    assert code == 0, err


@pytest.mark.parametrize(
    "text",
    [
        "One line.",
        "\n\n  leading blanks\n\n\n",
        "Ñandú ✓ 日本語\n",
        "Line one\r\nline two\r\n",
        "lone\rcarriage\r",
        "Text\n\n```\n## inside code\n```\n\nafter\n",
        "- a list\n- of items\n\n| a | b |\n|---|---|\n",
        "Covers: not a stamp\n",
        "﻿bom kept from a file\n",
    ],
    ids=repr,
)
def test_a_text_from_a_file_is_written_as_python_writes_it(text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, add(), setup=body_of(text))
    assert code == 0, err


@pytest.mark.parametrize(
    "text",
    ["From stdin\n", "Crlf\r\nlines\r\n", "﻿With a bom\n", "No newline", "\n\nPadded\n\n"],
    ids=repr,
)
def test_a_text_on_standard_input_is_read_as_python_reads_it(text, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, add(body="-"), stdin=text, setup=None)
    assert code == 0, err


def test_the_file_of_an_older_part_keeps_its_frontmatter_and_its_other_bytes(
    lone, machine, tmp_path
):
    existing = (
        "---\ntitle: Plans\ncreated: '2026-01-01'\nupdated: '2026-01-02'\nowner: me\n---\n\n"
        "## Old\n\nOld text.\n\nCovers: README.md | updated 2026-01-02 at no-commit\n\n\n"
    )

    def setup(work: Path) -> None:
        body_of(BODY)(work)
        path = work / "home" / "proj" / ".memory" / "syntheses" / "plans.md"
        path.parent.mkdir(parents=True)
        path.write_text(existing, encoding="utf-8", newline="\n")

    code, _, err = run_one(lone, machine, tmp_path, add(), setup=setup)
    assert code == 0, err
    text = project_file(tmp_path, ".memory/syntheses/plans.md").read_text("utf-8")
    assert "owner: me\n" in text and "updated: '2026-12-06'" in text and "Old text." in text


@pytest.mark.parametrize("text", [" \n\n", "\t", " \r\n\t\n"], ids=repr)
def test_a_text_of_blanks_that_are_not_line_ends_is_a_text(text, lone, machine, tmp_path):
    """Python strips only line ends, so a text of spaces is a part (the stamp stands under its blank line)."""
    code, _, err = run_one(lone, machine, tmp_path, add(), setup=body_of(text))
    assert code == 0, err
    code, _, err = run_one(lone, machine, tmp_path, add(body="-"), stdin=text, setup=None)
    assert code == 0, err


def test_a_second_part_leaves_the_folder_in_the_memory_gitignore_state(lone, machine, tmp_path):
    results = compare(
        lone, machine, tmp_path, [Call(add()), Call(add(heading="Two"))], body_of(BODY)
    )
    assert [code for code, _, _ in results] == [0, 0]


# --- the warning after the write ------------------------------------------------------------------------------------


def edit(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


@pytest.mark.parametrize(
    ("paths", "setup"),
    [
        ("src/a.py", edit("src/a.py", "changed\n")),
        ("src", edit("src/new.py", "untracked\n")),
        ("src/a.py,docs", edit("docs/guide.md", "changed\n")),
        (".", edit("untracked.txt", "x\n")),
    ],
    ids=["modified", "untracked-in-folder", "second-path", "whole-tree"],
)
def test_a_part_over_files_that_changed_warns_after_the_write(
    paths, setup, lone, machine, tmp_path
):
    code, out, err = run_one(
        lone, machine, tmp_path, add(paths=paths), setup=both(body_of(BODY), setup)
    )
    assert (code, out) == (0, "p:plans#the-plan\n")
    assert err == (
        "mem: p:plans#the-plan covers files with uncommitted changes; "
        "it will read possibly stale until you confirm it after committing.\n"
    )


@pytest.mark.parametrize(
    ("paths", "setup"),
    [
        ("src/a.py", edit("src/b.py", "changed\n")),
        ("src", edit("ignored/x.py", "ignored\n")),
        ("src", edit("docs/new.md", "outside the paths\n")),
    ],
    ids=["other-file", "ignored-file", "other-folder"],
)
def test_a_part_over_files_that_did_not_change_does_not_warn(paths, setup, lone, machine, tmp_path):
    code, _, err = run_one(
        lone, machine, tmp_path, add(paths=paths), setup=both(body_of(BODY), setup)
    )
    assert (code, err) == (0, "")


def test_the_memory_folder_itself_is_not_a_change_of_the_whole_tree(lone, machine, tmp_path):
    setup = body_of(BODY, "home/elsewhere/body.txt")
    calls = [
        Call(add(paths=".", body="../elsewhere/body.txt")),
        Call(add(paths=".", heading="Again", body="../elsewhere/body.txt")),
    ]
    results = compare(lone, machine, tmp_path, calls, setup)
    assert [(code, err) for code, _, err in results] == [(0, ""), (0, "")]


def test_a_project_without_a_commit_is_stamped_no_commit(lone, machine, tmp_path):
    env = {"MEM_PROJECT": str(machine.root / "home" / "plain")}
    args = add(paths="f.txt", body="../elsewhere/body.txt")
    setup = body_of(BODY, "home/elsewhere/body.txt")
    code, out, err = run_one(lone, machine, tmp_path, args, env=env, where="elsewhere", setup=setup)
    assert (code, out, err) == (0, "p:plans#the-plan\n", "")
    written = tmp_path / "m" / "home" / "plain" / ".memory" / "syntheses" / "plans.md"
    assert written.read_text("utf-8").endswith("at no-commit\n")


def test_a_call_from_a_folder_of_the_project_is_the_projects(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, add(paths="src/a.py", body="../body.txt"), where="proj/src"
    )
    assert (code, out) == (0, "p:plans#the-plan\n"), err


def test_a_linked_worktree_covers_its_own_files(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        body_of(BODY)(work)
        run = [*GIT, "-C", str(work / "home" / "proj")]
        subprocess.run(
            [*run, "worktree", "add", "-q", str(work / "home" / "wt"), "-b", "side"],
            check=True,
            capture_output=True,
        )
        (work / "home" / "wt" / "src" / "a.py").write_text(
            "changed in the worktree\n", encoding="utf-8", newline="\n"
        )

    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        add(paths="src/a.py", body="../proj/body.txt"),
        where="wt",
        setup=setup,
    )
    assert (code, out) == (0, "p:plans#the-plan\n"), err
    assert "uncommitted" in err


# --- what Python answers --------------------------------------------------------------------------------------------


def defers(rig, args, *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was (no file, no folder) and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", body_of(BODY))
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def memory(*parts: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory"
        for part in parts:
            path /= part
        path.mkdir(parents=True, exist_ok=True)

    return setup


def memory_file(rel: str, data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    return setup


def link(rel: str, target: str, *, directory: bool) -> Callable[[Path], None]:
    """A symlink at `.memory/<rel>` to `home/<target>` (the case is skipped where the system makes none)."""

    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        goal = work / "home" / target
        if directory:
            goal.mkdir(parents=True, exist_ok=True)
        else:
            goal.parent.mkdir(parents=True, exist_ok=True)
            goal.write_text("---\ntitle: Elsewhere\n---\n", encoding="utf-8", newline="\n")
        try:
            os.symlink(goal, path, target_is_directory=directory)
        except OSError:
            pytest.skip("this system makes no symlinks")

    return setup


def raw_body(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "body.txt").write_bytes(data)

    return setup


def dangling(rel: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        try:
            os.symlink(work / "home" / "nowhere.md", path)
        except OSError:
            pytest.skip("this system makes no symlinks")

    return setup


def home_file(rel: str, data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    return setup


def memory_is_a_file(work: Path) -> None:
    (work / "home" / "proj" / ".memory").write_bytes(b"not a folder\n")


GOOD_FILE = (
    b"---\ntitle: Plans\ncreated: '2026-01-01'\nupdated: '2026-01-02'\n---\n\n"
    b"## Old\n\nOld text.\n\nCovers: README.md | updated 2026-01-02 at no-commit\n"
)


CR_FILES = {
    "crlf": GOOD_FILE.replace(b"\n", b"\r\n"),
    "bom": b"\xef\xbb\xbf" + GOOD_FILE,
    "bom-and-crlf": b"\xef\xbb\xbf" + GOOD_FILE.replace(b"\n", b"\r\n"),
    "lone-cr-in-the-text": GOOD_FILE.replace(b"Old text", b"Old\rtext"),
    "crlf-without-a-final-newline": GOOD_FILE.replace(b"\n", b"\r\n").rstrip(b"\r\n"),
}


@pytest.mark.parametrize("case", list(CR_FILES))
@pytest.mark.parametrize("heading", ["The plan", "Old"], ids=["new-part", "replaced-part"])
def test_a_file_with_carriage_returns_or_a_bom_takes_a_part_as_python_takes_it(
    case, heading, lone, machine, tmp_path
):
    setup = with_body(BODY, memory_file("syntheses/plans.md", CR_FILES[case]))
    code, out, err = run_one(lone, machine, tmp_path, add(heading=heading), setup=setup)
    assert (code, err) == (0, "") and out.startswith("p:plans#")


def with_body(text: str, *steps: Callable[[Path], None]) -> Callable[[Path], None]:
    return both(body_of(text), *steps)


DEFERRED = {
    "missing-option": (["project-synthesis", "add", "plans", "H", "--paths", "src"], {}, None),
    "dash-value": (add(heading="-dash"), {}, None),
    "help": (["project-synthesis", "add", "--help"], {}, None),
    "extra-word": ([*add(), "more"], {}, None),
}


REFUSED = {
    "name-in-capitals": (add(name="Plans"), {}, None),
    "unknown-name": (add(name="notes"), {}, None),
    "missing-path": (add(paths="src/nowhere.py"), {}, None),
    "one-missing-path": (add(paths="src/a.py,nowhere"), {}, None),
    "path-through-a-file": (add(paths="src/a.py/x"), {}, None),
    "parent-path": (add(paths="../elsewhere"), {}, None),
    "inner-parent": (add(paths="src/../README.md"), {}, None),
    "absolute-path": (add(paths="/etc"), {}, None),
    "double-slash": (add(paths="src//a.py"), {}, None),
    "memory-path": (add(paths=".memory"), {}, memory("syntheses")),
    "inside-memory": (add(paths="./.memory/syntheses"), {}, memory("syntheses")),
    "backslash-path": (add(paths="src\\a.py"), {}, None),
    "no-path": (add(paths=" , "), {}, None),
    "heading-hash": (add(heading="# Title"), {}, None),
    "heading-symbols": (add(heading="!! .."), {}, None),
    "heading-blank": (add(heading="   "), {}, None),
    "heading-han-only": (add(heading="日本語"), {}, None),
    "heading-emoji-only": (add(heading="😀"), {}, None),
    "file-with-a-han-only-heading": (
        add(),
        {},
        with_body(
            BODY,
            memory_file(
                "syntheses/plans.md",
                GOOD_FILE
                + "\n## 日本語\n\nx\n\nCovers: README.md | updated 2026-01-02 at no-commit\n".encode(),
            ),
        ),
    ),
    "text-empty": (add(), {}, body_of("")),
    "text-heading": (add(), {}, body_of("Text\n\n## A heading\n\nmore\n")),
    "text-open-fence": (add(), {}, body_of("Text\n\n```\ncode\n")),
    "text-stamp": (
        add(),
        {},
        body_of("Text\nCovers: a | updated 2026-12-06 at no-commit\n"),
    ),
    "file-without-stamp": (
        add(),
        {},
        with_body(
            BODY, memory_file("syntheses/plans.md", GOOD_FILE.replace(b"Covers:", b"Cover:"))
        ),
    ),
    "file-without-title": (
        add(),
        {},
        with_body(
            BODY, memory_file("syntheses/plans.md", GOOD_FILE.replace(b"title: Plans\n", b""))
        ),
    ),
    "file-repeated-handle": (
        add(),
        {},
        with_body(
            BODY,
            memory_file(
                "syntheses/plans.md",
                GOOD_FILE
                + b"\n## Old\n\nAgain.\n\nCovers: README.md | updated 2026-01-02 at no-commit\n",
            ),
        ),
    ),
    "file-with-a-title-that-is-a-number": (
        add(),
        {},
        with_body(
            BODY, memory_file("syntheses/plans.md", GOOD_FILE.replace(b"title: Plans", b"title: 3"))
        ),
    ),
    "file-without-frontmatter": (
        add(),
        {},
        with_body(BODY, memory_file("syntheses/plans.md", b"## Old\n\nno frontmatter\n")),
    ),
    "file-with-a-second-part-without-stamp": (
        add(),
        {},
        with_body(BODY, memory_file("syntheses/plans.md", GOOD_FILE + b"\n## Other\n\ntext\n")),
    ),
    "text-refused-before-file": (
        add(),
        {},
        with_body("", memory_file("syntheses/plans.md", GOOD_FILE.replace(b"Covers:", b"Cover:"))),
    ),
    "file-refused-after-path": (
        add(paths="../x"),
        {},
        with_body(
            BODY, memory_file("syntheses/plans.md", GOOD_FILE.replace(b"Covers:", b"Cover:"))
        ),
    ),
    "file-with-an-empty-frontmatter": (
        add(),
        {},
        with_body(BODY, memory_file("syntheses/plans.md", b"---\n---\n\n## Old\n\nx\n")),
    ),
    "file-with-a-list-frontmatter": (
        add(),
        {},
        with_body(BODY, memory_file("syntheses/plans.md", b"---\n- a\n---\n\n## Old\n\nx\n")),
    ),
    "colon-path": (add(paths="a:b"), {}, None),
    "path-before-secret": (add(paths="../x", heading="password: hunter2hunter2"), {}, None),
    "secret-before-heading": (add(heading="# password: hunter2hunter2"), {}, None),
    "path-before-heading": (add(paths="../x", heading="# Title"), {}, None),
    "heading-before-text": (add(heading="# Title"), {}, body_of("")),
    "heading-before-fence": (add(heading="!!"), {}, body_of("```\n")),
    "text-heading-before-fence": (add(), {}, body_of("## A\n```\n")),
    "double-quote-path": (add(paths='it\'s "x"'), {}, None),
}


def junction(rel: str, target: str) -> Callable[[Path], None]:
    """A Windows junction at `.memory/<rel>` to the folder `home/<target>`: Python's `is_link` counts it as a link,
    and making one needs no privilege (the case is skipped elsewhere)."""

    def setup(work: Path) -> None:
        if sys.platform != "win32":
            pytest.skip("junctions are Windows folders")
        path = work / "home" / "proj" / ".memory" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        goal = work / "home" / target
        goal.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["cmd", "/c", "mklink", "/J", str(path), str(goal)], check=True, capture_output=True
        )

    return setup


LINKED = {
    "syntheses-is-a-junction": (add(), {}, with_body(BODY, junction("syntheses", "away"))),
    "memory-is-a-link": (add(), {}, with_body(BODY, link("", "away", directory=True))),
    "syntheses-is-a-link": (add(), {}, with_body(BODY, link("syntheses", "away", directory=True))),
    "memory-link-to-a-folder-with-the-file": (
        add(),
        {},
        with_body(
            BODY,
            home_file("away/syntheses/plans.md", GOOD_FILE),
            link("", "away", directory=True),
        ),
    ),
    "memory-link-to-a-folder-with-syntheses": (
        add(),
        {},
        with_body(
            BODY,
            home_file("away/syntheses/other.md", GOOD_FILE),
            link("", "away", directory=True),
        ),
    ),
    "syntheses-link-to-a-folder-with-the-file": (
        add(),
        {},
        with_body(
            BODY,
            home_file("away/plans.md", GOOD_FILE),
            link("syntheses", "away", directory=True),
        ),
    ),
    "syntheses-link-to-a-folder-without-it": (
        add(),
        {},
        with_body(
            BODY,
            home_file("away/other.md", GOOD_FILE),
            link("syntheses", "away", directory=True),
        ),
    ),
    "file-is-a-link": (
        add(),
        {},
        with_body(BODY, link("syntheses/plans.md", "away/p.md", directory=False)),
    ),
    "file-is-a-dangling-link": (add(), {}, with_body(BODY, dangling("syntheses/plans.md"))),
}


@pytest.mark.parametrize(
    "args",
    [
        [w.replace("--paths", "--pat") for w in add()],
        ["project-synthesis", "add", "plans", "H", "--paths=src", "--body-file", "body.txt"],
        [*add(), "--paths", "docs"],
    ],
    ids=["abbreviated", "equals-form", "repeated-option"],
)
def test_an_abbreviated_repeated_or_equals_form_option_is_read_natively(
    args, lone, machine, tmp_path
):
    code, _, err = run_one(lone, machine, tmp_path, args)
    assert code == 0, err


def links_of(work: Path) -> dict[str, str]:
    """Every symbolic link under the machine and where it points (`WORK` for the machine itself)."""
    return {
        path.relative_to(work).as_posix(): os.readlink(path).replace(str(work), "WORK")
        for path in sorted(work.rglob("*"))
        if path.is_symlink() and ".git" not in path.relative_to(work).parts
    }


@pytest.mark.parametrize("case", list(LINKED))
def test_a_link_on_the_way_is_refused_in_pythons_words_and_nothing_is_written(
    case, lone, machine, tmp_path
):
    args, env, setup = LINKED[case]
    calls = [Call(args, env=env)]
    seen = []
    for command, name in (([str(LAUNCHER)], "python"), (lone, "rust")):
        work = reset(machine, tmp_path / name)
        setup(work)
        before = (snapshot(work), links_of(work))
        [(code, out, err)] = execute(command, machine, work, calls)
        assert (snapshot(work), links_of(work)) == before, f"{name} wrote through a link"
        seen.append((code, out, err.replace(str(work), "WORK")))
    assert seen[0] == seen[1]
    code, out, err = seen[1]
    assert (code, out) == (2, "")
    assert err.startswith("mem: refused: ") and err.endswith(" is a symlink\n")


# Python refuses with status 2 and `cannot read the body`: the binary keeps the status, the value and the lack of writes;
# a file that is not UTF-8 is worded by the binary itself (Python prints the codec's words).
UNREADABLE_TEXT = {
    "text-missing": (add(body="nowhere.txt"), None, ["nowhere.txt"]),
    "text-directory": (add(body="src"), None, ["src"]),
    "text-not-utf8": (add(), raw_body(b"caf\xe9\n"), ["body.txt", "UTF-8"]),
}


@pytest.mark.parametrize("case", list(UNREADABLE_TEXT))
def test_a_text_that_cannot_be_read_is_refused_with_status_2_and_no_write(
    case, lone, machine, tmp_path
):
    args, setup, names = UNREADABLE_TEXT[case]
    steps = [setup] if setup is not None else []
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args)], with_body(BODY, *steps), refused_naming=names
    )
    assert code == 2 and not out and "cannot read the body" in err


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env, setup = DEFERRED[case]
    steps = [body_of(BODY), *([setup] if setup is not None else [])]
    defers(
        (lone, beside, machine, tmp_path),
        args,
        env=env,
        setup=both(*steps),
    )


UNWRITABLE = {
    "memory-is-a-file": (add(), {}, with_body(BODY, memory_is_a_file)),
    "file-is-a-folder": (add(), {}, with_body(BODY, memory("syntheses", "plans.md"))),
    "syntheses-is-a-file": (add(), {}, with_body(BODY, memory_file("syntheses", b"x"))),
}


@pytest.mark.parametrize("case", list(UNWRITABLE))
def test_a_file_that_cannot_be_made_is_refused(case, lone, machine, tmp_path):
    args, _, setup = UNWRITABLE[case]
    assert setup is not None
    call = Call(args)
    answered(lone, machine, tmp_path, call, both(body_of(BODY), setup), 2, "is not a file")


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_answered_natively_in_pythons_words(case, lone, machine, tmp_path):
    args, env, setup = REFUSED[case]
    if case == "colon-path" and sys.platform == "win32":
        pytest.skip("pathlib joins a drive-relative path differently there: Python's to refuse")
    steps = [body_of(BODY), *([setup] if setup is not None else [])]
    code, out, err = run_one(lone, machine, tmp_path, args, env=env, setup=both(*steps))
    assert code in {2, 4} and not out and err.startswith("mem: ")


def test_a_heading_of_dashes_is_read_and_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, add(heading="--- !!"), setup=body_of(BODY))
    assert code == 2 and not out and "no letters or digits" in err


def test_a_call_outside_a_project_is_refused(lone, machine, tmp_path):
    call = Call(add(body="../proj/body.txt"), where="elsewhere")
    answered(lone, machine, tmp_path, call, body_of(BODY), 2, "not inside a project")


SECRETS = {
    "heading-secret": (add(heading="password: hunter2hunter2"), body_of(BODY)),
    "text-secret": (add(), body_of("api_key = 'sk-abcdefghijklmnopqrstuvwxyz0123456789'\n")),
    "text-password": (add(), body_of("password: hunter2hunter2\n")),
}


@pytest.mark.parametrize("case", list(SECRETS))
def test_a_secret_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    args, setup = SECRETS[case]
    code, out, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert code != 0 and not out and err.startswith("mem: ")


def test_a_secret_on_standard_input_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, add(body="-"), stdin="password: hunter2hunter2\n", setup=None
    )
    assert code != 0 and not out and err.startswith("mem: ")


@pytest.mark.parametrize(
    "text",
    [
        "",
        "\n",
        "Text\n## Heading\n",
        "```\nopen\n",
        "Covers: a | updated 2026-12-06 at no-commit\n",
    ],
    ids=repr,
)
def test_a_refused_text_on_standard_input_is_answered_natively(text, lone, machine, tmp_path):
    """The input is given, not inherited: an inherited stdin differs per runner."""
    code, out, err = run_one(lone, machine, tmp_path, add(body="-"), stdin=text, setup=None)
    assert code == 2 and not out and err.startswith("mem: ")


def test_a_path_refused_after_standard_input_is_read_is_answered_natively(lone, machine, tmp_path):
    args = add(paths="../x", body="-")
    code, out, err = run_one(lone, machine, tmp_path, args, stdin=BODY, setup=None)
    assert code == 2 and not out and err.startswith("mem: invalid path '../x'")


def test_a_store_option_that_cannot_be_resolved_is_refused(lone, machine, tmp_path):
    call = Call(["--root", "~nobody-here/x", *add()])
    answered(lone, machine, tmp_path, call, body_of(BODY), 2, "give --root or MEM_STORE")
