"""Differential test of the native `mem memories` listing (Task 10g of the Rust port plan).

Same method as `test_curate_cli.py`: a machine (a project, a store with global memories, a registered second
project, a data folder) is built per record set; each case runs the command through `mem-py` and the lone Rust
binary on a fresh copy, and exit code, stdout, stderr and every file are compared. The deferral cases show the
binary writes nothing and hands the call over: odd argv forms, a link file Python reports a problem about, a non-ASCII name, a memory file that cannot
be read, a long hyphenated claim that `--pretty --full` would wrap.
"""

from __future__ import annotations

import json
import os
import subprocess
from importlib import import_module
from typing import TYPE_CHECKING

import pytest
from parity.rules_store import day, write
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    environment,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow


def fields(claim: str, **extra: object) -> dict[str, object]:
    base: dict[str, object] = {
        "kind": "lesson",
        "claim": claim,
        "created": day(-5),
        "observed": 2,
        "status": "active",
    }
    return base | extra


def mixed_project(folder: Path) -> None:
    write(folder, "plain", **fields("A plain lesson about caches"))
    write(folder, "topical-a", **fields("First topical lesson", topic="cache", created=day(-9)))
    write(folder, "topical-b", **fields("Second topical lesson", topic="cache", created=day(-3)))
    write(folder, "topical-c", **fields("Other topical lesson", topic="api", kind="pitfall"))
    write(folder, "state-old", **fields("The migration is running", kind="state", created=day(-30)))
    write(folder, "state-new", **fields("The migration is done", kind="state", created=day(-1)))
    write(folder, "undated", **fields("Without a creation day", created=None, observed=7))
    write(folder, "cold", **fields("Ended a month ago", valid_until=day(-30)))
    write(folder, "forgotten-by-age", **fields("Ended long ago", valid_until=day(-100)))
    write(folder, "future", **fields("Still valid for a while", valid_until=day(20)))
    write(folder, "refuted", **fields("A refuted claim", status="refuted", refuted=day(-4)))
    write(folder, "forgotten", **fields("A forgotten claim", status="forgotten"))
    write(folder, "web-one", **fields("Found on the web", origin="web", kind="finding"))
    write(
        folder,
        "unconfirmed",
        **fields("Seen in one session", origin="transcript", sources=["session s1"], topic="api"),
    )
    write(
        folder,
        "confirmed",
        **fields("Confirmed by the owner", origin="transcript", owner_confirmed=day(-2)),
    )
    write(folder, "spaced", **fields("Tabs\tand   spaces\nin a claim " + "long " * 60))


def mixed_global(folder: Path) -> None:
    write(folder, "g-plain", **fields("A global lesson", topic="cache", created=day(-12)))
    write(folder, "g-decision", **fields("A global decision", kind="decision"))
    write(folder, "g-cold", **fields("A cold global one", valid_until=day(-20)))
    write(
        folder,
        "g-quarantined",
        **fields("Not yet corroborated", origin="transcript", sources=["session s9"]),
    )
    write(
        folder,
        "g-quarantined-lapsed",
        **fields(
            "Lapsed while in quarantine " + "wide " * 30,
            origin="transcript",
            sources=["session s8"],
            topic="cache",
            valid_until=day(-3),
        ),
    )


def many_project(folder: Path) -> None:
    for n in range(62):
        write(
            folder,
            f"item-{n:02d}",
            **fields(
                f"Numbered lesson {n}", created=day(-(n % 17)), topic=f"t{n % 4}" if n % 5 else None
            ),
        )


SETS = {"mixed": (mixed_project, mixed_global), "many": (many_project, mixed_global)}


def build(root: Path, project, global_) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    (machine.store / "memories").mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    project(machine.project / ".memory")
    global_(machine.store / "memories")
    other = machine.root / "home" / "other"
    mixed_global(other / ".memory")
    write(other / ".memory", "o-only", **fields("Only in the other project", topic="misc"))
    return machine


def register_other(work: Path) -> None:
    data = work / "home" / "data"
    data.mkdir(parents=True, exist_ok=True)
    entry = {"path": str(work / "home" / "other"), "seen": "2026-12-01"}
    (data / "projects.json").write_text(json.dumps({"other": entry}), encoding="utf-8")


@pytest.fixture(scope="module", params=list(SETS))
def world(request, tmp_path_factory) -> tuple[str, Machine]:
    return request.param, build(tmp_path_factory.mktemp("memories-cli"), *SETS[request.param])


