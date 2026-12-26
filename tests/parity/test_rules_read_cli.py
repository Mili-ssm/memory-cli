"""Differential test of the native `mem rules --unread` and `--read` (the rest of Task 12 for `mem rules`).

Same method as `test_rules_cli.py`: a machine with short forms a model wrote (some unread, some read, a dead one,
one in each scope) is run through `mem-py` and the lone Rust binary on a fresh copy, and exit code, stdout, stderr
and every file are compared (the curation log with the record it guards). The deferral cases show the binary writes
nothing, lock file and state folders included, and hands the call over.
"""

from __future__ import annotations

import subprocess
from typing import TYPE_CHECKING

import pytest
from parity import rules_store
from parity.usage_parity import handed_over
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
    from pathlib import Path

pytestmark = pytest.mark.slow


def short_form(claim: str, short: str | None, **extra: object) -> dict[str, object]:
    return rules_store.lesson(claim, short, short_by="model") | extra


def fill(project: Path, global_: Path) -> None:
    write = rules_store.write
    write(project, "p-unread-1", **short_form("Run the checks before a push", "Check before push."))
    write(project, "p-unread-2", **short_form("Keep\ttabs\nout of a claim", "No tabs."))
    write(project, "p-read", **rules_store.lesson("Already read", "Read short form."))
    write(
        project,
        "p-dead",
        **short_form("A refuted lesson", "Dead.", status="refuted", refuted=rules_store.day(-1)),
    )
    write(project, "p-no-short", **short_form("A claim without a short form", None))
    write(global_, "g-unread", **short_form("Name the owner of each task", "Name the owner."))
    write(global_, "g-read", **rules_store.lesson("Global read", "Global read short form."))


def build(root: Path, *, populated: bool = True) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project, global_ = machine.project / ".memory", machine.store / "memories"
    global_.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    if populated:
        fill(project, global_)
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("rules-read"))


@pytest.fixture(scope="module")
def bare(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("rules-read-bare"), populated=False)


def nested_project(holds: str):
    """Setup: a git project `proj/inner` under `proj`, whose memories hold `holds` too."""

    def setup(work: Path) -> None:
        inner = work / "home" / "proj" / "inner"
        (inner / ".memory").mkdir(parents=True)
        subprocess.run(["git", "-C", str(inner), "init", "-q", "-b", "main"], check=True)
        source = work / "home" / "proj" / ".memory" / "p-unread-1.md"
        (work / "home" / "proj" / ".memory" / f"{holds}.md").write_bytes(source.read_bytes())

    return setup


def read_only_store(work: Path) -> None:
    (work / "home" / "store" / "mem-store.yaml").unlink()


UNREAD = [
    ["--unread"],
    ["--unr"],
    ["--unread", "--more"],
    ["--layout", "grouped", "--unread"],
    ["--unread", "--unread"],
]


@pytest.mark.parametrize("args", UNREAD, ids=[" ".join(a) for a in UNREAD])
def test_the_unread_short_forms_are_listed_as_python_lists_them(args, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["rules", *args])])
    assert code == 0 and not err
    assert "m:p-unread-1\tproject\tCheck before push." in out
    assert "m:g-unread\tglobal\t" in out
    assert "p-read" not in out and "p-dead" not in out


def test_no_unread_short_form_says_so(lone, bare, tmp_path):
    [(code, out, _)] = compare(lone, bare, tmp_path, [Call(["rules", "--unread"])])
    assert (code, out) == (0, "No short form is waiting to be read.\n")


READ = {
    "all": ["--read", "all"],
    "one": ["--read", "p-unread-1"],
    "prefixed": ["--read", "m:p-unread-1", "g-unread"],
    "already-read": ["--read", "p-read", "g-read"],
    "no-short-form": ["--read", "p-no-short"],
    "abbreviated": ["--rea", "p-unread-1", "--layout", "flat"],
    "last-wins": ["--read", "p-unread-1", "--read", "g-unread"],
    "with-unread": ["--read", "p-unread-1", "--unread"],
    "dead": ["--read", "p-unread-1", "p-dead"],
    "unknown": ["--read", "p-unread-1", "nobody"],
    "unknown-prefixed": ["--read", "m:nobody"],
    "negative-number": ["--read", "p-unread-1", "-5"],
}


@pytest.mark.parametrize("case", list(READ))
def test_read_marks_short_forms_as_python_does(case, lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(["rules", *READ[case]])])
    assert code == (
        2
        if case in {"with-unread", "dead", "unknown", "unknown-prefixed", "negative-number"}
        else 0
    )
    assert out or err


def test_read_all_twice_reads_nothing_the_second_time(lone, machine, tmp_path):
    calls = [Call(["rules", "--read", "all"]), Call(["rules", "--read", "all"])]
    [(_, first, _), (_, second, _)] = compare(lone, machine, tmp_path, calls)
    assert "p-unread-1\tread" in first and not second


def test_a_handle_a_parent_project_holds_is_refused_naming_the_parent(lone, machine, tmp_path):
    calls = [Call(["rules", "--read", "p-parent"], where="proj/inner")]
    [(code, _, err)] = compare(lone, machine, tmp_path, calls, nested_project("p-parent"))
    assert code == 2 and "belongs to the parent project proj (..)" in err


def test_a_store_that_cannot_be_written_refuses_the_global_target(lone, machine, tmp_path):
    # the copy's folder: the root is replaced
    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    calls = [
        Call(["rules", "--read", "all"], env=env),
        Call(["rules", "--read", "g-unread"], env=env),
    ]
    results = compare(lone, machine, tmp_path, calls, read_only_store)
    assert all(code == 2 and "read-only" in err for code, _, err in results), results


def test_a_store_that_cannot_be_written_refuses_the_project_target(lone, machine, tmp_path):
    # the project is the store (no marker file): its memories are in a store that cannot be written
    env = {"MEM_STORE": str(machine.project)}
    calls = [
        Call(["rules", "--read", "p-unread-1"], env=env),
        Call(["rules", "--read", "all"], env=env),
    ]
    results = compare(lone, machine, tmp_path, calls)
    assert all(code == 2 and "this project is the store" in err for code, _, err in results), (
        results
    )


# --- what stays with Python -------------------------------------------------------------------------------------


DEFERRED = {
    "twice": ["rules", "--read", "p-unread-1", "m:p-unread-1"],
    "no-handle": ["rules", "--read"],
    "dash-handle": ["rules", "--read", "-x"],
    "dash-handle-exponent": ["rules", "--read", "p-unread-1", "-1e3"],
    "bad-layout": ["rules", "--unread", "--layout", "wide"],
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, lone, machine, tmp_path):
    if case == "twice":
        work = reset(machine, tmp_path / "lone")
        [(code, _, err)] = execute(lone, machine, work, [Call(DEFERRED[case])])
        assert code == 0 and "mem-py" not in err, (code, err)
        return
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(DEFERRED[case])])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(DEFERRED[case], code, err)
