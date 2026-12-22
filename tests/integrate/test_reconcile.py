"""A run that dies around its apply: the intent file, the pending journal and the curation log decide what the next
run does, so a committed group is never applied twice and a pending journal is never ignored."""

from __future__ import annotations

import json
import subprocess
import sys
from typing import TYPE_CHECKING

import pytest
from integrate_world import (  # ruff: ignore[unused-import]  (a fixture)
    LOGS,
    process_world,
    snapshot,
    store_with_part,
    world,
)
from memory_cli.core import mem_child
from memory_cli.entry import integrate as entry
from memory_cli.integrate import state as run_state
from support.modes import assert_mode_value, mode_of
from support.paths import ENGINE

pytestmark = pytest.mark.slow

if TYPE_CHECKING:
    from integrate_world import World


class Died(BaseException):
    pass


def _is_apply(args: tuple) -> bool:
    return args[:2] == ("synthesis", "integrate") and args[2] not in {"--candidates", "--recover"}


def _die_before_apply(monkeypatch) -> None:
    real = entry.mem_child.mem

    def wrapper(store, env, *args, **kw):
        if _is_apply(args):
            raise Died
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", wrapper)


def _die_after_apply(monkeypatch) -> None:
    real = entry.mem_child.mem

    def wrapper(store, env, *args, **kw):
        found = real(store, env, *args, **kw)
        if _is_apply(args):
            raise Died
        return found

    monkeypatch.setattr(mem_child, "mem", wrapper)


def _first_run_dies(world: World, monkeypatch, die) -> None:
    row = world.row("n-new")
    world.answers(row, row)
    with monkeypatch.context() as scoped:
        die(scoped)
        with pytest.raises(Died):
            world.run()


def _intent_file(world: World):
    return world.folder / run_state.INTENT_FILE


def test_exit_before_apply_offers_the_notes_again(world, monkeypatch):
    before = snapshot(world.store.root, LOGS)
    _first_run_dies(world, monkeypatch, _die_before_apply)
    intent = json.loads(_intent_file(world).read_text(encoding="utf-8"))
    assert intent["synthesis"] == "alpha" and len(intent["group"]) == 32
    assert {n["handle"] for n in intent["notes"]} == {
        "n-new",
        "n-dup",
    }  # every candidate, not only row notes
    assert run_state.read_done(world.folder) == {}
    world.answers("none")
    code, out = world.run()
    assert code == 0 and "failed" not in out
    assert not _intent_file(world).exists()
    assert "reconciled group" in world.mem_log and "not committed" in world.mem_log
    assert snapshot(world.store.root, LOGS) == before
    place = json.loads(world.work_file("place.json").read_text(encoding="utf-8"))
    assert "n-new" in {n["note"] for n in place["notes"]}


def test_exit_after_commit_records_the_group_and_marks_done(world, monkeypatch):
    _first_run_dies(world, monkeypatch, _die_after_apply)
    attached = world.attached("n-new")
    assert attached and _intent_file(world).exists()
    group = json.loads(_intent_file(world).read_text(encoding="utf-8"))["group"]
    after_first = snapshot(world.store.root, LOGS)
    count = len(world.sessions)
    world.answers("none")
    code, _ = world.run()
    assert code == 0
    record = world.record()
    assert [(g.group_id, g.handles) for g in record.groups] == [(group, ["s:alpha"])]
    assert {"n-new", "n-dup"} <= set(run_state.read_done(world.folder))  # the declined note too
    assert not _intent_file(world).exists()
    assert f"reconciled group {group}: committed" in world.mem_log
    assert snapshot(world.store.root, LOGS) == after_first
    assert (
        world.sessions[count:] == []
    )  # every candidate is done: the declined note is not offered again


def test_pending_journal_is_recovered_before_candidates(world, monkeypatch):
    before = snapshot(world.store.root, LOGS)
    row = world.row("n-new")
    world.answers(row, row)
    real_replace = entry.mem_child.mem

    def crashing(store, env, *args, **kw):
        if _is_apply(args):
            script = (
                "import os, sys\nfrom memory_cli import mem\nfrom memory_cli.core import safe_io\n"
                "original = safe_io.replace_file\n"
                "def crash(path, *a, **k):\n"
                "    result = original(path, *a, **k)\n"
                "    if str(path).endswith('.md'):\n"
                "        os._exit(77)\n"
                "    return result\n"
                "safe_io.replace_file = crash\n"
                "mem.main(sys.argv[1:])\n"
            )
            found = subprocess.run(
                [sys.executable, "-c", script, "--root", str(store), *args],
                env={**env, "MEM_STORE": str(store)},
                capture_output=True, text=True, check=False, cwd=ENGINE,
            )  # fmt: skip
            assert found.returncode == 77
            raise Died
        return real_replace(store, env, *args, **kw)

    with monkeypatch.context() as scoped:
        scoped.setattr(mem_child, "mem", crashing)
        with pytest.raises(Died):
            world.run()
    assert (world.store.root / ".integrate-recovery" / "journal.json").exists()
    world.answers("none")
    code, out = world.run()
    assert code == 0 and "failed" not in out
    assert not (world.store.root / ".integrate-recovery" / "journal.json").exists()
    assert snapshot(world.store.root, LOGS) == before
    assert not world.attached("n-new") and not _intent_file(world).exists()
    place = json.loads(world.work_file("place.json").read_text(encoding="utf-8"))
    assert "n-new" in {n["note"] for n in place["notes"]}


