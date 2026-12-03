import datetime
import json
import os
import subprocess
import time
from pathlib import Path

import pytest
from memory_cli.commands import hooks
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import sync as history_sync
from memory_cli.memories import records
from memory_cli.notes import due
from memory_cli.session import notices as session_notices
from support.push import list_store

TODAY = datetime.date(2026, 11, 23)
HELD = "History: 1 changed file held back from the last commit: run mem check."
REREAD = "Re-read due: 1 note is past its review date: mem review."


def web_note(store: Path, name: str, added: datetime.date) -> None:
    src = store / "literature" / "computing" / "2017-vaswani-attention.md"
    text = src.read_text(encoding="utf-8").replace("added: 2026-11-07", f"added: {added}")
    text = text.replace("kind: paper", "kind: web")
    (store / "literature" / "computing" / name).write_text(text, encoding="utf-8")


def index(store: Path, today=TODAY) -> str:
    return hooks.session_index(store, None, None, today)


def hold(store: Path, *paths: str) -> None:
    (store / ".git").mkdir(exist_ok=True)
    (store / ".git" / "mem-held-back").write_text("\n".join(paths) + "\n", encoding="utf-8")


def test_index_reports_held_back(hub_root):
    hold(hub_root, "knowledge/a.md")
    assert HELD in index(hub_root).splitlines()
    hold(hub_root, "knowledge/a.md", "knowledge/b.md")
    assert "History: 2 changed files held back from the last commit: run mem check." in index(
        hub_root
    )


def test_index_reports_a_failed_hook_commit_until_a_commit_succeeds(hub_root):
    (hub_root / ".git").mkdir(exist_ok=True)
    history_commit.record_commit_result(hub_root, "git commit failed: disk full")
    line = (
        "History: the last automatic commit failed (git commit failed: disk full): "
        "run mem history commit to see more."
    )
    assert line in index(hub_root).splitlines()
    history_commit.record_commit_result(hub_root, None)
    assert line not in index(hub_root).splitlines()


UNPUSHED = (
    "History: the store is not in step with its remote since the last attempt: "
    "run mem history commit, it prints the cause."
)
DIVERGED = (
    "History: this store and its remote changed the same file in ways mem cannot merge: "
    "merge by hand in the store folder (git merge), then run mem history commit."
)


def mark_unpushed(store: Path, age: float) -> None:
    (store / ".git").mkdir(exist_ok=True)
    marker = store / ".git" / history_sync.PENDING_NAME
    marker.write_text("", encoding="utf-8")
    then = time.time() - age
    os.utime(marker, (then, then))


@pytest.mark.parametrize(
    ("listed", "age", "shown"),
    [(True, 120, True), (True, 30, False), (False, 120, False)],
    ids=["listed and old", "listed and recent", "not listed"],
)
def test_index_reports_unpushed_commits_only_for_a_listed_store(hub_root, listed, age, shown):
    if listed:
        list_store(os.environ, str(hub_root.resolve()))
    mark_unpushed(hub_root, age)
    assert (UNPUSHED in index(hub_root).splitlines()) is shown


@pytest.mark.parametrize("listed", [True, False], ids=["listed", "not listed"])
def test_index_reports_a_diverged_store_instead_of_the_pending_line(hub_root, listed):
    if listed:
        list_store(os.environ, str(hub_root.resolve()))
    mark_unpushed(hub_root, 120)
    (hub_root / ".git" / history_sync.DIVERGED_NAME).write_text("", encoding="utf-8")
    lines = index(hub_root).splitlines()
    assert [line for line in lines if line.startswith("History:")] == ([DIVERGED] if listed else [])


STOPPED = (
    "History: a merge or rebase is stopped in the store: finish or abort it there (git status), "
    "then run mem history commit."
)


@pytest.mark.parametrize(
    "marker", ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-merge", "rebase-apply"]
)
@pytest.mark.parametrize("listed", [True, False], ids=["listed", "not listed"])
def test_index_reports_a_stopped_merge_instead_of_the_sync_lines(
    hub_root, listed, marker, monkeypatch
):
    if listed:
        list_store(os.environ, str(hub_root.resolve()))
    mark_unpushed(hub_root, 120)
    (hub_root / ".git" / history_sync.DIVERGED_NAME).write_text("", encoding="utf-8")
    (hub_root / ".git" / marker).write_text("", encoding="utf-8")

    def no_process(*_args, **_kwargs):
        raise AssertionError("a process started")

    monkeypatch.setattr(subprocess, "run", no_process)
    monkeypatch.setattr(subprocess, "Popen", no_process)
    lines = session_notices.store_due_lines(hub_root, TODAY, None)
    assert [line for line in lines if line.startswith("History:")] == [STOPPED]


def test_a_failing_diverged_check_keeps_the_pending_line(hub_root, monkeypatch):
    list_store(os.environ, str(hub_root.resolve()))
    mark_unpushed(hub_root, 120)

    def boom(_store):
        raise OSError("unreadable")

    monkeypatch.setattr(history_sync, "diverged", boom)
    lines = session_notices.store_due_lines(hub_root, TODAY, None)
    assert lines == [UNPUSHED]


