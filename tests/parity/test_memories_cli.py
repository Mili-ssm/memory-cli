"""Differential test of the native `mem memories` listing (Task 10g of the Rust port plan).

Same method as `test_curate_cli.py`: a machine (a project, a store with global memories, a registered second
project, a data folder) is built per record set; each case runs the command through `mem-py` and the lone Rust
binary on a fresh copy, and exit code, stdout, stderr and every file are compared. The deferral cases show the
binary writes nothing and hands the call over: `--quarantine`, `--pretty --full`, odd argv forms, an unregistered
project, a memory file that cannot be read.
"""

from __future__ import annotations

import json
from typing import TYPE_CHECKING

import pytest
from parity.rules_store import day, write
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
]


@pytest.mark.parametrize("args", NATIVE, ids=[" ".join(a) or "plain" for a in NATIVE])
def test_the_listing_is_printed_as_python_prints_it(args, lone, world, tmp_path):
    _, machine = world
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["memories", *args])], register_other
    )
    assert code == 0
    assert out.strip()
    assert not err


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


# --- what stays with Python -------------------------------------------------------------------------------------


def with_broken_file(work: Path) -> None:
    register_other(work)
    (work / "home" / "proj" / ".memory" / "broken.md").write_text(
        "no frontmatter\n", encoding="utf-8"
    )


DEFERRED = {
    "quarantine": (["memories", "--quarantine", "--global"], {}),
    "pretty-full": (["memories", "--pretty", "--full"], {}),
    "global-and-all": (["memories", "--global", "--all"], {}),
    "unregistered": (["memories", "--project", "nowhere"], {}),
    "abbreviated": (["memories", "--glob"], {}),
    "equals": (["memories", "--limit=3"], {}),
    "bad-kind": (["memories", "--kind", "nonsense"], {}),
    "bad-limit": (["memories", "--limit", "-1"], {}),
    "twice": (["memories", "--dead", "--dead"], {}),
    "help": (["memories", "--help"], {}),
    "broken-file": (["memories"], {"setup": with_broken_file}),
    "sandbox": (["memories"], {"env": {"MEM_SANDBOX": "1"}}),
    "protocol": (["memories"], {"env": {"MEM_REQUIRE_PROTOCOL": "1"}}),
    "bad-clock-pin": (["memories"], {"env": {"MEM_TODAY": "not-a-day"}}),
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
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
