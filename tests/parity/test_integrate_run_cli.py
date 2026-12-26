"""Differential test of the Rust `mem-integrate` (command line, `status`, `--undo`, `run --dry-run`) against the Python
entry.

Each case builds two equal worlds (a store with the synthesis `alpha`, its part `basics` and loose notes; groups
applied through Python's own `mem` and recorded through Python's own `state` functions, since Rust does not run
yet), calls Python's entry on one and the Rust binary of an install on the other, and compares the exit code, both
streams, the state folder, the store (git objects aside) and its history. Each native case proves with
`ran_natively` that the binary answered and no Python driver did. A real `run` is compared on the arguments and
environment of every session (the fake `claude` logs them), the work folders, the run folder, the store, the record
and the done list; a group id and a session's wall time are masked, everything else is compared. The kill cases stop
a run at a step through a `mem` that kills its parent there (a wrapper for the binary, a `sitecustomize` hook for
Python), and finish it with each version.
"""

from __future__ import annotations

import json
import os
import signal
import stat
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.entry.integrate import MAX_INPUT_BYTES, place_input
from memory_cli.integrate import state as run_state
from parity import driver_world as dw
from parity import integrate_run_world as iw
from parity.integrate_run_world import GROUP, GROUP2, RUN, compare, make
from support import process_mode
from support.executables import WINDOWS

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
    ["none", "finished", "failed", "running", "stale", "undone", "newer record shape"],
)
def test_status(tmp_path: Path, tools: dw.Install, kind: str) -> None:
    pair = compare(tmp_path, tools, "status", setup=setup_status(kind))
    assert pair.rs_out.code == 0


def test_status_of_a_damaged_record_says_so(tmp_path: Path, tools: dw.Install) -> None:
    """Python takes it for no run."""
    world = make(tmp_path / "rs", "rs", tools)
    setup_status("damaged")(world)
    done = world.start("status")
    assert done.code == 1 and "record.json cannot be read" in done.err and not done.out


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


def test_a_run_rust_integrated_is_undone_by_python(tmp_path: Path, tools: dw.Install) -> None:
    def undo(world: World) -> dw.Outcome:
        assert "n-new" in world.done_list()
        (run_id,) = (path.name for path in world.folder.iterdir() if path.is_dir())
        return world.python_start("--undo", run_id)

    pair = compare(tmp_path, tools, "run", **run_with(lambda w: w.fake.plan(
        {"result": w.rows("n-new")}, {"result": w.rows("n-new")}
    ), after=undo), mixed=True)  # fmt: skip
    assert "undone: 1" in pair.rs_out.out and "remaining: 0" in pair.rs_out.out


