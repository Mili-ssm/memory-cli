"""`mem-integrate run` as a process of its own (`integrate_world.ProcessWorld`, started through
`parity/driver_world.py`): the tests of `test_run.py` that patch nothing of the engine. Those that patch it stay in
`test_run.py`, in the in-process world."""

from __future__ import annotations

import json
import os
from pathlib import Path

import pytest
from integrate_store import LONG_AGO
from integrate_world import (  # ruff: ignore[unused-import]  (a fixture)
    flag_values,
    process_world,
    store_with_part,
)
from memory_cli import mem
from memory_cli.core import auto_state, headless, jobs
from memory_cli.integrate import state as run_state

pytestmark = pytest.mark.slow

CUTOFF = LONG_AGO + 1000
ONE_RUN_SESSIONS = 2
FOUR_SESSIONS = 4
UNIT_TWO = 2
FAKE_COST = 0.02
SMALL_BUDGET = "0.0001"


@pytest.fixture
def world(process_world):
    """The tests below read as the in-process ones do: `world` is the process world."""
    return process_world


def test_run_integrates_one_note_end_to_end(world):
    row = world.row("n-new")
    world.answers(row, row)
    code, out = world.run()
    assert code == 0
    assert "applied\tn-new" in world.mem_log and world.attached("n-new")
    assert [c["tools"] for c in world.sessions] == ["Read"] * ONE_RUN_SESSIONS
    assert world.commits()[:2] == ["mem-integrate: after", "mem-integrate: before"]
    assert "synthesis" in out and "placed" in out and "siblings" not in out
    group = world.record().groups
    assert [(g.handles, g.kind) for g in group] == [(["s:alpha"], "integrate")]
    assert group[0].group_id


def test_every_session_argv_allows_read_of_the_work_folder(world):
    world.answers(world.row("n-new"), world.row("n-new"))
    world.run()
    sessions = world.sessions
    assert sessions
    for c in sessions:
        (allowed,) = c["allowed_tools"]
        assert allowed.startswith("Read(//") and allowed.endswith("/work/0/**)")
        assert headless.permission_path(world.folder) in allowed


def test_session_has_no_write_or_shell_tools(world):
    world.answers(world.row("n-new"), world.row("n-new"))
    world.run()
    assert world.sessions
    for c in world.sessions:
        assert c["tools"] == "Read" and "Bash" not in " ".join(c["allowed_tools"])
        settings = c["argv"][c["argv"].index("--settings") + 1]
        assert json.loads(Path(settings).read_text(encoding="utf-8")) == {"disableAllHooks": True}
        assert c["argv"][c["argv"].index("--model") + 1] == "haiku"
        assert flag_values(c["argv"], "--disallowedTools") == ["Bash", "WebSearch", "WebFetch"]
        assert flag_values(c["argv"], "--effort") == ["medium"]


def test_run_applies_nothing_on_malformed_answer(world):
    world.answers("I think n-new fits the first part.")
    code, out = world.run()
    assert code == 0 and not world.attached("n-new")
    assert "failed:" in out and world.record().groups == []
    assert len(world.sessions) == 1


def test_checker_must_agree(world):
    world.answers(world.row("n-new"), "none")
    assert world.run()[0] == 0
    assert not world.attached("n-new") and world.record().groups == []
    done = run_state.read_done(world.folder)
    assert {"n-new", "n-dup"} <= set(done)


def test_malformed_check_answer_keeps_none(world):
    world.answers(world.row("n-new"), "sure, go ahead")
    _, out = world.run()
    assert not world.attached("n-new") and "failed:" in out


def test_check_keeps_only_rows_in_both_answers(world):
    world.answers(
        f"{world.row('n-new')}\n{world.row('n-dup', 'unit 2')}",
        world.row("n-new"),
    )
    world.run()
    assert world.attached("n-new") and not world.attached("n-dup")


def test_row_the_check_invents_is_not_kept(world):
    world.answers(world.row("n-new"), world.row("n-dup", "unit 2"))
    world.run()
    assert not world.attached("n-new") and not world.attached("n-dup")


