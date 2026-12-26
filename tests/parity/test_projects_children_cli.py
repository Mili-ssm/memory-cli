"""Differential test of the native `mem projects children` against the Python launcher.

One machine (a git project `proj`, a store, a data folder) is built once; each case resets a copy, builds its
children under `proj`, runs the call through `mem-py`, resets again and runs the Rust binary: exit code, both streams
and every file and folder must be equal. The native cases run a binary with no `mem-py` beside it, so a deferral
fails them; the deferral cases show the binary changes nothing and hands the call over. Handed over: a child whose
link Python finds by remote and records in the registry, a settings file only Python can read, a registry Python
cannot read or a path pathlib prints differently, `--help` and extra words.
"""

from __future__ import annotations

import datetime
import json
import os
import shutil
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    TODAY,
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

CHILDREN = ["projects", "children"]
REMOTE = "github.com/acme/svc"
FILE = "---\nkind: lesson\nclaim: {}\ncreated: '2026-11-01'\nobserved: 1\nstatus: {}\n{}---\n"
# 2026-12-01 12:00 UTC, 2026-12-02 00:00 UTC, 2026-12-02 23:59:58 UTC
NOON, MIDNIGHT, LATE = 1796126400, 1796169600, 1796255998
# pathlib prints a doubled separator as one, so these registry paths are not in its words
WINDOWS = sys.platform == "win32"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("projects-children-cli"))


