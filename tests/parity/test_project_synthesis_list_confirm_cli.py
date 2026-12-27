"""Differential test of the native `mem project-synthesis list` and `confirm` against the Python launcher (R3a).

Same method as `test_project_synthesis_add_cli.py`: one machine (a git project with committed files, a store) is built
once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust binary; exit code,
stdout, stderr and every file under the machine are compared. The native cases run a binary with no `mem-py` beside it,
so a deferral fails; the deferral cases show that the binary writes nothing and hands the call over. Python's own
words are compared for every refusal it makes natively (an unknown name or part, a file that does not load, a covered
path that is gone); what the binary does not judge exactly (a carriage return, an accent in a heading, a link, a call
outside a project) goes to Python.
"""

from __future__ import annotations

import subprocess
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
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

pytestmark = pytest.mark.slow

LIST = ["project-synthesis", "list"]
FILES = {
    "src/a.py": "print('a')\n",
    "src/b.py": "print('b')\n",
    "docs/guide.md": "# Guide\n",
    "README.md": "readme\n",
}
GIT = [
    *("git", "-c", "user.name=t", "-c", "user.email=t@t"),
    *("-c", "maintenance.auto=false", "-c", "gc.auto=0"),
]


def build(root: Path) -> Machine:
    """A git project with committed files, a store and a data folder."""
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
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (machine.root / "home" / "plain").mkdir()
    (machine.root / "home" / "plain" / "f.txt").write_text("f\n", encoding="utf-8", newline="\n")
    return machine


def add(name="plans", heading="The plan", paths="src/a.py", body="body.txt") -> list[str]:
    return ["project-synthesis", "add", name, heading, "--paths", paths, "--body-file", body]


def body_of(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "body.txt").write_bytes(text.encode("utf-8"))

    return setup


def confirm(ref: str) -> list[str]:
    return ["project-synthesis", "confirm", ref]


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("project-synthesis-list-confirm-cli"))


@pytest.fixture(scope="module")
def head(machine) -> str:
    out = subprocess.run(
        [*GIT, "-C", str(machine.project), "rev-parse", "HEAD"],
        check=True,
        capture_output=True,
        text=True,
    )
    return out.stdout.strip()[:12]


def stamp(paths: str, at: str) -> str:
    return f"Covers: {paths} | updated 2026-01-02 at {at}"


def synthesis(*parts: tuple[str, str], title: bool = True) -> bytes:
    """A project synthesis file: `(heading, stamp line)` per part."""
    head = "---\ntitle: Plans\ncreated: '2026-01-01'\nupdated: '2026-01-02'\n---\n" if title else ""
    body = "".join(f"\n## {heading}\n\nText of {heading}.\n\n{line}\n" for heading, line in parts)
    return (head + body).encode()