def test_run_skips_superseded_and_disputed(world):
    world.store.edit_meta("n-new", "superseded_by: n-dup")
    world.store.edit_meta("n-dup", "disputed: true")
    world.answers(world.row("n-new"), world.row("n-new"))
    world.run()
    assert world.sessions == []


def test_place_input_lists_the_notes_offered(world):
    world.answers("none")
    world.run()
    data = json.loads(world.work_file("place.json").read_text(encoding="utf-8"))
    assert {n["note"] for n in data["notes"]} == {"n-new", "n-dup"}
    (part,) = data["parts"]
    assert part["part"] == "s:alpha#basics" and part["fingerprint"] == world.store.fingerprint()


def test_check_input_has_claim_and_target_text(world):
    world.answers(f"{world.row('n-new')}\n{world.row('n-dup', 'unit 2')}", "none")
    world.run()
    data = json.loads(world.work_file("check.json").read_text(encoding="utf-8"))
    by_row = {item["row"]: item for item in data["rows"]}
    new = by_row[world.row("n-new")]
    assert (
        new["claim"] == "Rust moves values by default."
        and "Values have exactly" in data["parts"]["s:alpha#basics"]
        and new["part"] == "s:alpha#basics"
    )
    dup = by_row[world.row("n-dup", "unit 2")]
    assert dup["sentence"].startswith("Borrowing lends a value without moving it.")
    assert dup["unit"] == UNIT_TWO


def test_done_list_skips_unchanged_note_on_second_run(world):
    world.answers("none")
    world.run()
    assert len(world.sessions) == 1
    world.run()
    assert len(world.sessions) == 1  # nothing offered: both notes are done
    path = world.store.note_path("n-new")
    path.write_text(path.read_text(encoding="utf-8") + "\nAn owner edit.\n", encoding="utf-8")
    world.answers("none")
    world.fake.count_file.unlink()
    world.run()
    data = json.loads(world.work_file("place.json").read_text(encoding="utf-8"))
    assert [n["note"] for n in data["notes"]] == ["n-new"]


def test_one_session_per_synthesis(world):
    both = f"{world.row('n-new')}\n{world.row('n-dup', 'unit 2')}"
    world.answers(both, both)
    world.run()
    assert len(world.sessions) == ONE_RUN_SESSIONS  # two notes, one synthesis: not 4
    assert world.attached("n-new") and world.attached("n-dup")
    assert len(world.record().groups) == 1


def test_note_on_two_syntheses_applied_once(world):
    world.store.add_beta()
    world.store.new_note("n-both", "Both topics take this claim.")
    world.store.set_line("n-both", "topics", ["ml", "algorithms"])
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    both_in_beta = world.row("n-both", handle="beta")  # candidates offer it to alpha only
    beta_row = world.row("n-beta", handle="beta")
    world.answers(world.row("n-both"), world.row("n-both"), f"{both_in_beta}\n{beta_row}", beta_row)
    world.run()
    assert len(world.sessions) == FOUR_SESSIONS  # the second synthesis did propose the shared note
    assert [g.handles for g in world.record().groups] == [["s:alpha"], ["s:beta"]]
    assert world.store.meta("n-both")["part_of"] == "alpha#basics"
    assert world.store.meta("n-beta")["part_of"] == "beta#basics"
    assert "n-both" not in world.store.section("beta")
    assert "refused\tn-both" not in world.mem_log and "n-both" in world.mem_log


def test_busy_lock_starts_nothing(world):
    fd = jobs.take_run_lock(auto_state.auto_dir(jobs.state_dir(), world.store.root))
    assert fd is not None
    try:
        code, out = world.run()
    finally:
        os.close(fd)
    assert code == 0 and "holds the lock" in out
    assert world.sessions == [] and world.commits() == []


def test_budget_stops_run(world):
    row = world.row("n-new")
    world.answers({"answer": row, "cost": FAKE_COST}, row)
    _, out = world.run("--budget", SMALL_BUDGET)
    assert "budget spent" in out
    assert flag_values(world.sessions[0]["argv"], "--max-budget-usd") == [SMALL_BUDGET]
    assert len(world.sessions) == 1 and not world.attached("n-new")
    assert world.record().groups == []