NATIVE = [
    [],
    ["--global"],
    ["--all"],
    ["--dead"],
    ["--dead", "--all"],
    ["--names"],
    ["--names", "--pretty", "--all"],
    ["--pretty"],
    ["--full"],
    ["--full", "--dead", "--all"],
    ["--kind", "state"],
    ["--kind", "lesson", "--all", "--full"],
    ["--limit", "3"],
    ["--limit", "3", "--offset", "2", "--pretty"],
    ["--limit", "1", "--offset", "1", "--all", "--dead", "--kind", "lesson", "--names"],
    ["--limit", "0"],
    ["--offset", "100"],
    ["--limit", "0", "--offset", "2"],
    ["--names", "--offset", "2"],
    ["--limit", "3", "--offset", "100"],
    ["--limit", "2", "--offset", "1", "--names", "--all"],
    ["--kind", "state", "--offset", "1"],
    ["--kind", "decision", "--all"],
    ["--kind", "constraint", "--all"],
    ["--kind", "pitfall", "--all"],
    ["--kind", "finding", "--all"],
    ["--kind", "document", "--all"],
    ["--project", "other"],
    ["--project", "other", "--full", "--dead"],
    ["--glob"],
    ["--limit=3"],
    ["--dead", "--dead"],
    ["--quarantine"],
    ["--quarantine", "--global"],
    ["--quarantine", "--all"],
    ["--quarantine", "--global", "--dead"],
    ["--quarantine", "--global", "--full"],
    ["--quarantine", "--global", "--names", "--pretty"],
    ["--quarantine", "--all", "--kind", "lesson", "--pretty"],
    ["--quarantine", "--global", "--limit", "1"],
    ["--quarantine", "--project", "other"],
    ["--pretty", "--full"],
    ["--pretty", "--full", "--all", "--dead"],
    ["--pretty", "--full", "--names"],
    ["--pretty", "--full", "--quarantine", "--global"],
    ["--pretty", "--full", "--limit", "2", "--offset", "1"],
]

# `shutil.get_terminal_size` reads COLUMNS first; without it a pipe gets 100.
COLUMNS = {
    "40": ["--pretty", "--full", "--all"],
    "9": ["--pretty", "--full", "--all", "--dead"],
    "1": ["--pretty", "--full", "--global"],
    "0": ["--pretty", "--full"],
    " 60 ": ["--pretty", "--full"],
    "500": ["--pretty", "--full", "--all"],
    "40 ": ["--full"],
}


@pytest.mark.parametrize("args", NATIVE, ids=[" ".join(a) or "plain" for a in NATIVE])
def test_the_listing_is_printed_as_python_prints_it(args, lone, world, tmp_path):
    _, machine = world
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["memories", *args])], register_other
    )
    assert code == 0
    assert out.strip()
    assert not err


@pytest.mark.parametrize("columns", list(COLUMNS), ids=[f"columns-{c!r}" for c in COLUMNS])
def test_the_claims_wrap_to_the_columns_python_reads(columns, lone, world, tmp_path):
    _, machine = world
    call = Call(["memories", *COLUMNS[columns]], env={"COLUMNS": columns})
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], register_other)
    assert code == 0
    assert out.strip()
    assert not err


def on_a_terminal(command: list[str], machine: Machine, work: Path, width: int) -> bytes:
    """What `memories --pretty --full --all --dead` prints on a terminal `width` columns wide, with no COLUMNS."""
    pty, termios = import_module("pty"), import_module("termios")  # absent on Windows
    env = environment(machine, work, {})
    env.pop("COLUMNS", None)
    ours, theirs = pty.openpty()
    try:
        termios.tcsetwinsize(theirs, (24, width))
        child = subprocess.Popen(
            [*command, "memories", "--pretty", "--full", "--all", "--dead"],
            stdin=subprocess.DEVNULL,
            stdout=theirs,
            stderr=subprocess.PIPE,
            env=env,
            cwd=work / "home" / "proj",
        )
    finally:
        os.close(theirs)
    printed = b""
    try:
        while chunk := os.read(ours, 65536):
            printed += chunk
    except OSError:
        pass  # Linux ends a terminal whose other side closed with EIO, macOS with an empty read
    finally:
        os.close(ours)
    _, err = child.communicate(timeout=120)
    assert child.returncode == 0, err
    return printed.replace(str(work).encode(), b"WORK")


@pytest.mark.skipif(os.name == "nt", reason="a POSIX pseudo-terminal")
def test_the_claims_wrap_to_the_terminal_without_columns(lone, world, tmp_path):
    _, machine = world
    printed = {}
    for name, command in {"py": [str(LAUNCHER)], "rs": lone}.items():
        for width in (9, 0):
            work = reset(machine, tmp_path / name)
            register_other(work)
            printed[name, width] = on_a_terminal(command, machine, work, width)
    assert printed["rs", 9] == printed["py", 9]
    assert printed["rs", 0] == printed["py", 0]
    assert printed["rs", 9] != printed["rs", 0]


def test_the_pages_say_how_to_continue(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("memories-pages"), many_project, mixed_global)
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(["memories"])], register_other)
    assert (
        "-- 12 more memories; --names lists them all by handle; continue with: mem memories --offset 50"
        in out
    )