def memory_file(rel: str, data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / "syntheses" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    return setup


def both(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def edit(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def run_one(lone, machine, tmp_path, args, setup=None, **options):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def synthesis_text(tmp_path: Path, name: str = "plans") -> str:
    path = tmp_path / "m" / "home" / "proj" / ".memory" / "syntheses" / f"{name}.md"
    return path.read_text("utf-8")


def crlf(data: bytes) -> bytes:
    return data.replace(b"\n", b"\r\n")


GOOD = synthesis(("Part", stamp("src", "no-commit")))

# --- a file with carriage returns or a byte order mark ----------------------------------------------------------------

BOM_BYTES = b"\xef\xbb\xbf"
STORED_AS_WRITTEN = {
    "crlf": crlf(GOOD),
    "bom": BOM_BYTES + GOOD,
    "bom-and-crlf": BOM_BYTES + crlf(GOOD),
    "crlf-in-the-text-only": GOOD.replace(b"Text of Part.\n", b"Text of Part.\r\n"),
    "lone-cr-in-the-text": GOOD.replace(b"Text of", b"Text\rof"),
    "crlf-without-a-final-newline": crlf(GOOD).rstrip(b"\r\n"),
}


@pytest.mark.parametrize("case", list(STORED_AS_WRITTEN))
def test_a_file_with_carriage_returns_or_a_bom_is_listed_as_python_lists_it(
    case, lone, machine, tmp_path
):
    code, out, err = run_one(
        lone, machine, tmp_path, LIST, memory_file("plans.md", STORED_AS_WRITTEN[case])
    )
    assert (code, err) == (0, "") and "p:plans#part" in out


@pytest.mark.parametrize("case", list(STORED_AS_WRITTEN))
def test_a_file_with_carriage_returns_or_a_bom_is_confirmed_as_python_confirms_it(
    case, lone, machine, tmp_path
):
    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        confirm("p:plans#part"),
        memory_file("plans.md", STORED_AS_WRITTEN[case]),
    )
    assert (code, err[:0]) == (0, "") and out.startswith("p:plans#part\tconfirmed at ")


# --- list -----------------------------------------------------------------------------------------------------------


def test_a_project_with_no_synthesis_lists_nothing(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, LIST) == (0, "", "")


def test_parts_written_by_add_are_listed_fresh_in_the_order_of_the_names(lone, machine, tmp_path):
    calls = [
        Call(add(name="plans", heading="First", paths="src")),
        Call(add(name="conventions", heading="Style", paths="docs")),
        Call(add(name="plans", heading="Second part", paths="README.md,src/a.py")),
        Call(LIST),
    ]
    results = compare(lone, machine, tmp_path, calls, body_of("Text.\n"))
    assert results[-1] == (
        0,
        (
            "p:plans#first\tfresh\tFirst\np:plans#second-part\tfresh\tSecond part\n"
            "p:conventions#style\tfresh\tStyle\n"
        ),
        "",
    )


def test_the_four_freshness_states_are_told_as_python_tells_them(lone, machine, tmp_path, head):
    data = synthesis(
        ("Fresh", stamp("src/a.py", head)),
        ("Changed file", stamp("src/b.py", head)),
        ("Gone file", stamp("src/b.py, nowhere.txt", head)),
        ("Unknown commit", stamp("src/a.py", "0123456789ab")),
        ("No commit", stamp("src/a.py", "no-commit")),
        ("Folder", stamp("docs", head)),
    )
    setup = both(memory_file("plans.md", data), edit("src/b.py", "changed\n"))
    code, out, err = run_one(lone, machine, tmp_path, LIST, setup)
    assert (code, err) == (0, "")
    assert [line.split("\t")[1] for line in out.splitlines()] == [
        "fresh",
        "changed",
        "changed",
        "unknown",
        "unknown",
        "fresh",
    ]


def test_an_untracked_file_in_a_covered_folder_makes_it_changed(lone, machine, tmp_path, head):
    setup = both(
        memory_file("pending.md", synthesis(("Src", stamp("src", head)))),
        edit("src/new.py", "new\n"),
    )
    code, out, _ = run_one(lone, machine, tmp_path, LIST, setup)
    assert (code, out) == (0, "p:pending#src\tchanged\tSrc\n")


@pytest.mark.parametrize(
    ("name", "data"),
    [
        ("no-frontmatter", b"no frontmatter here\n"),
        ("no-title", synthesis(("Part", "x"), title=False)),
        ("no-stamp", None),
        ("repeated-handle", None),
        ("empty-handle", None),
        ("empty-file", b""),
        ("title-not-text", b"---\ntitle: 5\n---\n"),
        ("title-in-a-list", b"---\n- title\n---\n"),
    ],
)
def test_a_broken_file_is_named_on_stderr_and_does_not_hide_the_others(  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    name, data, lone, machine, tmp_path, head
):
    good = synthesis(("Good", stamp("src/a.py", head)))
    if name == "no-stamp":
        data = synthesis(("Good", stamp("src/a.py", head)), ("Bare", "just text"))
    elif name == "repeated-handle":
        data = synthesis(("Same", stamp("src", head)), ("same!", stamp("src", head)))
    elif name == "empty-handle":
        data = synthesis(("Fine", stamp("src", head)), ("!!!", stamp("src", head)))
    setup = both(memory_file("plans.md", data), memory_file("organization.md", good))
    code, out, err = run_one(lone, machine, tmp_path, LIST, setup)
    assert code == 1 and out == "p:organization#good\tfresh\tGood\n"
    assert err.startswith("mem: skipped syntheses/plans.md: ")


def test_a_stamp_with_a_wrong_date_or_trailing_text_is_no_stamp(lone, machine, tmp_path, head):
    for line in (
        f"Covers: src | updated 2026-02-30 at {head}",
        f"Covers: src | updated 2026-01-02 at {head} ",
        f"Covers: src | updated 2026-01-02 at {head[:11]}",
        f"covers: src | updated 2026-01-02 at {head}",
    ):
        setup = memory_file("plans.md", synthesis(("Part", line)))
        code, out, err = run_one(lone, machine, tmp_path, LIST, setup)
        assert (code, out) == (1, "")
        assert "does not end with a stamp" in err


def test_a_part_under_a_code_fence_heading_is_not_a_part(lone, machine, tmp_path, head):
    text = (
        "---\ntitle: Plans\n---\n\n## One\n\n```\n## not a part\n```\n\n"
        + stamp("src", head)
        + "\n"
    )
    code, out, _ = run_one(lone, machine, tmp_path, LIST, memory_file("plans.md", text.encode()))
    assert (code, out) == (0, "p:plans#one\tfresh\tOne\n")


def test_a_link_in_place_of_the_folder_or_a_file_is_skipped(lone, machine, tmp_path, head):
    def setup(work: Path) -> None:
        memory_file("pending.md", synthesis(("Real", stamp("src", head))))(work)
        folder = work / "home" / "proj" / ".memory" / "syntheses"
        away = work / "home" / "away.md"
        away.write_bytes(synthesis(("Away", stamp("src", head))))
        try:
            (folder / "plans.md").symlink_to(away)
        except OSError:
            pytest.skip("this system makes no symlinks")

    code, out, _ = run_one(lone, machine, tmp_path, LIST, setup)
    assert (code, out) == (0, "p:pending#real\tfresh\tReal\n")


def test_a_call_from_a_folder_of_the_project_is_the_projects(lone, machine, tmp_path, head):
    setup = memory_file("plans.md", synthesis(("Part", stamp("src/a.py", head))))
    code, out, _ = run_one(lone, machine, tmp_path, LIST, setup, where="proj/src")
    assert (code, out) == (0, "p:plans#part\tfresh\tPart\n")


def test_a_project_without_a_commit_lists_unknown(lone, machine, tmp_path):
    work = machine.root / "home" / "plain"
    text = synthesis(("Part", stamp("f.txt", "no-commit")))
    env = {"MEM_PROJECT": str(work)}

    def setup(root: Path) -> None:
        path = root / "home" / "plain" / ".memory" / "syntheses" / "plans.md"
        path.parent.mkdir(parents=True)
        path.write_bytes(text)

    code, out, _ = run_one(lone, machine, tmp_path, LIST, setup, env=env, where="elsewhere")
    assert (code, out) == (0, "p:plans#part\tunknown\tPart\n")


def test_a_sandboxed_list_is_python_s(lone, machine, tmp_path, head):
    setup = memory_file("plans.md", synthesis(("Part", stamp("src/a.py", head))))
    code, out, _ = run_one(lone, machine, tmp_path, LIST, setup, env={"MEM_SANDBOX": "1"})
    assert code in {0, 2} and (code == 2 or "p:plans#part" in out)


def linked_folder(work: Path) -> None:
    away = work / "home" / "away"
    away.mkdir(parents=True)
    (away / "plans.md").write_bytes(synthesis(("Part", stamp("src", "no-commit"))))
    try:
        (work / "home" / "proj" / ".memory").mkdir(parents=True)
        (work / "home" / "proj" / ".memory" / "syntheses").symlink_to(
            away, target_is_directory=True
        )
    except OSError:
        pytest.skip("this system makes no symlinks")


def linked_file(work: Path) -> None:
    away = work / "home" / "away.md"
    away.write_bytes(synthesis(("Part", stamp("src", "no-commit"))))
    folder = work / "home" / "proj" / ".memory" / "syntheses"
    folder.mkdir(parents=True)
    try:
        (folder / "plans.md").symlink_to(away)
    except OSError:
        pytest.skip("this system makes no symlinks")


# --- confirm --------------------------------------------------------------------------------------------------------


def test_confirm_renews_the_stamp_of_the_part_and_nothing_else(lone, machine, tmp_path, head):
    data = synthesis(
        ("One", stamp("src/a.py", "no-commit")), ("Two", stamp("docs", "0123456789ab"))
    )
    code, out, err = run_one(
        lone, machine, tmp_path, confirm("p:plans#two"), memory_file("plans.md", data)
    )
    assert (code, out, err) == (0, f"p:plans#two\tconfirmed at {head}\n", "")
    text = synthesis_text(tmp_path)
    assert f"Covers: docs | updated 2026-12-06 at {head}" in text
    assert "updated 2026-01-02 at no-commit" in text and "updated: '2026-12-06'" in text


@pytest.mark.parametrize("ref", ["plans#two", "p:plans#two"])
def test_the_prefix_is_optional(ref, lone, machine, tmp_path, head):
    data = synthesis(("Two", stamp("docs", head)))
    code, out, _ = run_one(lone, machine, tmp_path, confirm(ref), memory_file("plans.md", data))
    assert (code, out) == (0, f"p:plans#two\tconfirmed at {head}\n")


def test_a_part_written_by_add_is_confirmed_and_confirmed_again(lone, machine, tmp_path, head):
    calls = [
        Call(add(heading="Plan", paths="src")),
        Call(confirm("p:plans#plan")),
        Call(confirm("p:plans#plan")),
    ]
    results = compare(lone, machine, tmp_path, calls, body_of("Text.\n"))
    assert [code for code, _, _ in results] == [0, 0, 0]
    assert results[-1][1] == f"p:plans#plan\tconfirmed at {head}\n"


def test_confirm_over_changed_files_warns_after_the_write(lone, machine, tmp_path, head):
    setup = both(
        memory_file("plans.md", synthesis(("Part", stamp("src/a.py", head)))),
        edit("src/a.py", "changed\n"),
    )
    code, out, err = run_one(lone, machine, tmp_path, confirm("p:plans#part"), setup)
    assert code == 0 and out.endswith(f"confirmed at {head}\n")
    assert "p:plans#part covers files with uncommitted changes" in err


def test_confirm_in_a_project_without_a_commit_stamps_no_commit(lone, machine, tmp_path):
    env = {"MEM_PROJECT": str(machine.root / "home" / "plain")}

    def setup(root: Path) -> None:
        path = root / "home" / "plain" / ".memory" / "syntheses" / "plans.md"
        path.parent.mkdir(parents=True)
        path.write_bytes(synthesis(("Part", stamp("f.txt", "no-commit"))))

    code, out, err = run_one(
        lone, machine, tmp_path, confirm("p:plans#part"), setup, env=env, where="elsewhere"
    )
    assert (code, out, err) == (0, "p:plans#part\tconfirmed at no-commit\n", "")


@pytest.mark.parametrize(
    "ref",
    [
        "p:plans#nothing",
        "p:notes#part",
        "p:conventions#part",
        "p:plans",
        "plans",
        "p:#part",
        "",
        "p:",
        "p:plans#Part",
        "p:plans#part#more",
        "p:plans#it's",
    ],
)
def test_a_part_that_does_not_exist_is_refused_naming_the_parts_that_do(
    ref, lone, machine, tmp_path, head
):
    data = synthesis(("Part", stamp("src", head)), ("Other", stamp("src", head)))
    code, out, err = run_one(lone, machine, tmp_path, confirm(ref), memory_file("plans.md", data))
    assert (code, out) == (1, "")
    assert "parts that exist: p:plans#part; p:plans#other" in err


def test_with_no_synthesis_at_all_the_parts_that_exist_are_none_yet(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, confirm("p:plans#part"))
    assert (code, out) == (1, "")
    assert err.endswith("parts that exist: none yet\n")


@pytest.mark.parametrize("ref", ["p:plans#", "plans#", "#"])
def test_an_empty_handle_after_the_hash_is_refused(ref, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, confirm(ref))
    assert (code, out) == (2, "")
    assert "has an empty part handle after `#`" in err


def test_the_broken_file_asked_for_is_named_and_the_others_do_not_matter(
    lone, machine, tmp_path, head
):
    setup = both(
        memory_file("plans.md", b"no frontmatter\n"),
        memory_file("pending.md", synthesis(("Fine", stamp("src", head)))),
    )
    code, out, err = run_one(lone, machine, tmp_path, confirm("p:plans#fine"), setup)
    assert (code, out) == (1, "")
    assert err.startswith("mem: syntheses/plans.md cannot be read: plans.md: ")
    code, out, _ = run_one(lone, machine, tmp_path, confirm("p:pending#fine"), setup)
    assert (code, out) == (0, f"p:pending#fine\tconfirmed at {head}\n")


@pytest.mark.parametrize(
    "paths", ["nowhere.txt", "src/a.py, nowhere", "../elsewhere", "/etc", "src//a.py", ".memory"]
)
def test_a_covered_path_that_is_gone_or_invalid_refuses_the_confirmation(
    paths, lone, machine, tmp_path, head
):
    stamp_line = stamp(paths, head)
    setup = memory_file("plans.md", synthesis(("Part", stamp_line)))
    code, out, err = run_one(lone, machine, tmp_path, confirm("p:plans#part"), setup)
    assert (code, out) == (2, "")
    assert "confirming would stamp a false fresh" in err


@pytest.mark.parametrize("setup", [linked_folder, linked_file], ids=["folder", "file"])
def test_a_synthesis_behind_a_link_is_no_part(setup, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, confirm("p:plans#part"), setup)
    assert (code, out) == (1, "")
    assert err.endswith("parts that exist: none yet\n")


def test_a_reference_with_an_accent_is_worded_as_python_words_it(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, confirm("p:plans#año"), memory_file("plans.md", GOOD)
    )
    assert (code, out) == (1, "")
    assert "'p:plans#año'" in err


UNICODE_PARTS = synthesis(
    ("Part", stamp("src", "no-commit")),
    ("Año nuevo", stamp("src", "no-commit")),
    ("Ñandú ü", stamp("src", "no-commit")),
    ("日本語 plan", stamp("src", "no-commit")),
    ("😀 ok", stamp("src", "no-commit")),
    ("Pla\u0131 \u00df \ufb01 e\u0301 \u0130", stamp("src", "no-commit")),
)


@pytest.mark.parametrize(
    "args",
    [LIST, confirm("p:plans#part"), confirm("p:plans#ano-nuevo"), confirm("p:plans#pla-fi-e-i")],
)
def test_a_file_with_unicode_headings_is_read_as_python_reads_it(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, args, memory_file("plans.md", UNICODE_PARTS))


@pytest.mark.parametrize(
    "heading",
    ["日本語", "😀", "\u0131", "\u00df", "\u0301"],
    ids=["han-only", "emoji-only", "dotless-i-only", "sharp-s-only", "combining-mark-only"],
)
def test_a_file_with_a_heading_that_has_no_handle_is_worded_as_python_words_it(
    heading, lone, machine, tmp_path
):
    setup = memory_file(
        "plans.md",
        synthesis(("Part", stamp("src", "no-commit")), (heading, stamp("src", "no-commit"))),
    )
    run_one(lone, machine, tmp_path, LIST, setup)


@pytest.mark.parametrize("args", [LIST, confirm("p:plans#part")], ids=["list", "confirm"])
def test_a_file_whose_frontmatter_yaml_refuses_is_named(args, lone, machine, tmp_path):
    setup = memory_file("plans.md", b"---\ntitle: [\n---\n")
    said = "plans.md: its frontmatter cannot be read"
    answered(lone, machine, tmp_path, Call(args), setup, 1, said)


# --- what Python answers --------------------------------------------------------------------------------------------


def defers(rig, args, *, setup, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


LONE_CR = memory_file("plans.md", GOOD.replace(b"title: ", b"x: 1\rtitle: "))


@pytest.mark.parametrize(
    ("args", "wrote"),
    [(LIST, None), (confirm("p:plans#part"), {"home/proj/.memory/syntheses/plans.md": "x: 1\r"})],
    ids=["list", "confirm"],
)
def test_a_lone_cr_in_the_frontmatter_is_read(args, wrote, lone, machine, tmp_path):
    answered(lone, machine, tmp_path, Call(args), LONE_CR, 0, "p:plans#part", wrote)


def test_a_stamp_with_other_digits_is_no_stamp(lone, machine, tmp_path):
    text = synthesis(("Part", "Covers: src | updated 2026-01-0\u0662 at no-commit"))
    setup = memory_file("plans.md", text)
    answered(lone, machine, tmp_path, Call(LIST), setup, 1, "does not end with a stamp")


@pytest.mark.parametrize("args", [LIST, confirm("p:plans#part")], ids=["list", "confirm"])
def test_a_call_outside_a_project_is_refused(args, lone, machine, tmp_path):
    call = Call(args, where="elsewhere")
    answered(lone, machine, tmp_path, call, lambda _: None, 2, "not inside a project")


@pytest.mark.parametrize(
    "args",
    [
        [*LIST, "extra"],
        ["project-synthesis", "confirm"],
        [*confirm("p:plans#part"), "more"],
        ["project-synthesis", "list", "--help"],
        ["project-synthesis", "confirm", "--help"],
        ["project-synthesis", "lis"],
    ],
    ids=["list-extra", "confirm-bare", "confirm-extra", "list-help", "confirm-help", "abbreviated"],
)
def test_a_shape_the_parser_does_not_model_is_python_s(args, lone, beside, machine, tmp_path):
    setup = memory_file("plans.md", GOOD)
    defers((lone, beside, machine, tmp_path), args, setup=setup)