def test_run_does_not_inflate_new_since(world):
    for path in world.store.root.rglob("*"):
        if path.is_file():
            os.utime(path, (LONG_AGO, LONG_AGO))

    def count() -> int:
        world.capsys.readouterr()
        assert (
            mem.main(["--root", str(world.store.root), "curate", "--new-since", str(CUTOFF)]) == 0
        )
        return int(world.capsys.readouterr().out.strip())

    before = count()
    world.answers(world.row("n-new"), world.row("n-new"))
    world.run()
    assert world.attached("n-new")
    assert count() == before


def test_interrupted_run_keeps_its_groups(world):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    row = world.row("n-new")
    world.answers(row, row, {"answer": "boom", "error": True})
    _, out = world.run()
    record = world.record()
    assert [g.handles for g in record.groups] == [["s:alpha"]]
    assert record.failures and "failed:" in out
    assert "n-beta" not in run_state.read_done(world.folder)


def test_dry_run_changes_nothing(world):
    before = world.store.snapshot()
    code, out = world.run("--dry-run")
    assert code == 0 and "tokens" in out and "alpha: 2 notes" in out
    assert world.sessions == [] and world.commits() == []
    assert world.store.snapshot() == before
    assert not world.folder.exists()


def test_each_session_gets_the_budget_left(world):
    row = world.row("n-new")
    world.answers({"answer": row, "cost": FAKE_COST}, {"answer": row, "cost": FAKE_COST})
    world.run("--budget", "0.05")
    left = [float(flag_values(c["argv"], "--max-budget-usd")[0]) for c in world.sessions]
    assert left == [pytest.approx(0.05), pytest.approx(0.05 - FAKE_COST)]


def test_session_without_result_line_applies_nothing(world):
    world.answers({"silent": True, "answer": ""})
    _, out = world.run()
    assert "failed:" in out and world.record().failures
    assert world.record().groups == [] and not world.attached("n-new")
    assert run_state.read_done(world.folder) == {}


def test_cost_column_counts_failed_sessions(world):
    row = world.row("n-new")
    world.answers({"answer": row, "cost": FAKE_COST}, {"answer": "x", "error": True, "cost": 0.05})
    _, out = world.run()
    table_row = next(line for line in out.splitlines() if line.startswith("alpha"))
    assert table_row.split(" | ")[-1].strip() == "0.070"
    assert "cost: 0.070" in out


@pytest.mark.parametrize("cost", [None, True, -1, float("nan"), float("inf")])
def test_unknown_spend_stops_before_next_synthesis(world, cost):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    world.answers({"answer": "none", "cost": cost}, "none")
    _, out = world.run()
    assert len(world.sessions) == 1 and "cost report" in out
    assert run_state.read_done(world.folder) == {}


def test_over_cap_checked_answer_is_not_applied_and_stops_run(world):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    row = world.row("n-new")
    world.answers({"answer": row, "cost": 0.02}, {"answer": row, "cost": 0.04}, "none")
    _, out = world.run("--budget", "0.05")
    assert len(world.sessions) == ONE_RUN_SESSIONS and "budget spent" in out
    assert not world.attached("n-new") and run_state.read_done(world.folder) == {}
    assert world.record().cost == pytest.approx(0.06)


def test_exact_cap_checked_answer_is_applied_but_no_next_session(world):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    row = world.row("n-new")
    world.answers({"answer": row, "cost": 0.02}, {"answer": row, "cost": 0.02}, "none")
    world.run("--budget", "0.04")
    assert len(world.sessions) == ONE_RUN_SESSIONS and world.attached("n-new")
    assert "n-beta" not in run_state.read_done(world.folder)


def test_manual_run_continues_after_malformed_answer(world):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    world.answers("malformed", "none")
    world.run()
    assert len(world.sessions) == ONE_RUN_SESSIONS
    assert "n-beta" in run_state.read_done(world.folder)


def test_the_driver_is_started_as_a_process_of_its_own(world):
    world.run("--dry-run")
    (command,) = world.process.commands
    # the Rust binary by its name, or Python's `--bin mem-integrate`
    assert any(Path(part).stem == "mem-integrate" for part in command) and "--dry-run" in command
