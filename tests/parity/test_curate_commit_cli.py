"""Differential test of the commit that ends the native `mem curate --done` (the rust-port's curate commit step).

A store that is a git repository is committed after the pass (`_curate_commit_pass`): the message counts the files,
a failure or a push word goes to stderr (the exit stays 0), and the `.curation-log` entries older than 30 days are
blanked once the commit went well and no automatic run holds the store. Machines, repository comparison and push
fixtures are those of `test_history_commit_cli.py`, whose commit this one shares. Native cases run the lone binary
(no `mem-py` beside it), so a deferral fails them; the deferral cases show that nothing was written before the hand
over: no git, a name that is
not text.
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import sys
from typing import TYPE_CHECKING

import pytest
from parity.curate_world import record
from parity.history_commit_world import (
    HELD,
    ahead,
    break_note,
    build,
    chain,
    compare,
    hold_curation_lock,
    merge_head,
    odd_name,
    release_held,
    store_of,
    sync_compare,
    touch_note,
    unjudged,
    write,
)
from parity.write_cli_world import Call, execute, reset

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = [pytest.mark.slow, pytest.mark.skipif(shutil.which("git") is None, reason="needs git")]

DONE = ["curate", "--done"]
OLD = "2020-01-02T03:04:05Z"
NEW = "2099-01-02T03:04:05Z"
LOGS = (
    ".curation-log",
    "syntheses/.curation-log",
    "memories/.curation-log",
    "projects/p/.curation-log",
)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("curate-commit-cli"))


def entry(when: str) -> str:
    return json.dumps({"t": when, "op": "x"}) + "\n"


def logs(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for name in LOGS:
            write(store_of(work) / name, text)

    return setup


def global_memory(work: Path) -> None:
    write(store_of(work) / "memories" / "a.md", record("Use the cache for the nightly export job"))


def run_one(lone, machine, tmp_path, setup=None, **options):
    [result] = compare(lone, machine, tmp_path, [Call(DONE, **options)], setup)
    return result


@pytest.mark.parametrize(
    "setup",
    [
        None,
        touch_note,
        chain(touch_note, global_memory),
        global_memory,
        chain(touch_note, break_note),
        break_note,
        chain(touch_note, unjudged),
    ],
    ids=[
        "clean",
        "note",
        "note-and-pass",
        "pass",
        "held-back",
        "only-held-back",
        "broken-synthesis",
    ],
)
def test_the_pass_ends_with_the_commit_python_makes(setup, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, setup)
    assert (code, err) == (0, "")


def test_a_pass_over_the_global_scope_alone_commits_the_store(lone, machine, tmp_path):
    [result] = compare(lone, machine, tmp_path, [Call([*DONE, "--global"])], global_memory)
    assert result[0] == 0


def test_a_failed_commit_is_worded_and_leaves_the_exit_and_the_logs(lone, machine, tmp_path):
    def locked(work: Path) -> None:
        write(store_of(work) / ".git" / "index.lock", "")
        write(store_of(work) / ".git" / "mem-commit-failed", "old")
        touch_note(work)
        logs(entry(OLD))(work)

    code, _, err = run_one(lone, machine, tmp_path, locked)
    assert code == 0
    assert err.startswith("mem: history: git add failed: ")


def test_a_stopped_merge_is_worded_and_the_logs_are_not_trimmed(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, chain(merge_head, logs(entry(OLD))))
    assert code == 0
    assert err.startswith("mem: history: a merge or rebase is in progress")


# --- the logs the commit lets go --------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "text",
    [
        entry(OLD) + entry(NEW),
        entry(NEW),
        "\n" + entry(OLD) + "\n\n",
        "not json\n" + entry(OLD) + "[1]\n{}\n" + json.dumps({"t": 5}) + "\n",
        entry("2020-13-01T00:00:00Z")
        + entry("2020-02-30T00:00:00Z")
        + entry("2020-01-01T24:00:00Z"),
        entry("0000-01-01T00:00:00Z") + entry("2020-01-01T00:00:60Z") + entry("yesterday"),
        entry(OLD).rstrip("\n"),
        '{"t": NaN}\n' + entry(OLD),
        entry("2020-1-1T0:0:0Z") + entry(NEW),
    ],
    ids=[
        "old-and-new",
        "new",
        "blank-lines",
        "not-entries",
        "impossible-times",
        "refused-times",
        "no-eol",
        "line-with-nan",
        "time-read-leniently",
    ],
)
def test_the_entries_older_than_thirty_days_are_blanked_in_every_log(text, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, logs(text))


@pytest.mark.parametrize(
    "text",
    [
        entry(OLD).replace("\n", "\r\n") + entry(NEW).replace("\n", "\r\n"),
        entry(OLD).replace("\n", "\r") + entry(NEW).replace("\n", "\r"),
        entry(OLD) + entry(NEW).replace("\n", "\r\n"),
    ],
    ids=["crlf", "lone-cr", "mixed"],
)
def test_a_log_with_carriage_returns_is_trimmed_as_python_reads_it(text, lone, machine, tmp_path):
    def raw(work: Path) -> None:
        for name in LOGS:
            write(store_of(work) / name, text.encode())

    run_one(lone, machine, tmp_path, raw)


@pytest.mark.parametrize("text", [entry(OLD), entry(OLD).replace("\n", "\r\n")], ids=["lf", "crlf"])
def test_the_logs_stay_while_an_automatic_run_holds_the_store(text, lone, machine, tmp_path):
    def raw(work: Path) -> None:
        for name in LOGS:
            write(store_of(work) / name, text.encode())

    try:
        run_one(lone, machine, tmp_path, chain(hold_curation_lock(), raw))
    finally:
        release_held()


def test_a_busy_commit_lock_leaves_the_logs(lone, machine, tmp_path):
    """Python waits 10 s for the lock a held `mem-commit.lock` keeps, then trims nothing; the commit fails too."""

    def held(work: Path) -> None:
        from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level] - only this case needs it

        fd = locks.open_lock(store_of(work) / ".git" / "mem-commit.lock", 0o644)
        HELD.append(fd)
        locks.try_lock(fd)
        logs(entry(OLD))(work)

    try:
        run_one(lone, machine, tmp_path, held)
    finally:
        release_held()


def _writable_then(func: Callable[[str], object], path: str, _error: BaseException) -> None:
    """git leaves its objects read-only, which Windows will not delete: clear the flag and retry."""
    os.chmod(path, stat.S_IWRITE)
    func(path)


def test_a_store_without_a_repository_is_not_committed_or_trimmed(lone, machine, tmp_path):
    def bare(work: Path) -> None:
        shutil.rmtree(store_of(work) / ".git", onexc=_writable_then)
        logs(entry(OLD))(work)

    run_one(lone, machine, tmp_path, bare)


# --- a store listed for push --------------------------------------------------------------------------------------------


def test_a_commit_ahead_of_its_upstream_is_pushed(lone, machine, tmp_path):
    results, _, _, remote, *_ = sync_compare(lone, machine, tmp_path, [Call(DONE)], ahead)
    assert not results[0][2]  # a curation pass does not say that it pushed
    assert len(remote.splitlines()) == 2


# --- what Python answers --------------------------------------------------------------------------------------------------

DEFERRED = {
    # `Path` too: on Windows `os.environ` names the variable so and both reach the child
    "no-git-on-path": ({"PATH": "/nonexistent", "Path": "/nonexistent"}, touch_note),
}
if sys.platform.startswith("linux"):  # other file systems refuse a name that is not UTF-8
    DEFERRED["name-that-is-not-text"] = ({}, odd_name)


@pytest.mark.parametrize("case", list(DEFERRED))
def test_a_machine_python_fails_on_still_records_the_pass(case, lone, machine, tmp_path):
    # Python itself fails where git is missing or a name is not text: only the binary is checked
    env, setup = DEFERRED[case]
    work = reset(machine, tmp_path / "lone")
    chain(global_memory, setup)(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(DONE, env=env)])
    assert code == 0 and "recorded " in out and "mem-py" not in err, (code, out, err)
    if case == "no-git-on-path":
        assert "git" in err, err