def put(path: Path, text: str, when: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    if when is not None:
        os.utime(path, (when, when))


def ago(days: int) -> str:
    return f"valid_until: '{(TODAY - datetime.timedelta(days=days)).isoformat()}'\n"


def child(
    name: str,
    *files: tuple[str, str, str, int | None],
    link: str | None = None,
    settings: str | None = None,
    where: str = "proj",
) -> Callable[[Path], None]:
    """Setup: the project `<where>/<name>` with `.memory/` files (handle, status, extra lines, mtime), registered."""

    def setup(work: Path) -> None:
        folder = work / "home" / where / name
        folder.mkdir(parents=True, exist_ok=True)
        memory = folder / ".memory"
        memory.mkdir(exist_ok=True)
        for handle, status, extra, when in files:
            put(memory / f"{handle}.md", FILE.format(handle, status, extra), when)
        if settings is not None:
            put(memory / "mem-project.yaml", settings)
        registry = work / "home" / "data" / "projects.json"
        known = json.loads(registry.read_text(encoding="utf-8")) if registry.exists() else {}
        known[name] = {"path": str(folder), "seen": "2026-12-01"}
        if link is not None:
            known[name]["link"] = link
        put(registry, json.dumps(known, indent=2) + "\n")

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def linked_child(name: str, *, flagged: bool = True) -> Callable[[Path], None]:
    """Setup: a git project `proj/<name>` whose remote a store link names; its memories live in the store."""

    def setup(work: Path) -> None:
        store = work / "home" / "store" / "projects" / name
        put(
            store / "mem-project.yaml",
            f"link:\n  remotes:\n  - {REMOTE}\n  aliases: []\n",
        )
        put(store / "stored.md", FILE.format("stored", "active", ""), NOON)
        folder = work / "home" / "proj" / name
        folder.mkdir(parents=True)
        for args in (["init", "-q"], ["remote", "add", "origin", f"https://{REMOTE}.git"]):
            subprocess.run(["git", "-C", str(folder), *args], check=True, capture_output=True)
        child(name, link=name if flagged else None)(work)

    return setup


def native(lone, machine, tmp_path, *calls, setup=None):
    return compare(
        lone, machine, tmp_path, [c if isinstance(c, Call) else Call(c) for c in calls], setup
    )


def several(rig, setup, *calls):
    """Native with one child at most; with more the binary hands over on Windows (it cannot fold case in the order)."""
    lone, _, machine, tmp_path = rig
    if WINDOWS:
        defers(rig, CHILDREN, setup)
        pytest.skip("the binary hands more than one child to Python on Windows (checked)")
    return native(lone, machine, tmp_path, *(calls or (CHILDREN,)), setup=setup)


def defers(rig, args, setup=None):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    compare(beside, machine, tmp_path, [Call(args)], setup)
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


# --- native ---------------------------------------------------------------------------------------------------------


def test_a_project_without_children_says_so(lone, machine, tmp_path):
    [(code, out, err)] = native(lone, machine, tmp_path, CHILDREN)
    assert (code, out, err) == (0, "no child projects\n", "")


def test_a_registered_project_without_memories_is_no_child(lone, machine, tmp_path):
    setup = together(
        child("bare"), lambda work: shutil.rmtree(work / "home" / "proj" / "bare" / ".memory")
    )
    [(_, out, _)] = native(lone, machine, tmp_path, CHILDREN, setup=setup)
    assert out == "no child projects\n"


def test_each_stage_is_counted_and_the_total_follows(lone, beside, machine, tmp_path):
    setup = together(
        child(
            "app",
            ("a-live", "active", "", NOON),
            ("b-live", "active", "", NOON),
            ("c-cold", "active", ago(10), NOON),
            ("d-gone", "active", ago(100), NOON),
            ("e-forgot", "forgotten", "", NOON),
            ("f-refuted", "refuted", "", NOON),
        ),
        child("core", ("x", "active", "", NOON), where="proj/app/libs"),
        child("zed", ("y", "active", ago(1), NOON)),
    )
    [(code, out, err)] = several((lone, beside, machine, tmp_path), setup)
    assert (code, err) == (0, "")
    assert out.splitlines() == [
        "app\tapp\tlive 2, cold 1, forgotten 2\tlocal\tmodified 2026-12-01",
        "core\tapp/libs/core\tlive 1, cold 0, forgotten 0\tlocal\tmodified 2026-12-01",
        "zed\tzed\tlive 0, cold 1, forgotten 0\tlocal\tmodified 2026-12-01",
        "total\t3 children\t8 memories (live 3, cold 2, forgotten 2)",
    ]


def test_one_child_with_one_memory_is_singular(lone, machine, tmp_path):
    [(_, out, _)] = native(
        lone, machine, tmp_path, CHILDREN, setup=child("one", ("m", "active", "", NOON))
    )
    assert out.endswith("total\t1 child\t1 memory (live 1, cold 0, forgotten 0)\n")


def test_an_unreadable_record_counts_as_a_file_and_in_no_stage(lone, machine, tmp_path):
    def broken(work: Path) -> None:
        put(work / "home" / "proj" / "app" / ".memory" / "bad.md", "no front matter\n", NOON)
        put(work / "home" / "proj" / "app" / ".memory" / ".hidden.md", "x\n", NOON)

    setup = together(child("app", ("a", "active", "", NOON)), broken)
    native(lone, machine, tmp_path, CHILDREN, setup=setup)


def test_the_newest_file_gives_the_date_in_utc(lone, beside, machine, tmp_path):
    setup = together(
        child("early", ("a", "active", "", NOON), ("b", "active", "", MIDNIGHT)),
        child("late", ("a", "active", "", LATE), ("b", "active", "", NOON)),
        child("empty"),
    )
    [(_, out, _)] = several((lone, beside, machine, tmp_path), setup)
    rows = out.splitlines()
    assert [row.split("\t")[-1] for row in rows[:3]] == [
        "modified 2026-12-02",
        "modified -",
        "modified 2026-12-02",
    ]


def test_a_child_with_no_memory_file_has_no_date(lone, machine, tmp_path):
    [(_, out, _)] = native(lone, machine, tmp_path, CHILDREN, setup=child("empty"))
    assert out.splitlines()[0] == "empty\tempty\tlive 0, cold 0, forgotten 0\tlocal\tmodified -"


def test_the_settings_of_each_child_set_when_a_memory_is_forgotten(lone, beside, machine, tmp_path):
    ended = ("c", "active", ago(10), NOON)
    setup = together(
        child("short", ended, settings="lifetimes:\n  forget_after: 5\n"),
        child("forever", ended, settings="lifetimes:\n  forget_after: none\n"),
        child("default", ended),
        child("bad", ended, settings="lifetimes:\n  forget_after: 0\n  bogus: 1\n"),
    )
    [(_, out, _)] = several((lone, beside, machine, tmp_path), setup)
    rows = {row.split("\t")[0]: row.split("\t")[2] for row in out.splitlines()[:-1]}
    assert rows == {
        "bad": "live 0, cold 1, forgotten 0",
        "default": "live 0, cold 1, forgotten 0",
        "forever": "live 0, cold 1, forgotten 0",
        "short": "live 0, cold 0, forgotten 1",
    }


def test_a_lone_carriage_return_in_a_child_file_reads_as_a_line_break(
    lone, beside, machine, tmp_path
):
    def lone_return(work: Path) -> None:
        put(
            work / "home" / "proj" / "cr" / ".memory" / "mem-project.yaml",
            "lifetimes:\r  forget_after: 5\r",
        )

    setup = together(child("cr", ("a", "active", ago(10), NOON)), lone_return)
    # one child: native on every OS (`several` hands more than one to Python on Windows)
    [(_, out, _)] = native(lone, machine, tmp_path, CHILDREN, setup=setup)
    assert "forgotten 1" in out


def test_the_user_settings_apply_below_the_child_file(lone, beside, machine, tmp_path):
    ended = ("c", "active", ago(10), NOON)

    def settings(work: Path) -> None:
        put(
            work / "home" / "config" / "agent-memory" / "settings.yaml",
            "lifetimes:\n  forget_after: 5\n",
        )

    setup = together(
        child("user", ended),
        child("own", ended, settings="lifetimes:\n  forget_after: 30\n"),
        settings,
    )
    [(_, out, _)] = several((lone, beside, machine, tmp_path), setup)
    assert "user\tuser\tlive 0, cold 0, forgotten 1" in out
    assert "own\town\tlive 0, cold 1, forgotten 0" in out


def test_a_linked_child_names_its_slug_and_counts_the_stored_files(lone, machine, tmp_path):
    [(_, out, _)] = native(lone, machine, tmp_path, CHILDREN, setup=linked_child("svc"))
    assert (
        out.splitlines()[0]
        == "svc\tsvc\tlive 1, cold 0, forgotten 0\tlinked svc\tmodified 2026-12-01"
    )


def test_a_child_whose_link_cannot_be_reached_is_listed_as_unreachable(
    lone, beside, machine, tmp_path
):
    setup = together(
        child("ghost", link="ghost"), linked_child("svc"), child("app", ("a", "active", "", NOON))
    )
    [(_, out, _)] = several((lone, beside, machine, tmp_path), setup)
    assert "ghost\tghost\tunreachable: " in out
    assert out.splitlines()[-1].startswith("total\t3 children\t2 memories")


def test_the_session_start_leaves_an_unreachable_child_out(lone, machine, tmp_path):
    setup = together(child("ghost", link="ghost"), child("app", ("a", "active", "", NOON)))
    [(_, out, _)] = native(lone, machine, tmp_path, ["session-index"], setup=setup)
    assert "Child projects: app (1 memory); " in out


def test_a_project_pinned_by_the_environment_lists_its_children(lone, machine, tmp_path):
    setup = together(
        child("a", ("m", "active", "", NOON)),
        child("deep", ("m", "active", "", NOON), where="proj/a"),
    )
    # `environment` rewrites the machine root in an extra value to the work folder of the run
    pinned = {"MEM_PROJECT": str(machine.project / "a")}
    [(code, out, _)] = native(
        lone, machine, tmp_path, Call(CHILDREN, env=pinned, where="elsewhere"), setup=setup
    )
    assert code == 0 and out.startswith("deep\tdeep\t")


def test_a_sandboxed_session_has_no_children(lone, machine, tmp_path):
    setup = child("app", ("a", "active", "", NOON))
    [(_, out, _)] = native(
        lone, machine, tmp_path, Call(CHILDREN, env={"MEM_SANDBOX": "1"}), setup=setup
    )
    assert out == "no child projects\n"


def test_another_store_by_root_is_native(lone, machine, tmp_path):
    """The store named by `--root` has its own `forget_after`; the machine's own store sets none."""

    def store_settings(work: Path) -> None:
        put(
            work / "home" / "other" / "mem-store.yaml", "format: 1\nlifetimes:\n  forget_after: 5\n"
        )

    setup = together(child("a", ("m", "active", ago(10), NOON)), store_settings)
    [(_, rooted, _), (_, plain, _)] = native(
        lone, machine, tmp_path, ["--root", "../other", *CHILDREN], CHILDREN, setup=setup
    )
    assert "live 0, cold 0, forgotten 1" in rooted
    assert "live 0, cold 1, forgotten 0" in plain


def test_outside_a_project_is_refused_in_python_words(lone, machine, tmp_path):
    [(code, out, err)] = native(lone, machine, tmp_path, Call(CHILDREN, where="elsewhere"))
    assert (code, out) == (2, "") and err.startswith("mem: not inside a project")


def test_a_registry_that_cannot_be_used_holds_no_children(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "x").mkdir(exist_ok=True)
        put(work / "home" / "data" / "projects.json", "not json")

    [(code, out, _)] = native(lone, machine, tmp_path, CHILDREN, setup=setup)
    assert (code, out) == (0, "no child projects\n")


# --- what stays with Python ---------------------------------------------------------------------------------------


DEFERRED = {
    # Python records the link it finds by remote in the registry on the way
    "link-found-by-remote": (CHILDREN, linked_child("svc", flagged=False)),
    "help": ([*CHILDREN, "--help"], None),
    "extra-word": ([*CHILDREN, "x"], None),
    "abbreviated-verb": (["projects", "child"], None),
}
if not WINDOWS:
    # Python prints a date before 1970 where the binary will not guess its rounding
    DEFERRED["file-time-before-1970"] = (CHILDREN, child("old", ("a", "active", "", -86400)))
    DEFERRED["path-with-a-doubled-separator"] = (
        CHILDREN,
        lambda work: put(
            work / "home" / "data" / "projects.json",
            json.dumps({"x": {"path": str(work / "home" / "proj") + "//x"}}),
        ),
    )


ANSWERED = {
    "file-time-before-1970": (0, "modified 1969-12-31"),
    "link-found-by-remote": (0, "linked svc"),
    "path-with-a-doubled-separator": (0, "no child projects"),
}


@pytest.mark.parametrize("case", sorted(DEFERRED))
def test_what_the_binary_leaves_to_python(case, lone, beside, machine, tmp_path):
    args, setup = DEFERRED[case]

    def prepared(work: Path) -> None:
        (work / "home" / "proj" / "x").mkdir(exist_ok=True)
        if setup is not None:
            setup(work)

    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), prepared, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, prepared)