def test_failed_recovery_is_a_failure_and_asks_for_no_candidates(world, monkeypatch):
    _first_run_dies(world, monkeypatch, _die_before_apply)
    journal = world.store.root / ".integrate-recovery"
    journal.mkdir(exist_ok=True)
    (journal / "journal.json").write_text("{}", encoding="utf-8")
    seen: list[tuple] = []
    real = entry.mem_child.mem
    count = len(world.sessions)

    def wrapper(store, env, *args, **kw):
        seen.append(args)
        if args[:3] == ("synthesis", "integrate", "--recover"):
            return subprocess.CompletedProcess(args, 2, "", "cannot recover")
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", wrapper)
    world.answers("none")
    code, out = world.run()
    assert code == 0 and "failed: " in out and "recover" in out
    assert ("synthesis", "integrate", "--candidates") not in seen
    assert _intent_file(world).exists()
    assert len(world.sessions) == count


def test_malformed_intent_is_a_visible_failure_and_kept(process_world):
    process_world.folder.mkdir(parents=True, exist_ok=True)
    _intent_file(process_world).write_text("not json", encoding="utf-8")
    process_world.answers("none")
    code, out = process_world.run()
    assert code == 0 and "failed: " in out and "intent" in out
    assert _intent_file(process_world).read_text(encoding="utf-8") == "not json"
    assert process_world.sessions == []


def test_intent_is_written_private_and_removed_after_a_normal_apply(world, monkeypatch):
    real = entry.mem_child.mem
    seen: dict = {}

    def wrapper(store, env, *args, **kw):
        if _is_apply(args):
            seen["mode"] = mode_of(_intent_file(world))
            seen["argv"] = args
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", wrapper)
    row = world.row("n-new")
    world.answers(row, row)
    world.run()
    assert_mode_value(seen["mode"], 0o600)
    assert "--group" in seen["argv"] and "--expect-notes" in seen["argv"]
    assert world.attached("n-new") and not _intent_file(world).exists()
    assert "n-new" in run_state.read_done(world.folder)


def _failing_apply(world: World, monkeypatch, *, recover_ok: bool) -> list[tuple]:
    """Every apply exits 1 after leaving a pending journal; `--recover` exits 0 (journal removed) or 2."""
    seen: list[tuple] = []
    real = entry.mem_child.mem
    journal = world.store.root / ".integrate-recovery"

    def wrapper(store, env, *args, **kw):
        seen.append(args)
        if _is_apply(args):
            journal.mkdir(exist_ok=True)
            (journal / "journal.json").write_text("{}", encoding="utf-8")
            return subprocess.CompletedProcess(args, 1, "", "apply broke")
        if args[:3] == ("synthesis", "integrate", "--recover"):
            if not recover_ok:
                return subprocess.CompletedProcess(args, 2, "", "cannot recover")
            (journal / "journal.json").unlink()
            return subprocess.CompletedProcess(args, 0, "", "")
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", wrapper)
    return seen


def test_failed_apply_with_failed_recovery_halts_the_run(world, monkeypatch):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    seen = _failing_apply(world, monkeypatch, recover_ok=False)
    row = world.row("n-new")
    world.answers(row, row, "none")
    code, out = world.run()
    assert code == 0 and "apply broke" in out and "recover failed" in out
    assert len(world.sessions) == 2  # alpha's place and check only: no session for beta
    assert _intent_file(world).exists() and run_state.read_done(world.folder) == {}
    assert sum(_is_apply(a) for a in seen) == 1


def test_failed_apply_with_clean_recovery_settles_the_intent_and_goes_on(world, monkeypatch):
    world.store.add_beta()
    world.store.new_note("n-beta", "Beta takes another claim.")
    world.store.set_line("n-beta", "topics", ["algorithms"])
    _failing_apply(world, monkeypatch, recover_ok=True)
    row = world.row("n-new")
    world.answers(row, row, "none")
    world.run()
    assert not _intent_file(world).exists()
    assert len(world.sessions) == 3
    assert run_state.read_done(world.folder).keys() == {"n-beta"}


def test_write_intent_never_overwrites_an_intent(tmp_path):
    intent = run_state.Intent("g1", "alpha", [{"handle": "n", "digest": "d"}], "r")
    run_state.write_intent(tmp_path, intent)
    with pytest.raises(run_state.IntentError):
        run_state.write_intent(tmp_path, run_state.Intent("g2", "alpha", [], "r"))
    assert run_state.read_intent(tmp_path) == intent


def test_pending_journal_without_intent_is_recovered_before_candidates(world, monkeypatch):
    journal = world.store.root / ".integrate-recovery"
    journal.mkdir(exist_ok=True)
    (journal / "journal.json").write_text("{}", encoding="utf-8")
    seen: list[tuple] = []
    real = entry.mem_child.mem

    def wrapper(store, env, *args, **kw):
        seen.append(args[:3])
        if args[:3] == ("synthesis", "integrate", "--recover"):
            return subprocess.CompletedProcess(args, 0, "", "")
        return real(store, env, *args, **kw)

    monkeypatch.setattr(mem_child, "mem", wrapper)
    world.answers("none")
    world.run()
    recover = ("synthesis", "integrate", "--recover")
    candidates = ("synthesis", "integrate", "--candidates")
    assert recover in seen and seen.index(recover) < seen.index(candidates)