def test_a_busy_sync_leaves_the_pending_line(hub_root):
    list_store(os.environ, str(hub_root.resolve()))
    (hub_root / ".git").mkdir(exist_ok=True)
    history_sync._mark_pending(hub_root)  # what a sync that found the store busy leaves behind
    marker = hub_root / ".git" / history_sync.PENDING_NAME
    then = time.time() - 120
    os.utime(marker, (then, then))
    assert session_notices.store_due_lines(hub_root, TODAY, None) == [UNPUSHED]


@pytest.mark.parametrize("diverged", [True, False], ids=["diverged", "pending"])
def test_sync_lines_start_no_process(hub_root, monkeypatch, diverged):
    list_store(os.environ, str(hub_root.resolve()))
    hold(hub_root, "knowledge/a.md")
    mark_unpushed(hub_root, 120)
    if diverged:
        (hub_root / ".git" / history_sync.DIVERGED_NAME).write_text("", encoding="utf-8")

    def no_process(*_args, **_kwargs):
        raise AssertionError("a process started")

    monkeypatch.setattr(subprocess, "run", no_process)
    monkeypatch.setattr(subprocess, "Popen", no_process)
    lines = session_notices.store_due_lines(hub_root, TODAY, None)
    assert lines[:2] == [HELD, DIVERGED if diverged else UNPUSHED]


def test_index_reports_nothing_unpushed_without_a_marker(hub_root):
    list_store(os.environ, str(hub_root.resolve()))
    assert UNPUSHED not in index(hub_root).splitlines()


def test_index_reports_due_rereads(hub_root):
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    assert REREAD in index(hub_root).splitlines()
    web_note(hub_root, "2026-older-page.md", TODAY - datetime.timedelta(days=300))
    next_day = TODAY + datetime.timedelta(days=1)  # today's count is cached
    assert "Re-read due: 2 notes are past their review date: mem review." in index(
        hub_root, next_day
    )


def test_index_silent_when_nothing_due(hub_root):
    web_note(hub_root, "2026-fresh-page.md", TODAY - datetime.timedelta(days=10))
    text = index(hub_root)
    assert "History:" not in text and "Re-read due:" not in text


def test_index_without_git_has_no_history_line(hub_root):
    assert not (hub_root / ".git").exists()
    assert "History:" not in index(hub_root)


def test_index_with_both_lines_stays_in_the_budget(hub_root, tmp_path):
    hold(hub_root, "knowledge/a.md")
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    project = tmp_path / "proj" / ".memory"
    for i in range(60):  # enough rows that the limit trims them
        records.write_memory(
            project,
            "project",
            kind="lesson",
            claim=f"Project memory {i} " + "word " * 25,
            body="",
            today=TODAY,
        )
    text = hooks.session_index(hub_root, project, None, TODAY, limit=50)
    assert "  m:" in text and "more: mem search" in text
    assert HELD in text and REREAD in text
    assert len(text) <= hooks._INDEX_LIMIT


def test_due_counts_are_cached_per_day_and_store(hub_root, tmp_path):
    cache = tmp_path / "state"
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    assert session_notices.cached_due_counts(hub_root, TODAY, cache) == (0, 1)
    web_note(hub_root, "2026-older-page.md", TODAY - datetime.timedelta(days=300))
    assert session_notices.cached_due_counts(hub_root, TODAY, cache) == (
        0,
        1,
    )  # same day: the stored count
    tomorrow = TODAY + datetime.timedelta(days=1)
    assert session_notices.cached_due_counts(hub_root, tomorrow, cache) == (
        0,
        2,
    )  # the date changed
    assert session_notices.cached_due_counts(
        hub_root, TODAY + datetime.timedelta(days=1), None
    ) == (0, 2)


def test_due_counts_agree_with_the_line_lists(hub_root):
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    assert due.due_counts(hub_root, TODAY) == (
        len(due.due_retests(hub_root, TODAY)),
        len(due.due_rereads(hub_root, TODAY)),
    )


def test_a_broken_cache_is_recomputed(hub_root, tmp_path):
    cache = tmp_path / "state"
    cache.mkdir()
    (cache / session_notices.DUE_CACHE_NAME).write_text("not json", encoding="utf-8")
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    assert session_notices.cached_due_counts(hub_root, TODAY, cache) == (0, 1)


def test_cache_misses_for_another_store_and_keeps_only_today(hub_root, tmp_path):
    cache = tmp_path / "state"
    other = tmp_path / "other"
    other.mkdir()
    web_note(hub_root, "2026-old-page.md", TODAY - datetime.timedelta(days=200))
    assert session_notices.cached_due_counts(hub_root, TODAY, cache) == (0, 1)
    assert session_notices.cached_due_counts(other, TODAY, cache) == (
        0,
        0,
    )  # not the first store's count
    tomorrow = TODAY + datetime.timedelta(days=1)
    session_notices.cached_due_counts(other, tomorrow, cache)
    stored = json.loads((cache / session_notices.DUE_CACHE_NAME).read_text(encoding="utf-8"))
    assert list(stored) == [str(other.resolve())]
    assert [p.name for p in cache.iterdir()] == [
        session_notices.DUE_CACHE_NAME
    ]  # no temp files left
