"""Differential test of the Rust `mem-synthesize --backfill` against the Python entry.

Same method as `test_synthesize_run_cli.py`: each case starts the Rust binary in an install of its own and Python's
entry on an equal store, with the fake `claude` answering the same plan, and compares the exit code, both streams,
the run folder, the done list, the store, its history and every call the fake recorded. The cross-version cases
share one state folder between the two versions, because Python's `mem-auto` keeps writing the done list until it
is ported.
"""

from __future__ import annotations

import json
import os
import subprocess
from dataclasses import replace
from typing import TYPE_CHECKING

import pytest
from memory_cli.syntheses import document, units
from parity import driver_world as dw
from parity import synthesize_run_world as sw
from parity.synthesize_run_world import Pair, assert_answered_by_rust, assert_same
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence
    from pathlib import Path

pytestmark = pytest.mark.slow
TARGET = sw.TARGET
BOTH_PARTS = f"alpha | 1 | {TARGET}\nbeta | 1 | {TARGET}"


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("synthesize-backfill-tools"), entries=(sw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


def state_key(each: sw.World) -> str:
    return str(each.store.resolve())


def write_done(each: sw.World, entries: dict[str, dict[str, str]] | str) -> None:
    each.state.mkdir(parents=True, exist_ok=True)
    text = entries if isinstance(entries, str) else json.dumps({state_key(each): entries})
    (each.state / sw.DONE_LIST).write_text(text, encoding="utf-8", newline="\n")


def back(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    steps: Sequence[dict] = (),
    default: dict | None = None,
    seeds: Sequence[str] = ("demo",),
    setup: Callable[[sw.World], None] | None = None,
    same_err: bool = True,
) -> Pair:
    """One `--backfill` on two identical worlds; the whole snapshot of each must be equal and the Rust side must
    have been answered by the binary."""
    py, rs = sw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        sw.seed(each, *seeds)
        if setup is not None:
            setup(each)
        each.fake.plan(*steps, default=default)
        outs.append(each.backfill(*args))
    snaps = [sw.snapshot(each, out) for each, out in zip((py, rs), outs, strict=True)]
    assert_same(snaps[0], snaps[1], same_err)
    assert_answered_by_rust(py, rs)
    return Pair(py, rs, outs[0], outs[1], snaps[1])


def rows(pair: Pair) -> list[list[str]]:
    lines = pair.rs_out.out.splitlines()
    start = next(n for n, line in enumerate(lines) if line.startswith("synthesis"))
    return [line.split(None, 11) for line in lines[start + 1 : -1]]


def test_nothing_due_starts_nothing(tmp_path, tools):
    pair = back(tmp_path, tools, seeds=(), default={"never": True})
    assert pair.rs_out.code == 0 and "nothing to do (0 syntheses skipped" in pair.rs_out.out
    assert not list(pair.rs.state.glob("backfill-[0-9]*")) and pair.rs.fake.calls == []


def test_one_synthesis_gets_its_references_and_its_parts_are_marked_done(tmp_path, tools):
    pair = back(tmp_path, tools, steps=[sw.references(BOTH_PARTS)])
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 1
    assert rows(pair)[0][:5] == ["demo", "2", "4", "2", "2"] and rows(pair)[0][-1] == "ok"
    done = json.loads((pair.rs.state / sw.DONE_LIST).read_text(encoding="utf-8"))
    assert sorted(done[state_key(pair.rs)]["demo"]) == ["alpha", "beta"]
    assert any("backfill" in line for line in pair.rs.history())


def test_the_handles_named_are_the_only_ones_sent(tmp_path, tools):
    pair = back(
        tmp_path,
        tools,
        "s:two",
        "one",
        seeds=("one", "two", "three"),
        steps=[sw.references(BOTH_PARTS)] * 2,
    )
    assert [row[0] for row in rows(pair)][:2] == ["two", "one"] and len(pair.rs.fake.calls) == 2


def test_several_syntheses_run_in_order_and_the_table_totals_them(tmp_path, tools):
    pair = back(tmp_path, tools, seeds=("b", "a", "c"), default=sw.references(BOTH_PARTS))
    assert [row[0] for row in rows(pair)] == ["a", "b", "c", "total"][: len(rows(pair))]
    assert len(pair.rs.fake.calls) == 3


def test_a_budget_that_ends_between_two_stops_the_second(tmp_path, tools):
    pair = back(
        tmp_path, tools, "--budget", "0.03", seeds=("a", "b"), default=sw.references(BOTH_PARTS)
    )
    assert len(pair.rs.fake.calls) == 1 and "not started: budget" in pair.rs_out.out
    assert pair.rs_out.code == 1


def test_a_session_without_a_cost_stops_the_next_synthesis(tmp_path, tools):
    pair = back(tmp_path, tools, seeds=("a", "b"), steps=[{"silent": True}])
    assert len(pair.rs.fake.calls) == 1
    assert "not started: an earlier session returned no cost" in pair.rs_out.out


@pytest.mark.parametrize(
    ("name", "step"),
    [
        ("error", sw.references(error=True)),
        ("no-result", {"silent": True}),
        ("wrong-part", sw.references(f"zeta | 1 | {TARGET}")),
        ("wrong-number", sw.references(f"alpha | 9 | {TARGET}")),
        ("refused", sw.references("alpha | 1 | ../knowledge/notes/zzz.md")),
        ("nothing", sw.references("Nothing.")),
        ("none", sw.references("alpha | 1 | none\nbeta | 1 | NONE.")),
        ("unreadable", sw.references(f"alpha | 1 | {TARGET}\nwhat is this")),
        ("repeated", sw.references(f"alpha | 1 | {TARGET}\n`alpha | 1 | <{TARGET}>`")),
        ("fenced", sw.references(f"```\nalpha | 1 | {TARGET}\n```")),
        ("no-line", sw.references("I could not tell.")),
        ("not-text", sw.references(["alpha"])),
    ],
)
def test_the_answer_of_a_session_is_read_as_python_reads_it(tmp_path, tools, name, step):
    pair = back(tmp_path, tools, steps=[step])
    assert len(pair.rs.fake.calls) == 1, name


def test_a_proposal_mem_refuses_is_counted_and_logged(tmp_path, tools):
    pair = back(tmp_path, tools, steps=[sw.references("alpha | 1 | ../knowledge/notes/zzz.md")])
    log = next(pair.rs.state.glob("backfill-[0-9]*")) / "log.txt"
    assert "refused: " in log.read_text(encoding="utf-8")


def test_a_done_list_that_is_missing_makes_every_part_due(tmp_path, tools):
    pair = back(tmp_path, tools, steps=[sw.references(BOTH_PARTS)])
    assert len(pair.rs.fake.calls) == 1


def test_a_part_done_with_its_fingerprint_is_not_sent_again(tmp_path, tools):
    def done(each: sw.World) -> None:
        parts = document.load_one(each.store / "syntheses" / "demo.md").parts
        write_done(each, {"demo": {p.handle: units.fingerprint(p.text) for p in parts}})

    pair = back(tmp_path, tools, setup=done, default={"never": True})
    assert pair.rs_out.code == 0 and "nothing to do (1 syntheses skipped" in pair.rs_out.out


def test_a_stale_done_entry_makes_the_part_due_again(tmp_path, tools):
    pair = back(
        tmp_path,
        tools,
        steps=[sw.references(BOTH_PARTS)],
        setup=lambda each: write_done(each, {"demo": {"alpha": "stale", "beta": "stale"}}),
    )
    assert len(pair.rs.fake.calls) == 1


@pytest.mark.parametrize(
    "text",
    ["not json", "[]", '{"x": {"y": {"z": 1}}}', '{"x": 1}'],
    ids=["text", "list", "int", "shape"],
)
def test_a_done_list_that_cannot_be_read_refuses_before_a_session(tmp_path, tools, text):
    pair = back(tmp_path, tools, setup=lambda each: write_done(each, text), default={"never": True})
    assert pair.rs_out.code == 1 and "is not a readable done list" in pair.rs_out.err
    assert pair.rs.fake.calls == [] and not list(pair.rs.state.glob("backfill-[0-9]*"))


def test_a_done_list_that_is_a_folder_refuses_as_unreadable(tmp_path, tools):
    def folder(each: sw.World) -> None:
        (each.state / sw.DONE_LIST).mkdir(parents=True)

    pair = back(tmp_path, tools, setup=folder, default={"never": True})
    assert pair.rs_out.code == 1 and pair.rs.fake.calls == []


def test_a_dry_run_lists_the_parts_and_writes_nothing(tmp_path, tools):
    pair = back(tmp_path, tools, "--dry-run", seeds=("a", "b"), default={"never": True})
    assert pair.rs_out.code == 0 and "dry run: 2 syntheses (0 skipped)" in pair.rs_out.out
    assert not list(pair.rs.state.glob("backfill-[0-9]*"))


def test_a_synthesis_that_does_not_exist_is_refused(tmp_path, tools):
    pair = back(tmp_path, tools, "s:ghost", "demo", default={"never": True})
    assert pair.rs_out.code == 2 and "no synthesis named ghost" in pair.rs_out.err


def test_a_run_needs_a_claude_binary(tmp_path, tools):
    py, rs = sw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        sw.seed(each, "demo")
        outs.append(each.run("--backfill", "--store", str(each.store), "--claude", ""))
    assert [o.code for o in outs] == [2, 2] and "no claude binary" in outs[1].err
    assert_answered_by_rust(py, rs)


def test_a_dry_run_needs_no_claude_binary(tmp_path, tools):
    py, rs = sw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        sw.seed(each, "demo")
        outs.append(each.run("--backfill", "--dry-run", "--store", str(each.store), "--claude", ""))
    assert outs[0][:2] == outs[1][:2] and outs[1].code == 0
    assert_answered_by_rust(py, rs)


# The done list is the one state the two versions share until `mem-auto` is ported.


def switched(each: sw.World, impl: str) -> sw.World:
    return replace(each, impl=impl)


@pytest.mark.parametrize(
    ("first", "second"), [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"]
)
def test_the_done_list_one_version_wrote_the_other_reads(tmp_path, tools, first, second):
    world = sw.make(tmp_path / "cross", "py", tools)
    sw.seed(world, "demo", "other")
    world.fake.plan(sw.references(BOTH_PARTS))
    wrote = switched(world, first).backfill("demo")
    assert wrote.code == 0
    listed = (world.state / sw.DONE_LIST).read_text(encoding="utf-8")
    world.fake.plan(sw.references(BOTH_PARTS), sw.references(BOTH_PARTS), default={"never": True})
    again = switched(world, second)
    # `demo` is done, `other` is still due: only one session runs, for `other`, and the list keeps both
    out = again.backfill()
    assert out.code == 0 and len(world.fake.calls) == 2
    merged = json.loads((world.state / sw.DONE_LIST).read_text(encoding="utf-8"))[state_key(world)]
    assert sorted(merged) == ["demo", "other"]
    assert json.loads(listed)[state_key(world)]["demo"] == merged["demo"]
    if second == "rs":
        assert again.native_drivers


@pytest.mark.parametrize("second", ["py", "rs"])
def test_a_run_that_died_in_the_middle_of_saving_leaves_a_list_both_read(tmp_path, tools, second):
    """The list is written to `<name>.<pid>.tmp` and moved over the old one: a death before the move leaves the
    old list whole and a stray file beside it, which neither version reads or removes."""
    world = sw.make(tmp_path / "died", "py", tools)
    sw.seed(world, "demo")
    write_done(world, {"demo": {"alpha": "old", "beta": "old"}})
    stray = world.state / f"{sw.DONE_LIST}.99999.tmp"
    stray.write_text('{"half": ', encoding="utf-8", newline="\n")
    world.fake.plan(sw.references(BOTH_PARTS))
    assert switched(world, second).backfill().code == 0
    merged = json.loads((world.state / sw.DONE_LIST).read_text(encoding="utf-8"))
    assert merged[state_key(world)]["demo"]["alpha"] != "old" and stray.exists()
