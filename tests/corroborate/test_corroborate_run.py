"""`mem-corroborate`: the run, journal, undo and status of the pass."""

import datetime
import json
import os
from pathlib import Path

import pytest
from corroborate_world import (
    BRIEF,
    BRIEF2,
    OPTION,
    TODAY,
    calls,
    fake_plugin,
    glob,
    globals_,
    group,
    ident,
    lesson,
    lessons,
    log_lines,
    mem_run,
    model,
    project_records,
    run,
    run_main,
    snapshot,
    status,
    two_projects,
    verdict,
    w,
)
from memory_cli.capture import state as capture_state
from memory_cli.core import jobs
from memory_cli.corroborate import decide as corroborate_decide
from memory_cli.corroborate import state as corroborate_state
from memory_cli.entry import corroborate
from memory_cli.memories import records
from support.executables import write_fake
from support.markers import posix_permissions
from support.modes import assert_mode

__all__ = ["w"]  # re-exported: pytest finds the fixture in this module by its name

CALLS_PER_PASS = 2  # one model call to group, one to verify
CALLS_TWO_PASSES = 4
CALLS_THREE_PASSES = 6
PAIR_SIZE = 2  # a group of two lessons: two projects, two refused marks, two links
EXIT_USAGE = 2
PRIVATE_FILE_MODE = 0o600


def test_state_module_keeps_the_curation_log_name_of_records():
    assert (
        corroborate_state.CURATION_LOG == records.CURATION_LOG
    )  # a local copy that must not drift


def test_main_takes_its_arguments_from_argv(w, capsys):
    assert corroborate.main(["status"]) == 0
    assert capsys.readouterr().out.strip()


