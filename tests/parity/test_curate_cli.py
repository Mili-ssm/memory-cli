"""Differential test of the native `mem curate` queue (plain, `--project`, `--global`) against the Python launcher
(Task 12h of the Rust port plan).

Same method as `test_triage_cli.py`: a machine (a project, a store with global memories, a data folder) is built per
record set; each case runs the command through `mem-py` and the lone Rust binary on a fresh copy, and exit code,
stdout, stderr and every file are compared. The deferral cases show that the binary writes nothing and hands the
call over: `--new-since`, `apply`, odd argv forms, a project synthesis.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from parity.curate_world import FIVE, GLOBAL_QUEUE, PROJECT_QUEUE, SETS, build
from parity.write_cli_world import (
    Call,
    compare,
    execute,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow


@pytest.fixture(scope="module", params=list(SETS))
def world(request, tmp_path_factory) -> tuple[str, Machine]:
    project_records, global_records = SETS[request.param]
    return request.param, build(
        tmp_path_factory.mktemp("curate-cli"), project_records, global_records
    )


NATIVE = [[], ["--project"], ["--global"], ["--proj"]]


@pytest.mark.parametrize("args", NATIVE, ids=["plain", "project", "global", "abbreviated"])
def test_the_queue_is_printed_as_python_prints_it(args, lone, world, tmp_path):
    name, machine = world
    [(code, out, _)] = compare(lone, machine, tmp_path, [Call(["curate", *args])])
    assert code == 0
    if name == "queue" and args != ["--global"]:
        assert "same or opposite?" in out


def test_the_queue_blocks_are_all_shown(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-blocks"), PROJECT_QUEUE, GLOBAL_QUEUE)
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(["curate"])])
    for part in (
        "written again after being refuted",
        "same or opposite?",
        "newer state of the same project?",
        "cold and",
        "seen 3 times or more",
        "not confirmed in 90 days",
        "awaiting triage",
        "in quarantine",
        "from a transcript, not confirmed yet",
        "short forms nobody read",
        "moved here, not reviewed",
    ):
        assert part in out


def test_a_store_root_and_a_folder_outside_the_project_are_read_as_python_reads_them(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-where"), FIVE, GLOBAL_QUEUE)
    calls = [Call(["curate"], where="elsewhere"), Call(["--root", str(machine.store), "curate"])]
    compare(lone, machine, tmp_path, calls)


def test_five_memories_without_a_synthesis_say_so(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-five"), FIVE, {})
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(["curate", "--project"])])
    assert "project syntheses: none yet" in out


def test_a_lesson_that_got_worse_is_printed_with_its_tallies(lone, world, tmp_path):
    name, machine = world
    if not name.startswith("worse-"):
        pytest.skip("only the sets with a lesson the rules block loads")
    calls = [
        Call(["curate"]),
        Call(["curate", "--project"]),
        Call(["curate", "--global"]),
        Call(["curate"], env={"MEM_LOADED_RULES": "off"}),
    ]
    runs = compare(lone, machine, tmp_path, calls)
    shown = [out for _, out, _ in runs]
    if name == "worse-global":
        assert "balance got worse" not in shown[1]  # not the scope asked for
        assert "balance got worse" in shown[2]
    elif name != "worse-capped":
        assert "balance got worse" in shown[0]
    assert "rules off" in shown[3] or name == "worse-global"
    if name == "worse-capped":
        assert "left out by the cap" in shown[0]
    if name == "worse-reworded":
        assert "got worse too" in shown[0]
        assert "this wording is the owner's" in shown[0]
        assert "could not be written" in shown[0]


# --- what stays with Python -------------------------------------------------------------------------------------


def with_synthesis(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory" / "syntheses"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "plans.md").write_text("not a synthesis\n", encoding="utf-8")


def defers(rig, args, set_name="queue", **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machines, tmp_path = rig
    machine = machines[set_name]
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0


DEFERRED = {
    "new-since": (["curate", "--new-since", "0"], {}),
    "apply": (["curate", "apply", "--safe", "--from", "-"], {}),
    "both-scopes": (["curate", "--project", "--global"], {}),
    "all": (["curate", "--all"], {}),
    "help": (["curate", "--help"], {}),
    "synthesis": (["curate"], {"setup": with_synthesis}),
}


@pytest.fixture(scope="module")
def machines(tmp_path_factory) -> dict[str, Machine]:
    return {
        name: build(tmp_path_factory.mktemp(f"curate-{name}"), *SETS[name])
        for name in ("queue",)
    }


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machines, tmp_path
):
    args, options = DEFERRED[case]
    defers((lone, beside, machines, tmp_path), args, **options)