def test_a_store_root_and_a_folder_outside_the_project_are_read_as_python_reads_them(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("memories-where"), mixed_project, mixed_global)
    calls = [
        Call(["memories", "--all"], where="elsewhere"),
        Call(["--root", str(machine.store), "memories", "--global"]),
        Call(
            ["memories", "--global"],
            env={"MEM_MEMORIES": str(machine.root / "home" / "other" / ".memory")},
        ),
    ]
    compare(lone, machine, tmp_path, calls, register_other)


def linked(work: Path) -> None:
    """The registered project, and three linked projects of the store: by slug, by alias, and one that left."""
    register_other(work)
    projects = work / "home" / "store" / "projects"
    for slug, link in (
        ("atlas", "remotes: []\n  aliases: [Hub, other-name]"),
        ("beta", "remotes: []\n  aliases: [Hub]"),
        ("gone", "remotes: []\n  aliases: [ghost]\n  unlinked: 2026-11-01"),
        ("other", "remotes: []"),
    ):
        folder = projects / slug
        write(folder, f"{slug}-only", **fields(f"Only in the linked project {slug}", topic="misc"))
        (folder / "mem-project.yaml").write_text(
            f"link:\n  {link}\n", encoding="utf-8", newline="\n"
        )


LINKED = [
    ["--project", "atlas"],
    ["--project", "ATLAS", "--full"],
    ["--project", " atlas "],
    ["--project", "hub"],
    ["--project", "OTHER-NAME", "--dead"],
    ["--project", "other"],
    ["--project", "gone"],
    ["--project", "ghost"],
    ["--project", "nowhere"],
    ["--project", "atlas", "--quarantine"],
]


@pytest.mark.parametrize("args", LINKED, ids=[" ".join(a) for a in LINKED])
def test_a_project_named_by_a_link_or_by_nothing_is_read_as_python_reads_it(
    args, lone, world, tmp_path
):
    _, machine = world
    compare(lone, machine, tmp_path, [Call(["memories", *args])], linked)


def test_a_project_with_no_store_or_no_registry_is_refused_as_python_refuses_it(
    lone, world, tmp_path
):
    _, machine = world
    calls = [
        Call(["memories", "--project", "atlas"]),
        Call(["memories", "--project", "atlas"], env={"MEM_STORE": str(tmp_path / "no-store")}),
    ]
    compare(lone, machine, tmp_path, calls)


# --- what stays with Python -------------------------------------------------------------------------------------


def with_broken_file(work: Path) -> None:
    register_other(work)
    (work / "home" / "proj" / ".memory" / "broken.md").write_text(
        "no frontmatter\n", encoding="utf-8"
    )


def with_broken_link(work: Path) -> None:
    linked(work)
    (work / "home" / "store" / "projects" / "beta" / "mem-project.yaml").write_text(
        "link: [not, a, mapping]\n", encoding="utf-8", newline="\n"
    )


def with_hyphenated_claim(work: Path) -> None:
    register_other(work)
    folder = work / "home" / "proj" / ".memory"
    write(folder, "hyphens", **fields("A well-known long-lived claim " + "wide " * 30))


def test_columns_is_read_as_int_reads_it(lone, machine, tmp_path):
    calls = [Call(["memories", "--pretty", "--full"], env={"COLUMNS": "6_0"})]
    [(code, _, err)] = compare(lone, machine, tmp_path, calls, register_other)
    assert code == 0, err


DEFERRED = {
    "hyphen-wrap": (["memories", "--pretty", "--full"], {"setup": with_hyphenated_claim}),
    "cut-at-a-full-line": (
        ["memories", "--pretty", "--full", "--global"],
        {"env": {"COLUMNS": "7"}},
    ),
    "global-and-all": (["memories", "--global", "--all"], {}),
    "non-ascii-project": (["memories", "--project", "Ünï"], {"setup": linked}),
    "unreadable-link": (["memories", "--project", "atlas"], {"setup": with_broken_link}),
    "bad-kind": (["memories", "--kind", "nonsense"], {}),
    "bad-limit": (["memories", "--limit", "-1"], {}),
    "help": (["memories", "--help"], {}),
    "broken-file": (["memories"], {"setup": with_broken_file}),
}


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("memories-deferred"), mixed_project, mixed_global)


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, options = DEFERRED[case]
    setup = options.get("setup", register_other)
    calls = [Call(args, env=options.get("env", {}))]
    if case in {"hyphen-wrap", "non-ascii-project", "unreadable-link"}:
        compare(lone, machine, tmp_path, calls, setup)
        return
    if case in {"cut-at-a-full-line", "broken-file"}:
        # the binary wraps at spaces alone and words what is wrong with a skipped file its own way
        work = reset(machine, tmp_path / "lone")
        setup(work)
        [(code, out, err)] = execute(lone, machine, work, calls)
        assert code == 0 and "m:" in out and "mem-py" not in err, (out, err)
        if case == "broken-file":
            assert "broken.md" in err and str(work) not in err, err
        return
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)