def test_two_projects_make_one_established_global_record(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    done = run_main(w)
    assert done.returncode == 0, done.stderr
    (g,) = globals_(w)
    assert g.claim.startswith("Hand a subagent the check")
    assert sorted(g.sources) == sorted([
        f"session s1 project {records.project_key(w.pa)}",
        f"session s2 project {records.project_key(w.pb)}",
    ])
    assert (
        records.standing(g) == "established" and g.released and g.triage is None
    )  # a light lesson waits for nobody
    for project in (w.pa, w.pb):
        (m,) = project_records(project).values()
        assert m.promote == "done" and m.general == g.handle
    assert status(w)["state"] == "ok"
    line = log_lines(w)[-1]
    assert (line["written"], line["links"], line["verified"], line["failed"]) == (1, 2, 1, None)
    assert calls(w) == CALLS_PER_PASS


def test_a_parent_and_its_child_do_not_make_an_established_global_record(w):
    home = w.tmp / "home"
    w.pa, w.pb = home / "ws", home / "ws" / "child"
    for p in (w.pa, w.pb):
        records.project_dir(p).mkdir(parents=True)
    (w.data / "projects.json").write_text(
        json.dumps({p.name: {"path": str(p), "seen": TODAY.isoformat()} for p in (w.pa, w.pb)})
    )
    a, b = two_projects(w)
    model(w, [group(a, b)])
    done = run_main(w)
    assert done.returncode == 0, done.stderr
    (g,) = globals_(w)
    key_a, key_b = records.project_key(w.pa), records.project_key(w.pb)
    assert f"project {key_b} under {key_a}" in g.sources
    assert len(records.projects(g)) == 1 and records.standing(g) == "unconfirmed"


def test_one_project_makes_a_quarantined_record(w):
    lesson(w, w.pa, BRIEF, ("s1",))
    a = ident(w, "Brief the subagent")
    model(w, [group(a)])
    assert run_main(w).returncode == 0
    (g,) = globals_(w)
    assert records.standing(g) == "unconfirmed" and records.quarantined(g)
    assert (
        g.body.strip()
        == "Written by the corroboration pass; its sightings are the sessions and projects in `sources`."
    )
    found = mem_run(
        "search",
        "acceptance",
        env={k: v for k, v in os.environ.items() if k != "MEM_PROJECT"},
        cwd=w.tmp,
    )
    assert g.handle not in found.stdout


def test_rerun_after_a_stop_joins_the_record(w):
    g = glob(
        w, "Hand a subagent the check that tells it the task is done before it starts.", ("s1",)
    )
    lesson(w, w.pa, BRIEF, ("s1",))
    lesson(w, w.pb, BRIEF2, ("s2",))
    model(w, [group(f"g:{g.handle}", ident(w, "Brief the subagent"), ident(w, "Give a subagent"))])
    assert run_main(w).returncode == 0
    (only,) = globals_(w)
    assert only.handle == g.handle and len(records.projects(only)) == PAIR_SIZE
    for project in (w.pa, w.pb):
        (m,) = project_records(project).values()
        assert m.general == g.handle and m.promote == "done"
    assert log_lines(w)[-1]["written"] == 0


def test_two_global_records_of_one_lesson_are_merged(w):
    old = glob(
        w,
        "Hand a subagent the check that tells it the task is done before it starts.",
        ("s1",),
        created=TODAY - datetime.timedelta(days=3),
    )
    new = glob(
        w,
        "Give a subagent the check that tells it the task is done before it starts.",
        ("s2",),
        project=w.pb,
    )
    model(w, [group(f"g:{old.handle}", f"g:{new.handle}")])
    assert run_main(w).returncode == 0
    kept = {m.handle: m for m in records.load_memories(w.gmem, "global")}
    assert kept[new.handle].status == "superseded" and kept[old.handle].status == "active"
    assert {"session s1", "session s2"} <= set(records.sessions(kept[old.handle]))
    assert log_lines(w)[-1]["merges"] == 1


def test_nothing_new_starts_no_model(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    assert run_main(w).returncode == 0
    before = calls(w)
    again = run_main(w, mode="never")
    assert again.returncode == 0 and calls(w) == before
    assert log_lines(w)[-1]["skipped"] == "nothing new"


def test_bad_model_file_writes_nothing(w):
    two_projects(w)
    model(w, "this is not json", verdicts=None)
    before = snapshot(w)
    assert run_main(w).returncode == 0
    assert status(w)["state"] == "ok" and log_lines(w)[-1]["dropped"] > 0
    assert snapshot(w) == before and calls(w) == 1


def test_unverified_group_is_not_applied(w):
    a, b = two_projects(w)
    model(w, [group(a, b)], [verdict(1, same=False)])
    before = snapshot(w)
    assert run_main(w).returncode == 0
    assert snapshot(w) == before
    seen = json.loads((w.cdir / "seen.json").read_text())
    assert len(seen["refused"]) == PAIR_SIZE
    assert log_lines(w)[-1]["verified"] == 0


def test_a_group_refused_only_for_its_rewording_is_not_applied_and_not_marked(w):
    a, b = two_projects(w)
    model(w, [group(a, b)], [verdict(1, faithful=False)])
    before = snapshot(w)
    assert run_main(w).returncode == 0
    assert snapshot(w) == before
    assert not json.loads((w.cdir / "seen.json").read_text()).get(
        "refused"
    )  # the next run rewords it again
    assert log_lines(w)[-1]["verified"] == 0


@pytest.mark.parametrize("verdicts", [None, "garbage"])
def test_missing_verdicts_apply_nothing(w, verdicts):
    a, b = two_projects(w)
    model(w, [group(a, b)], verdicts)
    before = snapshot(w)
    assert run_main(w).returncode == 0
    assert snapshot(w) == before and calls(w) == CALLS_PER_PASS
    assert log_lines(w)[-1]["verified"] == 0


def test_existing_global_claim_is_never_rewritten(w):
    g = glob(
        w, "Hand a subagent the check that tells it the task is done before it starts.", ("s1",)
    )
    lesson(w, w.pb, BRIEF2, ("s2",))
    model(
        w,
        [
            group(
                f"g:{g.handle}",
                ident(w, "Give a subagent"),
                claim="A completely different wording of it all.",
            )
        ],
    )
    assert run_main(w).returncode == 0
    (after,) = globals_(w)
    assert after.claim == g.claim and "different wording" not in after.path.read_text()


def test_forbidden_term_refuses_the_group_once(w):
    terms = w.tmp / "mem-config" / "agent-memory" / "forbidden-terms"
    terms.parent.mkdir(parents=True)
    terms.write_text("zebra\n")
    a, b = two_projects(w)
    model(w, [group(a, b, claim="Hand a subagent the check first, as the zebra team found.")])
    assert run_main(w).returncode == 0
    line = log_lines(w)[-1]
    assert line["refused"] == 1 and line["links"] == 0 and status(w)["state"] == "ok"
    assert globals_(w) == []
    for project in (w.pa, w.pb):
        assert not any(m.general for m in project_records(project).values())
    again = run_main(w, mode="never")
    assert again.returncode == 0 and log_lines(w)[-1]["skipped"] == "nothing new"


def test_same_project_duplicates_are_merged(w):
    older = lesson(w, w.pa, BRIEF, ("s1",), created=TODAY - datetime.timedelta(days=2))
    newer = lesson(w, w.pa, BRIEF2, ("s2",))
    model(w, [group(ident(w, "Brief the subagent"), ident(w, "Give a subagent"))])
    assert run_main(w).returncode == 0
    found = project_records(w.pa)
    assert found[newer.handle].status == "superseded" and found[older.handle].status == "active"
    assert {"session s1", "session s2"} <= set(records.sessions(found[older.handle]))
    assert log_lines(w)[-1]["merges"] == 1


def test_refused_merge_is_counted_not_forced(w):
    one = lesson(
        w,
        w.pa,
        "Run the whole suite 2 times before a release to catch flaky tests.",
        ("s1",),
        created=TODAY - datetime.timedelta(days=1),
    )
    two = lesson(
        w, w.pa, "Run the whole suite 3 times before a release to catch flaky tests.", ("s2",)
    )
    model(w, [group(ident(w, "suite 2 times"), ident(w, "suite 3 times"))])
    assert run_main(w).returncode == 0
    line = log_lines(w)[-1]
    assert line["merges"] == 0 and line["refused"] == 1
    found = project_records(w.pa)
    assert found[one.handle].status == found[two.handle].status == "active"
    assert (
        globals_(w) == []
        and len(json.loads((w.cdir / "seen.json").read_text())["refused"]) == PAIR_SIZE
    )


def full_run(w):
    """A run with a write, a sighting, a link and a merge."""
    g = glob(
        w,
        "Hand a subagent the check that tells it the task is done before it starts.",
        ("s1",),
        project=w.pb,
    )
    lesson(w, w.pb, BRIEF2, ("s2",))
    lesson(
        w,
        w.pa,
        "Read the failing test output to the end before changing code, because the cause is often in the last lines.",
        ("s3",),
        created=TODAY - datetime.timedelta(days=1),
    )
    lesson(
        w,
        w.pa,
        "Read the test output to the end before you change code: the last lines often hold the cause.",
        ("s4",),
    )
    first = group(f"g:{g.handle}", ident(w, "Give a subagent"))
    second = group(
        ident(w, "Read the failing test"),
        ident(w, "Read the test output"),
        claim="Read a failing test's whole output before changing code; the cause may be in its last lines.",
    )
    model(w, [first, second])
    before = snapshot(w)
    assert run_main(w).returncode == 0
    return before, g


@pytest.mark.slow
def test_undo_restores_every_file(w):
    before, _ = full_run(w)
    line = log_lines(w)[-1]
    assert (line["written"], line["sightings"], line["links"], line["merges"]) == (1, 1, 2, 1)
    assert snapshot(w) != before
    stamp = Path(status(w)["log"]).name
    done = run(w, stamp, cmd="undo", claude=False)
    assert done.returncode == 0, done.stderr
    assert snapshot(w) == before


def test_undo_refuses_when_a_file_changed(w):
    full_run(w)
    after = snapshot(w)
    edited = next(m for m in globals_(w) if "Read a failing" in m.claim)
    edited.path.write_text(edited.path.read_text() + "\nedited by the owner\n")
    after[str(edited.path)] = edited.path.read_bytes()
    done = run_main(w, Path(status(w)["log"]).name, cmd="undo", claude=False)
    assert done.returncode == 1 and edited.path.name in done.stderr
    assert snapshot(w) == after


def test_groups_file_starts_no_model(w):
    a, b = two_projects(w)
    reviewed = w.tmp / "reviewed.json"
    reviewed.write_text(json.dumps({"groups": [group(a, b)]}))
    done = run_main(w, "--groups", str(reviewed), mode="never")
    assert done.returncode == 0, done.stderr
    assert len(globals_(w)) == 1 and calls(w) == 0


def test_dry_run_writes_only_the_out_file(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    before = snapshot(w)
    out = w.tmp / "plan.json"
    done = run_main(w, "--dry-run", "--out", str(out))
    assert done.returncode == 0, done.stderr
    plan = json.loads(out.read_text())
    assert plan["plan"][0]["actions"][0]["kind"] == "write_global" and plan["verdicts"]["verdicts"]
    assert snapshot(w) == before and calls(w) == CALLS_PER_PASS and not w.cdir.exists()


@pytest.mark.slow
def test_auto_does_nothing_without_the_option(w):
    two_projects(w)
    done = run(w, cmd="auto")
    assert done.returncode == 0 and not done.stdout and not done.stderr and not w.cdir.exists()
    a, b = ident(w, "Brief the subagent"), ident(w, "Give a subagent")
    model(w, [group(a, b)])
    done = run(w, cmd="auto", env={OPTION: "true"})
    assert done.returncode == 0 and not done.stdout and not done.stderr and len(globals_(w)) == 1


def test_lock_held_skips(w):
    two_projects(w)
    held = jobs.take_run_lock(w.cdir)
    assert held is not None
    try:
        done = run_main(w, mode="never")
    finally:
        os.close(held)
    assert done.returncode == 0 and "lock" in log_lines(w)[-1]["skipped"] and calls(w) == 0


@pytest.mark.slow
def test_model_failure_leaves_a_failure_line_until_ack(w):
    two_projects(w)
    done = run(w, mode="exit1")
    assert done.returncode == 1
    assert status(w)["state"] == "failed" and jobs.failure(status(w), 0)
    assert "fingerprint" not in jobs.read_json(w.cdir / "seen.json")
    assert run(w, cmd="ack", claude=False).returncode == 0
    assert jobs.failure(status(w), 0) is None


def test_no_project_name_or_path_in_log_and_lessons_file(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    assert run_main(w).returncode == 0
    run_dir = Path(status(w)["log"])
    texts = [
        (w.cdir / "log.jsonl").read_text(),
        (run_dir / "lessons.txt").read_text(),
        (run_dir / "verify" / "groups.txt").read_text(),
    ]
    for text in texts:
        assert "alpha" not in text and "beta" not in text and str(w.tmp) not in text
    assert_mode(run_dir, 0o700)


def test_promote_done_to_names_an_existing_global_record(w):
    m = lesson(w, w.pa, BRIEF, ("s1",))
    g = glob(
        w, "Hand a subagent the check that tells it the task is done before it starts.", ("s1",)
    )
    env = {**os.environ, "MEM_PROJECT": str(w.pa)}
    bad = mem_run(
        "promote",
        "--done",
        f"m:{m.handle}",
        "--to",
        "m:nope",
        env=env,
    )
    assert bad.returncode == EXIT_USAGE and project_records(w.pa)[m.handle].general is None
    good = mem_run(
        "promote",
        "--done",
        f"m:{m.handle}",
        "--to",
        f"m:{g.handle}",
        env=env,
    )
    assert good.returncode == 0 and project_records(w.pa)[m.handle].general == g.handle


def seen(w):
    return jobs.read_json(w.cdir / "seen.json")


def key_of(x):
    return (
        f"{records.project_key(x.project)}:{x.memory.handle}"
        if x.project is not None
        else f"g:{x.memory.handle}"
    )


@pytest.mark.slow
def test_a_failing_mem_call_is_a_failure_not_a_refusal(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    flag = w.tmp / "flag"
    broken = fake_plugin(
        w,
        f'if argv[:1] == ["promote"] and not Path({str(flag)!r}).exists():\n'
        f'    Path({str(flag)!r}).touch()\n    print("boom", file=sys.stderr)\n    sys.exit(2)',
    )
    assert run(w, corr=broken).returncode == 0
    line = log_lines(w)[-1]
    assert (line["written"], line["links"], line["refused"], line["failed_actions"]) == (1, 0, 0, 1)
    assert "fingerprint" not in seen(w) and not seen(w).get("refused")
    assert run(w).returncode == 0
    line = log_lines(w)[-1]
    assert (
        line["links"] == PAIR_SIZE and line["failed_actions"] == 0 and calls(w) == CALLS_TWO_PASSES
    )
    for project in (w.pa, w.pb):
        (m,) = project_records(project).values()
        assert m.promote == "done"


@pytest.mark.parametrize("missing", ["groups", "verdicts"])
def test_a_session_that_leaves_no_file_saves_no_fingerprint(w, missing):
    a, b = two_projects(w)
    model(w, [group(a, b)], None if missing == "verdicts" else "all")
    if missing == "groups":
        w.patch.delenv("FAKE_GROUPS")
    assert run_main(w).returncode == 0
    assert status(w)["state"] == "ok" and log_lines(w)[-1]["dropped"] > 0
    assert "fingerprint" not in seen(w) and not seen(w).get("refused")
    first = calls(w)
    model(w, [group(a, b)])
    assert run_main(w).returncode == 0 and calls(w) > first and len(globals_(w)) == 1


def merged_then_refused(w):
    """Two duplicates of one project and one of another: the merge is applied, then the write is refused."""
    terms = w.tmp / "mem-config" / "agent-memory" / "forbidden-terms"
    terms.parent.mkdir(parents=True, exist_ok=True)
    terms.write_text("zebra\n")
    lesson(w, w.pa, BRIEF, ("s1",), created=TODAY - datetime.timedelta(days=2))
    lesson(w, w.pa, BRIEF2, ("s2",))
    lesson(
        w,
        w.pb,
        "Hand over the acceptance check before the subagent starts, so it knows when it is done.",
        ("s3",),
    )
    ids = [
        ident(w, "Brief the subagent"),
        ident(w, "Give a subagent"),
        ident(w, "Hand over the acceptance"),
    ]
    model(w, [group(*ids, claim="Hand a subagent the check first, as the zebra team found.")])
    before = snapshot(w)
    assert run_main(w).returncode == 0
    return before, terms


def test_marks_use_the_fingerprint_after_the_runs_own_writes(w):
    merged_then_refused(w)
    assert log_lines(w)[-1]["merges"] == 1 and log_lines(w)[-1]["refused"] == 1
    marks = seen(w)["refused"]
    live = {key_of(x): corroborate_decide.lesson_fingerprint(x) for x in lessons(w)}
    assert marks and all(live.get(k) == v for k, v in marks.items())
    assert len(marks) == len(live)


def test_a_refused_group_is_not_applied_again_until_a_lesson_changes(w):
    terms = w.tmp / "mem-config" / "agent-memory" / "forbidden-terms"
    terms.parent.mkdir(parents=True)
    terms.write_text("zebra\n")
    a, b = two_projects(w)
    model(w, [group(a, b, claim="Hand a subagent the check first, as the zebra team found.")])
    assert run_main(w).returncode == 0 and log_lines(w)[-1]["refused"] == 1
    terms.unlink()
    lesson(
        w,
        w.pa,
        "Read the failing test output to the end before changing code, because the cause is often there.",
    )
    a, b = ident(w, "Brief the subagent"), ident(w, "Give a subagent")
    model(w, [group(a, b)])
    first = calls(w)
    assert run_main(w).returncode == 0
    line = log_lines(w)[-1]
    assert (
        calls(w) == first + 1
        and line["skipped"] is None
        and (line["written"], line["refused"]) == (0, 0)
    )
    assert globals_(w) == []
    env = {**os.environ, "MEM_PROJECT": str(w.pa)}
    handle = ident(w, "Brief the subagent").split(":")[-1]
    done = mem_run(
        "confirm",
        f"m:{handle}",
        "--source=session s9",
        env=env,
        cwd=w.tmp,
    )
    assert done.returncode == 0, done.stderr
    assert run_main(w).returncode == 0 and len(globals_(w)) == 1


@posix_permissions  # the interruption is a folder `chmod` made unwritable
def test_undo_can_be_repeated_after_an_interruption(w):
    before, _ = full_run(w)
    stamp = Path(status(w)["log"]).name
    w.gmem.chmod(0o500)
    try:
        broken = run_main(w, stamp, cmd="undo", claude=False)
    finally:
        w.gmem.chmod(0o700)
    assert broken.returncode == 1 and ".md" in broken.stderr and snapshot(w) != before
    done = run_main(w, stamp, cmd="undo", claude=False)
    assert done.returncode == 0, done.stderr
    assert snapshot(w) == before
    again = run_main(w, stamp, cmd="undo", claude=False)
    assert again.returncode == 0 and "already undone" in again.stdout


def test_undo_restores_the_curation_log_too(w):
    seeded = records.project_dir(w.pa) / records.CURATION_LOG
    seeded.write_text(
        json.dumps({"t": "2020-01-01T00:00:00Z", "action": "x", "handle": "none", "before": ""})
        + "\n"
    )
    before, _ = full_run(w)
    logs = list(records.project_dir(w.pa).glob(".curation-log")) + list(
        w.gmem.glob(".curation-log")
    )
    assert seeded.read_bytes() != before[str(seeded)]
    done = run_main(w, Path(status(w)["log"]).name, cmd="undo", claude=False)
    assert done.returncode == 0, done.stderr
    assert snapshot(w) == before and logs


def test_undo_clears_the_fingerprint_and_the_marks_of_the_run(w):
    before, _ = merged_then_refused(w)
    assert "fingerprint" in seen(w) and seen(w)["refused"]
    assert run_main(w, Path(status(w)["log"]).name, cmd="undo", claude=False).returncode == 0
    assert snapshot(w) == before
    assert "fingerprint" not in seen(w) and not seen(w).get("refused")
    first = calls(w)
    assert run_main(w).returncode == 0 and calls(w) > first


def test_restored_files_are_private(w):
    full_run(w)
    for p in list(records.project_dir(w.pa).glob("*.md")) + list(
        records.project_dir(w.pb).glob("*.md")
    ):
        p.chmod(0o644)
    done = run_main(w, Path(status(w)["log"]).name, cmd="undo", claude=False)
    assert done.returncode == 0, done.stderr
    for p in records.project_dir(w.pa).glob("*.md"):
        assert_mode(p, PRIVATE_FILE_MODE)


def runs_of(w):
    return sorted(p.name for p in (w.cdir / "runs").iterdir()) if (w.cdir / "runs").exists() else []


def test_a_run_that_skips_leaves_no_run_folder(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    env = {OPTION: "true"}
    assert run_main(w, cmd="auto", env=env).returncode == 0
    assert len(runs_of(w)) == 1
    for _ in range(3):
        assert run_main(w, cmd="auto", env=env, mode="never").returncode == 0
    held = jobs.take_run_lock(w.cdir)
    assert held is not None
    try:
        lesson(
            w,
            w.pa,
            "Read the failing test output to the end before changing code, because the cause is often there.",
        )
        assert run_main(w, mode="never").returncode == 0
    finally:
        os.close(held)
    assert len(runs_of(w)) == 1


def test_old_run_folders_are_pruned_after_a_failure(w):
    two_projects(w)
    runs = w.cdir / "runs"
    runs.mkdir(parents=True)
    for i in range(capture_state.KEEP_RUNS + 5):
        d = runs / f"old-{i:02d}"
        d.mkdir()
        os.utime(d, (1_700_000_000 + i, 1_700_000_000 + i))
    capture_state_now = __import__("time").time()
    for d in runs.iterdir():
        os.utime(d, (capture_state_now - 3600 - int(d.name[4:]) * 60,) * 2)
    assert run_main(w, mode="exit1").returncode == 1
    assert len(runs_of(w)) == capture_state.KEEP_RUNS


def test_a_failure_stays_until_ack(w):
    a, b = two_projects(w)
    assert run_main(w, mode="exit1").returncode == 1
    assert jobs.failure(status(w), 0)
    model(w, [group(a, b)])
    assert run_main(w).returncode == 0 and status(w)["state"] == "ok"
    assert jobs.failure(status(w), 0)
    assert run_main(w, cmd="ack", claude=False).returncode == 0
    assert jobs.failure(status(w), 0) is None


@pytest.mark.slow
def test_the_session_has_only_read_and_write_and_no_mem(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    plugin_bin = w.tmp / "plugin" / "bin"  # a `mem` on PATH, as a plugin's launchers put one there
    plugin_bin.mkdir(parents=True)
    write_fake(plugin_bin, "mem", "import sys\nsys.exit(0)\n")
    path = f"{plugin_bin}:{os.environ['PATH']}"
    assert run(w, env={"PATH": path, "CLAUDE_PLUGIN_ROOT": str(plugin_bin.parent)}).returncode == 0
    for row in map(json.loads, w.calls_file.read_text().splitlines()):
        argv = row["args"]
        assert argv[argv.index("--tools") + 1] == "Read,Write" and "--strict-mcp-config" in argv
        assert row["mem_vars"] == [] and str(plugin_bin) not in row["path"].split(os.pathsep)


def test_dry_run_out_inside_a_repository_is_refused(w):
    two_projects(w)
    repo = w.tmp / "repo"
    (repo / ".git").mkdir(parents=True)
    done = run_main(w, "--dry-run", "--out", str(repo / "plan.json"), mode="never")
    assert (
        done.returncode == EXIT_USAGE
        and "repository" in done.stderr
        and not (repo / "plan.json").exists()
    )
    assert calls(w) == 0


def test_dry_run_out_is_private_even_when_it_exists(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    out = w.tmp / "plan.json"
    out.write_text("old")
    out.chmod(0o644)
    assert run_main(w, "--dry-run", "--out", str(out)).returncode == 0
    assert_mode(out, PRIVATE_FILE_MODE)
    assert "plan" in json.loads(out.read_text())


def test_the_log_line_holds_a_fixed_reason_only(w):
    two_projects(w)
    assert run_main(w, mode="exit1").returncode == 1
    assert log_lines(w)[-1]["failed"] == "session error"
    (w.data / "projects.json").write_text("{not json /secret/path")
    assert run_main(w, mode="exit1").returncode == 1
    assert log_lines(w)[-1]["failed"] == "registry unreadable"
    assert "secret" not in (w.cdir / "log.jsonl").read_text()
    assert "registry" in (Path(status(w)["log"]) / "log.txt").read_text()


@pytest.mark.slow
def test_undecodable_mem_output_is_not_a_failure(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    noisy = fake_plugin(
        w,
        'if argv[:1] == ["promote"]:\n    sys.stdout.buffer.write(b"\\xff\\xfe bad")\n    sys.stdout.buffer.flush()',
    )
    assert run(w, corr=noisy).returncode == 0
    line = log_lines(w)[-1]
    assert (line["links"], line["failed_actions"], line["failed"]) == (2, 0, None)


# ---- second fix round: error text stays private, bounded retries, groups without a verdict -------------------------


def test_the_status_keeps_a_fixed_reason_and_the_detail_stays_in_the_run_log(w):
    two_projects(w)
    data = w.tmp / "quokka-data"
    (data / "projects.json").mkdir(parents=True)  # unreadable: the OSError names this path
    assert run_main(w, env={"MEM_DATA": str(data)}).returncode == 1
    cdir = data / "corroborate"
    failure = jobs.read_json(cdir / "status.json")["failure"]
    assert failure["reason"] == "registry unreadable"
    escaped_log = json.dumps(failure["log"])[
        1:-1
    ]  # the file holds the path JSON-escaped: backslashes doubled
    assert "quokka" not in (cdir / "status.json").read_text().replace(escaped_log, "")
    assert "quokka" not in (cdir / "log.jsonl").read_text()
    assert "quokka" in (Path(failure["log"]) / "log.txt").read_text()


def always_failing_promote(w):
    return fake_plugin(
        w, 'if argv[:1] == ["promote"]:\n    print("boom", file=sys.stderr)\n    sys.exit(2)'
    )


@pytest.mark.slow
def test_repeated_failures_give_up_until_a_lesson_changes(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    broken = always_failing_promote(w)
    assert run(w, corr=broken).returncode == 0 and calls(w) == CALLS_PER_PASS
    assert seen(w)["retry"]["count"] == 1 and "fingerprint" not in seen(w)
    assert run(w, corr=broken).returncode == 1 and calls(w) == CALLS_TWO_PASSES
    assert status(w)["failure"]["reason"] == "gave up after repeated failures"
    assert log_lines(w)[-1]["failed"] == "gave up after repeated failures"
    assert "fingerprint" in seen(w) and "retry" not in seen(w)
    assert run(w, mode="never", corr=broken).returncode == 0 and calls(w) == CALLS_TWO_PASSES
    assert log_lines(w)[-1]["skipped"] == "nothing new"
    lesson(w, w.pa, BRIEF, ("s1", "s3"))  # a new sighting changes the lesson
    assert run(w, corr=broken).returncode == 0 and calls(w) == CALLS_THREE_PASSES


@pytest.mark.slow
def test_a_clean_run_or_other_lessons_clear_the_retry(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    assert run(w, corr=always_failing_promote(w)).returncode == 0
    assert seen(w)["retry"]["count"] == 1
    assert run(w).returncode == 0
    assert "retry" not in seen(w) and "fingerprint" in seen(w)


def test_a_group_without_a_verdict_makes_the_run_incomplete(w):
    a, b = two_projects(w)
    lesson(
        w,
        w.pa,
        "Read the failing test output to the end before changing code, because the cause is often there.",
    )
    lesson(
        w,
        w.pb,
        "Read the whole failing test output before you change any code, since the cause is often there.",
        ("s2",),
    )
    model(
        w,
        [
            group(a, b),
            group(
                ident(w, "Read the failing"),
                ident(w, "Read the whole"),
                claim="Read the whole failing test output before changing code.",
            ),
        ],
        [verdict(1)],
    )
    assert run_main(w).returncode == 0
    assert "fingerprint" not in seen(w) and seen(w)["retry"]["count"] == 1
    first = calls(w)
    assert run_main(w).returncode == 0 and calls(w) == first + 2


def test_old_run_folders_are_pruned_when_a_run_skips(w):
    a, b = two_projects(w)
    model(w, [group(a, b)])
    assert run_main(w).returncode == 0
    runs = w.cdir / "runs"
    old = __import__("time").time() - 3600
    for i in range(capture_state.KEEP_RUNS + 5):
        d = runs / f"old-{i:02d}"
        d.mkdir()
        os.utime(d, (old - i * 60,) * 2)
    assert (
        run_main(w, mode="never").returncode == 0 and log_lines(w)[-1]["skipped"] == "nothing new"
    )
    assert len(runs_of(w)) == capture_state.KEEP_RUNS
