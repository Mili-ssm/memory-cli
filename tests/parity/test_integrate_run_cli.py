"""Differential test of the Rust `mem-integrate` (command line, `status`, `--undo`, `run --dry-run`) against the Python
entry.

Each case builds two equal worlds (a store with the synthesis `alpha`, its part `basics` and loose notes; groups
applied through Python's own `mem` and recorded through Python's own `state` functions, since Rust does not run
yet), calls Python's entry on one and the Rust binary of an install on the other, and compares the exit code, both
streams, the state folder, the store (git objects aside) and its history. Each native case proves with
`ran_natively` that the binary answered and no Python driver did. A real `run` and `--self-check` are refused for
now; the recovery of a killed run (`reconcile`) has Rust unit tests, because only `run` reaches it.
"""

from __future__ import annotations

import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.integrate import state as run_state
from parity import driver_world as dw
from parity import integrate_run_world as iw
from parity.integrate_run_world import GROUP, GROUP2, RUN, compare
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.integrate_run_world import World

pytestmark = pytest.mark.slow


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("integrate-run-tools"), entries=(iw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


def one_group(world: World, **fields: Any) -> None:
    """A run with one applied group."""
    world.apply("n-new", GROUP)
    world.record(groups=[world.group(GROUP)], cost=0.04, **fields)


def two_groups(world: World) -> None:
    world.apply("n-new", GROUP)
    world.apply("n-two", GROUP2)
    world.record(groups=[world.group(GROUP), world.group(GROUP2)], cost=0.1)


def setup_status(  # ruff: ignore[complex-structure] - one branch per state of a run
    kind: str,
) -> Callable[[World], None]:
    def setup(world: World) -> None:  # ruff: ignore[complex-structure]
        match kind:
            case "finished":
                one_group(world)
            case "failed":
                world.record(failures=["budget spent", "é failed"], cost=0.5)
            case "running":  # started, nothing recorded yet, an intent on disk
                world.record()
                run_state.write_intent(
                    world.folder,
                    run_state.Intent(GROUP, "alpha", [{"handle": "n", "digest": "d"}], RUN),
                )
            case "stale":
                world.record("20250101-000000-1")
            case "undone":
                world.record(groups=[world.group(GROUP, undone=True)])
            case "newer record shape":  # a key a later version adds, and an integer cost
                world.record(cost=3)
                path = world.folder / RUN / run_state.RECORD_FILE
                path.write_text(
                    path.read_text(encoding="utf-8").replace('"cost"', '"future": [1], "cost"'),
                    encoding="utf-8",
                )
            case "damaged":
                world.record()
                (world.folder / RUN / run_state.RECORD_FILE).write_text("{", encoding="utf-8")
            case _:
                pass

    return setup


@pytest.mark.parametrize(
    "kind",
    ["none", "finished", "failed", "running", "stale", "undone", "newer record shape", "damaged"],
)
def test_status(tmp_path: Path, tools: dw.Install, kind: str) -> None:
    pair = compare(tmp_path, tools, "status", setup=setup_status(kind))
    assert pair.rs_out.code == 0


def test_status_names_the_run_and_its_cost(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "status", setup=setup_status("finished"))
    assert f"run: {RUN}" in pair.rs_out.out
    assert "cost: 0.040 USD" in pair.rs_out.out


@pytest.mark.parametrize("budget", [None, "2", "0", "x"])
def test_dry_run(tmp_path: Path, tools: dw.Install, budget: str | None) -> None:
    args = ("run", "--dry-run", *(("--budget", budget) if budget == "2" else ()))
    pair = compare(tmp_path, tools, *args, setup=lambda world: world.record() and None)
    assert "alpha: 2 notes" in pair.rs_out.out or "notes," in pair.rs_out.out


def test_dry_run_skips_the_notes_the_done_list_holds(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        found = world.mem("synthesis", "integrate", "--candidates").stdout
        for note in json.loads(found)[0]["notes"]:
            run_state.mark_done(world.folder, note["handle"], note["digest"])

    pair = compare(tmp_path, tools, "run", "--dry-run", setup=setup)
    assert "notes," not in pair.rs_out.out


def test_dry_run_says_a_run_holds_the_lock(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        # held until the process ends: both sides see the same lock
        held.append(jobs.take_run_lock(world.auto))

    held: list[int | None] = []
    try:
        pair = compare(tmp_path, tools, "run", "--dry-run", setup=setup)
    finally:
        for fd in held:
            if fd is not None:
                locks.release(fd)
    assert "would not start: a run holds the lock" in pair.rs_out.out


def test_undo_of_a_named_run(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "--undo", RUN, setup=one_group)
    assert pair.rs_out.code == 0 and "undone: 1" in pair.rs_out.out
    assert "n-new" not in (pair.rs.store / "syntheses" / "alpha.md").read_text(encoding="utf-8")


def test_undo_of_two_groups_newest_first(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "--undo", RUN, setup=two_groups)
    assert "undone: 2" in pair.rs_out.out and "remaining: 0" in pair.rs_out.out


def test_undo_twice_finds_nothing_left(tmp_path: Path, tools: dw.Install) -> None:
    def again(world: World) -> dw.Outcome:
        return world.start("--undo", RUN)

    pair = compare(tmp_path, tools, "--undo", RUN, setup=one_group, after=again)
    assert "undone: 0" in pair.rs_out.out and pair.rs_out.code == 0


def test_undo_of_an_unknown_run_refuses(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "--undo", "nope", setup=one_group)
    assert pair.rs_out.code == 2 and "no record of run nope" in pair.rs_out.err


def test_undo_refuses_after_a_later_change_to_the_synthesis(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        one_group(world)
        path = world.store / "syntheses" / "alpha.md"
        path.write_text(path.read_text(encoding="utf-8") + "\nAdded by hand.\n", encoding="utf-8")

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    assert pair.rs_out.code == 2 and "changed since group" in pair.rs_out.err
    assert "Added by hand." in (pair.rs.store / "syntheses" / "alpha.md").read_text(
        encoding="utf-8"
    )


def test_undo_refuses_when_a_newer_change_is_logged(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        one_group(world)
        world.apply("n-two", GROUP2)  # a later group on the same file, not in the record

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    assert pair.rs_out.code == 2 and "newer logged change" in pair.rs_out.err


def test_undo_of_a_group_partly_undone_refuses(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        one_group(world)
        iw.cancel_one_entry_of(world, GROUP)

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    assert pair.rs_out.code == 2 and "partly restored" in pair.rs_out.err


def test_undo_after_a_hand_restore_of_the_whole_group_says_so(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        one_group(world)
        world.mem("restore", "s:alpha")

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    assert pair.rs_out.code == 0 and f"already restored: group {GROUP}" in pair.rs_out.out


def test_undo_stops_when_mem_restore_refuses(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        world.apply("n-new", GROUP)
        world.record(groups=[world.group(GROUP, handle="s:no-such-synthesis")])

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    assert pair.rs_out.code == 2 and "mem restore s:no-such-synthesis failed" in pair.rs_out.err


def test_undo_waits_for_no_run(tmp_path: Path, tools: dw.Install) -> None:
    held: list[int | None] = []

    def setup(world: World) -> None:
        one_group(world)
        held.append(jobs.take_run_lock(world.auto))

    try:
        pair = compare(tmp_path, tools, "--undo", RUN, setup=setup)
    finally:
        for fd in held:
            if fd is not None:
                locks.release(fd)
    assert pair.rs_out.code == 2 and "holds the lock" in pair.rs_out.err


def test_undo_of_a_record_with_wrong_types_is_refused_and_writes_nothing(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        one_group(world)
        path = world.folder / RUN / run_state.RECORD_FILE
        path.write_text(
            path.read_text(encoding="utf-8").replace('"undone": false', '"undone": "no"')
        )

    worlds = [iw.make(tmp_path / impl, impl, tools) for impl in ("rs",)]
    (rs,) = worlds
    setup(rs)
    before = (rs.folder / RUN / run_state.RECORD_FILE).read_bytes()
    out = rs.start("--undo", RUN)
    assert out.code == 2 and "odd" in out.err
    assert (rs.folder / RUN / run_state.RECORD_FILE).read_bytes() == before
    assert "n-new" in (rs.store / "syntheses" / "alpha.md").read_text(encoding="utf-8")


def test_a_run_python_recorded_is_undone_by_rust_and_the_rest_by_python(
    tmp_path: Path, tools: dw.Install
) -> None:
    """Rust undoes the newest group and marks it; the second group names a file `mem restore` refuses, so the call
    stops. The record is then repaired and Python undoes the rest: the result equals Python undoing it all."""

    def setup(world: World) -> None:
        world.apply("n-new", GROUP)
        world.apply("n-two", GROUP2)
        world.record(groups=[world.group(GROUP, handle="s:no-such-synthesis"), world.group(GROUP2)])

    def finish(world: World) -> dw.Outcome:
        first = world.start("--undo", RUN)
        assert first.code == 2, first
        record = run_state.read_record(world.folder, RUN)
        assert record is not None
        assert [g.undone for g in record.groups] == [False, True]
        record.groups[0].handles = ["s:alpha"]
        run_state.write_record(world.folder, record)
        return world.python_start("--undo", RUN)

    def py_finish(world: World) -> dw.Outcome:
        return finish(world)

    pair = compare(tmp_path, tools, "--undo", RUN, setup=setup, after=py_finish, mixed=True)
    assert "undone: 1" in pair.rs_out.out and "remaining: 0" in pair.rs_out.out


@pytest.mark.parametrize(
    "argv",
    [
        [],
        ["--dry-run"],
        ["other"],
        ["run", "--budget", "0"],
        ["run", "--budget", "inf"],
        ["run", "--bogus"],
        ["run", "--runner", "other"],
        ["run", "--runner", "codex"],
        ["--help"],
    ],
)
def test_a_form_that_is_no_call_ends_like_python(
    tmp_path: Path, tools: dw.Install, argv: list[str]
) -> None:
    compare(tmp_path, tools, *argv, stream_only=True, store=False)


def test_a_missing_store_is_refused_like_python(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "status", "--store", str(tmp_path / "nowhere"), store=False)
    assert pair.rs_out.code == 2


def test_a_real_run_and_self_check_are_refused_before_anything_is_written(
    tmp_path: Path, tools: dw.Install
) -> None:
    rs = iw.make(tmp_path / "rs", "rs", tools)
    for args in (("run",), ("--self-check",)):
        out = rs.start(*args)
        assert out.code == 2 and len(out.err.strip().splitlines()) == 1, out
    assert not rs.folder.exists() and not rs.auto.exists()
