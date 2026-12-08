"""Differential test of the native `mem curate` queue (plain, `--project`, `--global`) against the Python launcher
(Task 12h of the Rust port plan).

Same method as `test_triage_cli.py`: a machine (a project, a store with global memories, a data folder) is built per
record set; each case runs the command through `mem-py` and the lone Rust binary on a fresh copy, and exit code,
stdout, stderr and every file are compared. The deferral cases show that the binary writes nothing and hands the
call over: `--done`, `--notes`, `--new-since`, `apply`, odd argv forms, a project synthesis, a lesson that got worse.
"""

from __future__ import annotations

import datetime
from typing import TYPE_CHECKING, Any

import pytest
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
    from pathlib import Path

pytestmark = pytest.mark.slow


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", created: int = -20, **extra: Any) -> str:
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(created)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


TRANSCRIPT: dict[str, Any] = {"origin": "transcript", "sources": "\n- session s1"}
WORSE: dict[str, Any] = {
    "short": "'Newer wording'",
    "versions": "\n- 2026-11-01 Older wording",
    "log": "\n- 2026-11-12 session f1 failed\n- 2026-11-13 session f2 failed",
}

PROJECT_QUEUE = {
    "cache-a": record("The cache retries failed requests three times before giving up"),
    "cache-b": record("The cache never retries failed requests before giving up"),
    "cache-c": record("The cache retries failed requests 3 times before giving up"),
    "gone-1": record(
        "Use the blue widget for the nightly export job", status="refuted", refuted=day(-30)
    ),
    "gone-2": record("Use the blue widget for the nightly export job"),
    "state-old": record(
        "The migration of the billing service is in progress", kind="state", created=-9
    ),
    "state-new": record(
        "The migration of the billing service is finished", kind="state", created=-2
    ),
    "often": record("Run the formatter before every commit in this project", observed=5),
    "stale": record("Old pitfall about the legacy parser", kind="pitfall", created=-200),
    "unconf-1": record("A transcript lesson one", weight="strong", **TRANSCRIPT),
    "unconf-2": record("A transcript lesson two", weight="strong", **TRANSCRIPT),
    "unconf-3": record("A transcript lesson three", **TRANSCRIPT),
    "moved": record(
        "Came from another project", moved_from="'/elsewhere/proj/old'", moved_on=day(-3)
    ),
    "unread": record("Short form nobody read", short="'Read me'", short_by="model"),
    "cold": record("Ended a month ago", valid_until=day(-30)),
    "forgotten": record("Ended long ago", valid_until=day(-100)),
    "nofill": record("A strong transcript lesson", weight="strong", **TRANSCRIPT),
}
GLOBAL_QUEUE = {
    "g-pending": record(
        "A lesson awaiting triage",
        owner_confirmed=day(-3),
        triage="pending",
        triage_reason="'looks local'",
        **TRANSCRIPT,
    ),
    "g-pending-b": record(
        "Another awaiting triage", owner_confirmed=day(-3), triage="pending", **TRANSCRIPT
    ),
    "g-quarantined": record("Still in quarantine", valid_until=day(9), **TRANSCRIPT),
    "g-cold": record("A cold global one", valid_until=day(-30)),
    "g-same-1": record("Prefer small commits when changing the parser"),
    "g-same-2": record("Prefer big commits when changing the parser"),
}
FIVE = {f"plain-{n}": record(f"A plain lesson number {n} about topic{n}") for n in range(5)}
WORSE_ONE = {"worse": record("A lesson that got worse", **WORSE)}

SETS: dict[str, tuple[dict[str, str], dict[str, str]]] = {
    "empty": ({}, {}),
    "queue": (PROJECT_QUEUE, GLOBAL_QUEUE),
    "five": (FIVE, {}),
    "worse": (WORSE_ONE, {}),
    "global-only": ({}, GLOBAL_QUEUE),
}


def build(root: Path, project_records: dict[str, str], global_records: dict[str, str]) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in project_records.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in global_records.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module", params=list(SETS))
def world(request, tmp_path_factory) -> tuple[str, Machine]:
    project_records, global_records = SETS[request.param]
    return request.param, build(
        tmp_path_factory.mktemp("curate-cli"), project_records, global_records
    )


NATIVE = [[], ["--project"], ["--global"]]


@pytest.mark.parametrize("args", NATIVE, ids=["plain", "project", "global"])
def test_the_queue_is_printed_as_python_prints_it(args, lone, world, tmp_path):
    name, machine = world
    if name == "worse":
        pytest.skip("a lesson that got worse is Python's")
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
    "done": (["curate", "--done"], {}),
    "notes": (["curate", "--notes"], {}),
    "new-since": (["curate", "--new-since", "0"], {}),
    "apply": (["curate", "apply", "--safe", "--from", "-"], {}),
    "both-scopes": (["curate", "--project", "--global"], {}),
    "abbreviated": (["curate", "--proj"], {}),
    "all": (["curate", "--all"], {}),
    "help": (["curate", "--help"], {}),
    "synthesis": (["curate"], {"setup": with_synthesis}),
    "worse": (["curate"], {"set_name": "worse"}),
    "sandbox": (["curate"], {"env": {"MEM_SANDBOX": "1"}}),
    "protocol": (["curate"], {"env": {"MEM_REQUIRE_PROTOCOL": "1"}}),
    "bad-clock-pin": (["curate"], {"env": {"MEM_TODAY": "not-a-day"}}),
}


@pytest.fixture(scope="module")
def machines(tmp_path_factory) -> dict[str, Machine]:
    return {
        name: build(tmp_path_factory.mktemp(f"curate-{name}"), *SETS[name])
        for name in ("queue", "worse")
    }


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machines, tmp_path
):
    args, options = DEFERRED[case]
    defers((lone, beside, machines, tmp_path), args, **options)