@pytest.mark.parametrize(
    ("first", "second"), [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"]
)
def test_a_run_killed_with_its_tree_by_one_version_does_not_stop_the_next_run_of_the_other(
    tmp_path: Path, tools: dw.Install, first: str, second: str
) -> None:
    """No lock outlives a killed tree: the next run takes the run lock and integrates the note."""
    world = iw.make(tmp_path / "cross", first, tools)
    pid_file = world.root / "session.pid"
    hang = f"open({str(pid_file)!r}, 'w').write(str(os.getpid())); import time; time.sleep(60)"
    world.fake.plan({"py": hang})

    def session_pid() -> int:
        return int(pid_file.read_text(encoding="utf-8") or 0) if pid_file.exists() else 0

    dw.kill_tree_midway(world, ("run", "--store", str(world.store), *world.claude()), session_pid)
    world.fake.count_file.unlink(missing_ok=True)
    row = world.rows("n-new")
    world.fake.plan({"result": row}, {"result": row})
    final = resume_with(world, second)
    assert final.code == 0 and "n-new" in world.done_list(), final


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


def agree(world: World) -> None:
    row = world.rows("n-new")
    world.fake.plan({"result": row, "cost": 0.03}, {"result": row, "cost": 0.02})


def run_with(setup: Callable[[World], None] | None = None, **flags: Any) -> dict:
    return {"setup": setup, "claude": True, **flags}


def test_both_sessions_agree_and_the_row_is_applied(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "run", **run_with(agree))
    assert (
        pair.rs_out.code == 0
        and "alpha" in pair.rs_out.out
        and "cost: 0.050 USD" in pair.rs_out.out
    )
    note = next(pair.rs.store.glob("knowledge/*/n-new.md")).read_text(encoding="utf-8")
    assert "part_of" in note and "n-new" in pair.rs.done_list()
    assert len(pair.rs.fake.calls) == 2


def test_the_sessions_read_the_same_arguments_environment_and_work_folder(
    tmp_path: Path, tools: dw.Install
) -> None:
    pair = compare(tmp_path, tools, "run", "--budget", "1.25", **run_with(agree))
    first, second = pair.rs.fake.calls
    assert "place.json" in first["files"] and "check.json" not in first["files"]
    assert {"place.json", "check.json"} <= set(second["files"])
    assert "--max-budget-usd" in first["argv"] and "1.2500" in first["argv"]
    assert "--max-budget-usd" in second["argv"] and "1.2200" in second["argv"]
    assert "Bash" in first["argv"][first["argv"].index("--disallowedTools") + 1 :]
    assert first["settings"] == '{"disableAllHooks": true}'


def test_a_run_started_from_a_claude_session_drops_its_variables(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        agree(world)
        world.env.update({"CLAUDE_PROJECT_DIR": "/leftover", "CLAUDE_CODE_SESSION_ID": "s"})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert all("CLAUDE_PROJECT_DIR" not in call["env"] for call in pair.rs.fake.calls)


@pytest.mark.parametrize(
    ("kind", "place", "check"),
    [
        ("the check lists one of two rows", ("n-new", "n-two"), ("n-new",)),
        ("the check lists only a row place never proposed", ("n-new",), ("n-two",)),
        ("the check says none", ("n-new",), ()),
    ],
)
def test_two_sessions_that_disagree_apply_only_what_both_listed(
    tmp_path: Path, tools: dw.Install, kind: str, place: tuple[str, ...], check: tuple[str, ...]
) -> None:
    def setup(world: World) -> None:
        answer = world.rows(*check) if check else "none"
        world.fake.plan({"result": world.rows(*place)}, {"result": answer})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    note = lambda name: next(pair.rs.store.glob(f"knowledge/*/{name}.md")).read_text("utf-8")
    both = set(place) & set(check)
    for name in place:
        assert ("part_of" in note(name)) == (name in both), (kind, name)


def test_an_answer_that_is_no_rows_applies_nothing(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        world.fake.plan({"result": "I think n-new fits."})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert "the place answer is not rows or none" in pair.rs_out.out and not pair.rs.done_list()


def test_rows_for_a_changed_part_are_refused_and_the_rest_goes_on(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        both = world.rows("n-new") + "\n" + world.rows("n-two", fingerprint="0" * 10)
        world.fake.plan({"result": both}, {"result": world.rows("n-new")})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert "refused" in pair.rs_out.out.splitlines()[0]
    assert any(
        "place refusals: n-two: part changed" in p.read_text("utf-8")
        for p in pair.rs.state.rglob("log.txt")
    )


def test_an_answer_that_says_the_file_could_not_be_read_is_asked_again_next_run(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        row = world.rows("n-new")
        world.fake.plan(
            {"result": row},
            {"result": "I could not read the input file."},
            {"result": row},
            {"result": row},
        )

    def again(world: World) -> dw.Outcome:
        assert not world.done_list()  # the first run marked nothing done
        return world.start("run", *world.claude())

    pair = compare(tmp_path, tools, "run", **run_with(setup, after=again))
    assert "n-new" in pair.rs.done_list() and len(pair.rs.fake.calls) == 4


def test_a_mem_that_refuses_the_apply_marks_nothing_done_and_leaves_no_intent(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        row = world.rows("n-new")
        edit = (
            "p = os.path.join(os.environ['MEM_STORE'], 'syntheses', 'alpha.md')\n"
            "open(p, 'a', newline='\\n').write('\\nChanged by hand.\\n')"
        )
        world.fake.plan({"result": row}, {"result": row, "py": edit})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert not (pair.rs.folder / run_state.INTENT_FILE).exists()


def test_the_budget_left_is_passed_from_one_synthesis_to_the_next_and_stops_the_run(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        world.add_beta()
        row = world.rows("n-new")
        beta = world.rows("n-bio", synthesis="beta")
        world.fake.plan(
            {"result": row, "cost": 0.2},
            {"result": row, "cost": 0.2},
            {"result": beta, "cost": 0.2},
        )

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    budgets = [c["argv"][c["argv"].index("--max-budget-usd") + 1] for c in pair.rs.fake.calls]
    assert budgets == ["0.5000", "0.3000", "0.1000"] and "failed: budget spent" in pair.rs_out.out


def test_a_session_without_a_cost_stops_the_run(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        world.add_beta()
        world.fake.plan({"silent": True})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert "without a cost report" in pair.rs_out.out and len(pair.rs.fake.calls) == 1


def pad_place_input(world: World, size: int) -> None:
    """Lengthens the second unit of `alpha#basics` by whole bytes until the place session's input is `size` bytes."""
    found = json.loads(world.mem("synthesis", "integrate", "--candidates").stdout)[0]
    have = len(json.dumps(place_input(found), ensure_ascii=False, indent=1).encode("utf-8"))
    path = world.store / "syntheses" / "alpha.md"
    text = path.read_text(encoding="utf-8")
    path.write_text(text.replace("Borrowing ", "Borrowing" + "x" * (size - have) + " ", 1), "utf-8")
    found = json.loads(world.mem("synthesis", "integrate", "--candidates").stdout)[0]
    assert len(json.dumps(place_input(found), ensure_ascii=False, indent=1).encode("utf-8")) == size


@pytest.mark.parametrize(("extra", "refused"), [(0, False), (1, True)])
def test_an_input_at_the_cap_is_asked_and_one_byte_over_is_refused(
    tmp_path: Path, tools: dw.Install, extra: int, refused: bool
) -> None:
    def setup(world: World) -> None:
        pad_place_input(world, MAX_INPUT_BYTES + extra)
        world.fake.plan({"result": "none"}, default={"result": "none"})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert ("input refused" in pair.rs_out.out) is refused
    assert bool(pair.rs.fake.calls) is not refused


def test_a_failing_history_commit_is_logged_and_the_run_goes_on(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        agree(world)
        (world.store / ".git" / "index.lock").write_text(
            "", encoding="utf-8"
        )  # git refuses to commit

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    logs = "".join(p.read_text("utf-8") for p in pair.rs.state.rglob("log.txt"))
    assert "history commit (mem-integrate: before): exit 0" not in logs
    assert "history commit (mem-integrate: before): exit" in logs
    assert "n-new" in pair.rs.done_list()


def test_a_session_that_dies_without_a_result_ends_the_run_like_python(
    tmp_path: Path, tools: dw.Install
) -> None:
    def setup(world: World) -> None:
        world.fake.plan({"exit": 3})

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert not pair.rs.done_list() and "failed" in pair.rs_out.out


def test_a_run_that_finds_the_lock_taken_starts_nothing(tmp_path: Path, tools: dw.Install) -> None:
    held: list[int | None] = []

    def setup(world: World) -> None:
        agree(world)
        held.append(jobs.take_run_lock(world.auto))

    try:
        pair = compare(tmp_path, tools, "run", **run_with(setup))
    finally:
        for fd in held:
            if fd is not None:
                locks.release(fd)
    assert pair.rs_out.code == 0 and "a run holds the lock" in pair.rs_out.out
    assert not pair.rs.folder.exists() and not pair.rs.fake.calls


def test_a_run_with_nothing_new_starts_no_session(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        for note in json.loads(world.mem("synthesis", "integrate", "--candidates").stdout)[0][
            "notes"
        ]:
            run_state.mark_done(world.folder, note["handle"], note["digest"])

    pair = compare(tmp_path, tools, "run", **run_with(setup))
    assert pair.rs_out.code == 0 and not pair.rs.fake.calls and "cost: 0.000" in pair.rs_out.out


def test_no_claude_binary_is_a_failure_line(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(tmp_path, tools, "run", "--claude", "")
    assert "no claude binary" in pair.rs_out.out and "MEM_CLAUDE" in pair.rs_out.out


SESSION_PID = "session.pid"
SLEEPING = {
    "py": f"import time\nopen({SESSION_PID!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)"
}


def session_pid(each: World) -> int:
    for found in each.state.glob(f"integrate/*/*/work/*/{SESSION_PID}"):
        if text := found.read_text(encoding="utf-8"):
            return int(text)
    return 0


def interrupted(each: World, sig: int, *steps: dict) -> tuple[dw.Signalled, dict]:
    """A run signalled once its sleeping session is up, and what it left: the record, the intent, the done list,
    the store and its history (Python still commits in its `finally`)."""
    each.fake.plan(*steps, default=SLEEPING)
    ended, cleanup = dw.signal_run(
        each, ("run", "--store", str(each.store), *each.claude()), sig, lambda: session_pid(each)
    )
    try:
        left = iw.snapshot(each)
        for name in [n for n in left["state"] if n.endswith(SESSION_PID)]:
            del left["state"][name]
        left.pop("calls")
    finally:
        cleanup()
    return ended, left


def both_worlds(tmp_path: Path, tools: dw.Install) -> tuple[World, World]:
    return tuple(iw.make(tmp_path / impl, impl, tools) for impl in dw.IMPLS)  # type: ignore[return-value]


@pytest.mark.skipif(
    WINDOWS, reason="a POSIX signal; the console events are covered by the unit tests"
)
@pytest.mark.parametrize("session", ["place", "check"])
def test_an_interrupted_run_leaves_what_python_leaves(
    tmp_path: Path, tools: dw.Install, session: str
) -> None:
    """SIGINT in each session: the session is gone, no second session or apply starts, the record has no failure
    and no group, the closing commit is made; Python dies by the signal, Rust exits 130."""
    py, rs = both_worlds(tmp_path, tools)
    steps = () if session == "place" else ({"result": py.rows("n-new")},)
    ended_py, left_py = interrupted(py, signal.SIGINT, *steps)
    steps = () if session == "place" else ({"result": rs.rows("n-new")},)
    ended_rs, left_rs = interrupted(rs, signal.SIGINT, *steps)
    assert not rs.deferred_to_python
    assert ended_py.session_gone and ended_rs.session_gone
    assert ended_py.code in {130, -signal.SIGINT} and ended_rs.code == 130
    assert left_rs == left_py
    assert iw.run_state.read_intent(rs.folder) is None and not rs.done_list()


@pytest.mark.skipif(WINDOWS, reason="a POSIX signal")
@pytest.mark.parametrize(("name", "code"), [("SIGTERM", 143), ("SIGHUP", 129)])
def test_the_rust_driver_ends_its_session_on_each_other_signal(
    tmp_path: Path, tools: dw.Install, name: str, code: int
) -> None:
    rs = iw.make(tmp_path / "rs", "rs", tools)
    ended, left = interrupted(rs, getattr(signal, name))
    assert ended.session_gone and ended.code == code
    assert left["state"]
    assert not rs.done_list()


# A kill at a step: `mem` stops the driver right before (`intent`) or right after (`apply`) the `mem synthesis
# integrate` of the apply. The binary's sibling `mem` is a wrapper; Python's `mem` children load a `sitecustomize`.
KILLING_MEM = """#!/bin/sh
case "$*" in
  *"synthesis integrate"*"--group"*)
    [ "$KILL_AT" = intent ] && kill -9 $PPID && exit 1
    "$(dirname "$0")/mem-real" "$@"
    code=$?
    [ "$KILL_AT" = apply ] && kill -9 $PPID
    exit $code ;;
esac
exec "$(dirname "$0")/mem-real" "$@"
"""
KILLING_HOOK = """
if os.environ.get("KILL_AT") and {"synthesis", "integrate", "--group"} <= set(sys.argv):
    import atexit, signal
    if os.environ["KILL_AT"] == "intent":
        os.kill(os.getppid(), signal.SIGKILL)
        os._exit(1)
    atexit.register(os.kill, os.getppid(), signal.SIGKILL)
"""


def killing_install(folder: Path) -> dw.Install:
    kit = dw.install(folder, entries=(iw.ENTRY,))
    mem = kit.binary("mem")
    mem.rename(mem.with_name("mem-real"))
    mem.write_text(KILLING_MEM, encoding="utf-8", newline="\n")
    mem.chmod(mem.stat().st_mode | stat.S_IEXEC)
    hook = kit.hook / "sitecustomize.py"
    hook.write_text(hook.read_text(encoding="utf-8") + KILLING_HOOK, encoding="utf-8", newline="\n")
    return kit


def resume_with(world: World, impl: str) -> dw.Outcome:
    return (
        world.python_start("run", *world.claude())
        if impl == "py"
        else world.native_start("run", *world.claude())
    )


@pytest.mark.skipif(
    WINDOWS, reason="the stop is a shell wrapper around the binary's `mem` and a SIGKILL"
)
@pytest.mark.parametrize("at", ["intent", "apply"])
def test_a_run_killed_at_a_step_is_settled_by_the_next_run_of_either_version(  # ruff: ignore[complex-structure] - four worlds, two comparisons
    tmp_path: Path, at: str
) -> None:
    """Killed by each version right before the apply (the intent is on disk) or right after it (the group is in the
    log, not in the record, the notes not done), then taken up by each version: the four worlds leave the same
    state at the kill and the same state at the end: before the apply the notes are offered again and applied; after
    it the group is recorded, the notes are done, and no second apply happens."""
    kit = killing_install(tmp_path / "kit")
    ended: dict[tuple[str, str], tuple[dict, dict]] = {}
    for killer in dw.IMPLS:
        for finisher in dw.IMPLS:
            world = iw.make(tmp_path / f"{killer}-{finisher}", killer, kit)
            row = world.rows("n-new")
            world.fake.plan({"result": row}, {"result": row}, {"result": row}, {"result": row})
            world.env["KILL_AT"] = at
            killed = world.start("run", *world.claude())
            world.env.pop("KILL_AT")
            assert killed.code == -signal.SIGKILL, killed
            intent = (world.folder / run_state.INTENT_FILE).exists()
            assert intent, "the intent is on disk at the kill"
            at_kill = iw.snapshot(world, killed)
            assert ("n-new" in world.done_list()) is False
            final = resume_with(world, finisher)
            assert final.code == 0, final
            assert not (world.folder / run_state.INTENT_FILE).exists()
            assert "n-new" in world.done_list()
            ended[killer, finisher] = (at_kill, iw.snapshot(world, final))
    base_kill, base_final = ended["py", "py"]
    for key, (at_kill, final) in ended.items():
        for part, value in base_kill.items():
            if part != "calls":
                assert at_kill[part] == value, ("at the kill", key, part)
        for part, value in base_final.items():
            if part not in {"calls", "outcome"}:
                assert final[part] == value, ("at the end", key, part)
    expected_calls = 4 if at == "intent" else 2
    assert len(world_calls(tmp_path / "py-py")) == expected_calls


def world_calls(root: Path) -> list[str]:
    log = root / "fake" / "claude-log.jsonl"
    return log.read_text(encoding="utf-8").splitlines() if log.exists() else []
