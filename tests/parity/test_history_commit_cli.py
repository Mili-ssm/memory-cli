"""Differential test of the native `mem history commit` against the Python launcher (Task 12e2 of the Rust port plan).

One machine (a project, a store that is a git repository, a data folder) is built once; each case resets a copy,
runs the command through `mem-py`, resets again and runs the Rust binary. Compared: exit code, stdout, stderr, every
file and folder of the machine, and the repository (the commits with their trees, the index, the working tree status
and the files `mem` keeps under `.git`). The native cases run a binary with no `mem-py` beside it, so a deferral
fails them; the deferral cases show that the binary changes neither the machine nor the repository and hands the call
over. The session hook's form (`--hook`, `--point`, `--detached`) is native, also as an abbreviated option or `--point=start`: the hook log and
the record of a failed commit are compared with the rest. Not native: `history push` and the other `history` words, a store `mem check` cannot judge, no git.

A store listed in the `push` file is synced after the commit (the last section): each case builds a bare remote beside the
store (`home/remote/.git`, which the snapshot skips, so `remote_log` compares what the push left there). A sync that
passes with the binary alone, also one that merges the upstream or recovers a stopped merge (`mem-merging`). The merge
driver the sync registers names the running binary where Python's names its interpreter, so `.git/config` is not
compared exactly while the driver value is masked down to its `history merge-file %O %A %B %P` tail (`sync_config`),
as are `.git/info/attributes` and `merge.mem-memory.name`. A stopped merge's marker is compared unmasked in meaning
(`merge_marker`: the old head and the merge commit of HEAD and the upstream). A sync that finds a merge or
rebase in progress is Python's and handed over before any effect.
"""

from __future__ import annotations

import os
import re
import shutil
import stat
import subprocess
import sys
import time
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    execute,
    init_project,
    pinned_env,
    remove_tree,
    reset,
    snapshot,
)
from support.paths import FIXTURE, PACKAGE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = [pytest.mark.slow, pytest.mark.skipif(shutil.which("git") is None, reason="needs git")]

LIT = "literature/computing/2017-vaswani-attention.md"
KNOW = "knowledge/computing/attention-replaces-recurrence.md"
MINUTE = re.compile(
    r"\d{4}-\d\d-\d\d \d\d:\d\d"
)  # the default message names the real minute, which no pin sets
ID = re.compile(r"^[0-9a-f]{7,}\n")  # the id of a commit carries the second it was made in
COMMIT_ID = re.compile(r"\b[0-9a-f]{40}\b")  # the same in the merge marker, which names two commits
IDENTITY = ["-c", "user.name=t", "-c", "user.email=t@t"]
COMMIT = ["history", "commit"]


def git(store: Path, *args: str, env: dict[str, str] | None = None, check: bool = True) -> str:
    done = subprocess.run(
        ["git", "-C", str(store), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=check,
        env=env,
    )
    return done.stdout if check else f"{done.returncode}:{done.stdout}"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    shutil.copytree(FIXTURE, store)
    shutil.copytree(PACKAGE / "templates", store / "templates")
    (store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    (store / ".gitignore").write_text(".curation-log\n.*.tmp\n", encoding="utf-8")
    git(store, "init", "-q", "-b", "main")
    # No background auto-maintenance after this or a case's commit: its transient `maintenance.lock` races the
    # per-case copy of the machine. `.git` is outside every snapshot, so both sides still see the same store.
    git(store, "config", "maintenance.auto", "false")
    git(store, "config", "gc.auto", "0")
    # The engine's own `core.autocrlf=false`: under Git for Windows' system `autocrlf` the first commit would store LF
    # blobs for CRLF files, which the engine then sees as changed whenever git rehashes them (racily).
    git(store, "config", "core.autocrlf", "false")
    git(store, "add", "-A")
    git(store, *IDENTITY, "commit", "-q", "-m", "first")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("history-commit-cli"))


def repository(machine: Machine, work: Path) -> dict[str, object]:
    """What a run left in the repository: commits and trees, the index, the status, `mem`'s files under `.git`."""
    store = work / "home" / "store"
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"HOME": str(work / "home"), "XDG_CONFIG_HOME": str(work / "home" / "config")}
    log = git(store, "log", "--format=%s|%T", env=env, check=False)
    folder = store / ".git"
    marks = sorted(
        p.name
        for p in (folder.iterdir() if folder.is_dir() else [])
        if p.name.startswith("mem-") or p.name == "index.lock"
    )
    return {
        "log": MINUTE.sub("<minute>", log),
        "index": git(store, "ls-files", "-s", env=env, check=False),
        "status": git(store, "status", "--porcelain", "-uall", env=env, check=False),
        "marks": {
            name: COMMIT_ID.sub("<commit>", (store / ".git" / name).read_text(encoding="utf-8"))
            for name in marks
            # a held lock cannot be read on Windows (the lock is mandatory there): its existence is compared instead
            if name not in {"mem-commit.lock", "mem-push.lock"}
        },
        "lock_exists": (folder / "mem-commit.lock").exists(),
        "push_lock_exists": (folder / "mem-push.lock").exists(),
    }


HOOK_LOG = "home/data/hooks/log.jsonl"  # in the snapshotted work folder, like the usage log (which is compared whole)
HOOK_MS = re.compile(
    rb'"(ms|t)": ("[^"]*"|\d+)'
)  # the hook log stamps each call with the real clock; the usage log is pinned by `MEM_TEST_NOW`


def masked(files: dict[str, object]) -> dict[str, object]:
    log = files.get(HOOK_LOG)
    if isinstance(log, bytes):
        files = {**files, HOOK_LOG: HOOK_MS.sub(rb'"\1": 0', log)}
    return files


# Lock descriptors a setup holds while a call runs. Released before the next reset: Windows cannot delete an open file.
HELD: list[int] = []


def release_held() -> None:
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    while HELD:
        locks.release(HELD.pop())


def outcome(command, machine, tmp_path, calls, setup):
    release_held()
    work = reset(machine, tmp_path / "m")
    if setup is not None:
        setup(work)
    before = (masked(snapshot(work)), repository(machine, work))
    results = [
        (code, ID.sub("<id>\n", out), err)
        for code, out, err in execute(command, machine, work, calls)
    ]
    return results, masked(snapshot(work)), repository(machine, work), before


def compare(lone, machine, tmp_path, calls, setup=None):
    py = outcome([str(LAUNCHER)], machine, tmp_path, calls, setup)
    rs = outcome(lone, machine, tmp_path, calls, setup)
    assert rs[0] == py[0]
    assert rs[1] == py[1]
    assert rs[2] == py[2]
    return py[0]


def write(path: Path, text: str | bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(text, bytes):
        path.write_bytes(text)
    else:
        path.write_text(text, encoding="utf-8", newline="\n")


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def edit(rel: str, old: str, new: str) -> Callable[[Path], None]:
    def apply(work: Path) -> None:
        path = store_of(work) / rel
        text = path.read_text(encoding="utf-8")
        assert old in text, (rel, old)
        path.write_text(text.replace(old, new), encoding="utf-8", newline="\n")

    return apply


def chain(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def apply(work: Path) -> None:
        for step in steps:
            step(work)

    return apply


def touch_note(work: Path) -> None:
    edit(KNOW, "## Claim\n", "## Claim\n\nAlso true.\n")(work)


def break_note(work: Path) -> None:
    write(store_of(work) / "knowledge/computing/broken.md", "no frontmatter here\n")


def run_one(lone, machine, tmp_path, args, setup=None, **options):
    [result] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return result


# --- what is committed ---------------------------------------------------------------------------------------------


def test_nothing_changed_is_nothing_to_commit(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, COMMIT) == (0, "nothing to commit\n", "")


def test_a_changed_note_is_committed_with_the_message_given(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [*COMMIT, "-m", 'it\'s "ü" ok'], touch_note)
    assert (code, err) == (0, "")
    assert out == "<id>\n"


def test_the_default_message_counts_the_files(lone, machine, tmp_path):
    setup = chain(touch_note, lambda w: write(store_of(w) / "knowledge/computing/.keep", ""))
    code, _, _ = run_one(lone, machine, tmp_path, COMMIT, setup)
    assert code == 0


def test_an_empty_message_is_the_default_one(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, [*COMMIT, "-m", ""], touch_note)
    assert code == 0


def test_a_store_given_with_root_and_a_relative_path(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["--root", "../store", *COMMIT, "-m", "x"], touch_note
    )
    assert code == 0


def test_a_store_with_a_clean_synthesis_is_judged_and_committed_natively(lone, machine, tmp_path):
    link = "[Attention](../knowledge/computing/attention-replaces-recurrence.md)"
    text = (
        "---\ntitle: One\ntopics: [computing]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n"
        f"## Summary\n\nShort.\n\n## Part A\n\nIt replaces recurrence. {link}\n\nSources: {link}\n"
    )
    setup = chain(
        touch_note, lambda w: write(store_of(w) / "syntheses" / "one.md", text.encode("utf-8"))
    )
    code, out, err = run_one(lone, machine, tmp_path, COMMIT, setup)
    assert (code, err) == (0, "")
    assert out == "<id>\n"


def test_a_deleted_note_is_committed(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], lambda w: (store_of(w) / LIT).unlink())


def test_a_note_that_fails_the_check_is_held_back_and_the_rest_committed(lone, machine, tmp_path):
    setup = chain(touch_note, break_note)
    code, _, err = run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], setup)
    assert (code, err) == (0, "held back: knowledge/computing/broken.md\n")


def test_only_held_notes_leave_nothing_to_commit(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], break_note)
    assert (code, out) == (0, "nothing to commit\n")
    assert "held back: " in err


def test_a_held_list_of_an_older_run_is_replaced(lone, machine, tmp_path):
    def older(work: Path) -> None:
        write(store_of(work) / ".git" / "mem-held-back", "old.md\nolder.md\n")

    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], chain(older, break_note))
    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], chain(older, touch_note))


def test_a_renamed_note_that_fails_the_check_is_held_with_its_old_path(lone, machine, tmp_path):
    def rename(work: Path) -> None:
        store = store_of(work)
        (store / KNOW).rename(store / "knowledge/computing/use-attention-for-text.md")

    code, _, err = run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], rename)
    assert code == 0
    assert "held back: knowledge/computing/use-attention-for-text.md" in err


def test_a_file_over_the_size_limit_is_never_staged(lone, machine, tmp_path):
    def big(work: Path) -> None:
        with (store_of(work) / "big.bin").open("wb") as handle:
            handle.truncate(5 * 1024 * 1024 + 1)

    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], chain(touch_note, big))


def test_ignored_files_and_a_unicode_name_go_through_git_as_python_does(lone, machine, tmp_path):
    def files(work: Path) -> None:
        store = store_of(work)
        write(store / ".curation-log", "{}\n")
        write(store / ".hidden.tmp", "x")
        write(store / "knowledge/computing/notes-ü.txt", "x")

    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], files)


def test_a_configured_identity_is_kept(lone, machine, tmp_path):
    def configured(work: Path) -> None:
        git(store_of(work), "config", "user.name", "Someone")
        git(store_of(work), "config", "user.email", "someone@example.org")
        touch_note(work)

    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], configured)


def test_a_signing_configuration_cannot_hang_the_commit(lone, machine, tmp_path):
    def signing(work: Path) -> None:
        git(store_of(work), "config", "commit.gpgsign", "true")
        git(store_of(work), "config", "gpg.program", "/nonexistent")
        touch_note(work)

    run_one(lone, machine, tmp_path, [*COMMIT, "-m", "x"], signing)


# --- failures and what is left behind -------------------------------------------------------------------------------


def test_a_stopped_merge_is_reported_and_logged(lone, machine, tmp_path):
    def stopped(work: Path) -> None:
        write(store_of(work) / ".git" / "MERGE_HEAD", "0" * 40 + "\n")

    code, out, err = run_one(lone, machine, tmp_path, COMMIT, chain(stopped, touch_note))
    assert (code, out) == (1, "nothing to commit\n")
    assert (
        err
        == "mem: history: a merge or rebase is in progress: finish or abort it, then run mem history commit\n"
    )


def test_a_stopped_merge_drops_the_record_of_an_older_failure(lone, machine, tmp_path):
    def stopped(work: Path) -> None:
        write(store_of(work) / ".git" / "MERGE_HEAD", "0" * 40 + "\n")
        write(store_of(work) / ".git" / "mem-commit-failed", "old failure")

    run_one(lone, machine, tmp_path, COMMIT, stopped)


def test_a_fresh_index_lock_is_a_git_failure(lone, machine, tmp_path):
    def locked(work: Path) -> None:
        write(store_of(work) / ".git" / "index.lock", "")
        touch_note(work)

    code, out, err = run_one(lone, machine, tmp_path, COMMIT, locked)
    assert (code, out) == (1, "nothing to commit\n")
    assert err.startswith("mem: history: git add failed: ")


def test_a_stale_index_lock_is_dropped(lone, machine, tmp_path):
    def stale(work: Path) -> None:
        lock = store_of(work) / ".git" / "index.lock"
        write(lock, "")
        old = time.time() - 700
        os.utime(lock, (old, old))
        touch_note(work)

    code, _, err = run_one(lone, machine, tmp_path, COMMIT, stale)
    assert (code, err) == (0, "")


def test_a_good_commit_drops_the_record_of_an_older_failure(lone, machine, tmp_path):
    def failed(work: Path) -> None:
        write(store_of(work) / ".git" / "mem-commit-failed", "old failure")
        touch_note(work)

    run_one(lone, machine, tmp_path, COMMIT, failed)


def test_a_broken_repository_is_a_git_failure(lone, machine, tmp_path):
    def broken(work: Path) -> None:
        write(store_of(work) / ".git" / "HEAD", "garbage\n")

    code, out, err = run_one(lone, machine, tmp_path, COMMIT, broken)
    assert (code, out) == (1, "nothing to commit\n")
    assert err.startswith("mem: history: git ")


def test_a_failed_commit_is_a_git_failure_with_its_last_line(lone, machine, tmp_path):
    def rejecting(work: Path) -> None:
        write(
            store_of(work) / ".git" / "refs" / "heads" / "main.lock", ""
        )  # the branch is being updated

    code, _, err = run_one(lone, machine, tmp_path, COMMIT, chain(rejecting, touch_note))
    assert code == 1
    assert err.startswith(
        "mem: history: git "
    )  # `-c`: the retry with the fallback identity named it


@pytest.mark.skipif(os.name == "nt", reason="the stand-in for git is a shell script")
def test_a_git_that_hangs_is_killed_after_ten_seconds_and_named_as_python_names_it(
    lone, machine, tmp_path
):
    def hanging(work: Path) -> None:
        shim = work / "home" / "shim" / "git"
        write(shim, "#!/bin/sh\nexec sleep 60\n")
        shim.chmod(0o755)
        touch_note(work)

    path = f"{machine.root}/home/shim:{os.environ['PATH']}"
    code, out, err = run_one(lone, machine, tmp_path, COMMIT, hanging, env={"PATH": path})
    assert (code, out) == (1, "nothing to commit\n")
    assert err.startswith("mem: history: git ls-files: Command '['")
    assert err.endswith("' timed out after 10 seconds\n")


# --- the session hook's form ---------------------------------------------------------------------------------------

HOOK = [*COMMIT, "--hook"]
DETACHED = [*HOOK, "--detached", "--point", "start"]


def hold_curation_lock() -> Callable[[Path], None]:
    """An automatic curation run holds the store's lock while the call runs (the setup runs after each reset)."""
    from memory_cli.core import auto_state, jobs  # ruff: ignore[import-outside-top-level] - only these cases need the engine
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    def hold(work: Path) -> None:
        folder = auto_state.auto_dir(work / "home" / "data", store_of(work))
        folder.mkdir(parents=True)
        fd = locks.open_lock(folder / jobs.LOCK_NAME, 0o600)
        HELD.append(fd)
        locks.try_lock(fd)  # raises when it cannot
        assert locks.is_held(folder / jobs.LOCK_NAME), "the curation lock is not held"

    return hold


@pytest.mark.parametrize("args", [COMMIT, HOOK], ids=["commit", "hook"])
def test_a_sandboxed_session_commits_as_python_does(args, lone, machine, tmp_path):
    """Python's sandbox lists no file for a push, so the commit goes ahead."""
    assert run_one(lone, machine, tmp_path, args, touch_note, env={"MEM_SANDBOX": "1"})[0] == 0


def test_the_hook_commits_silently_and_logs_the_call(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, HOOK, touch_note) == (0, "", "")


@pytest.mark.parametrize("point", ["start", "end"])
def test_the_hook_names_its_point_in_the_message_and_the_log(point, lone, machine, tmp_path):
    args = [*HOOK, "--point", point, "--detached"]
    assert run_one(lone, machine, tmp_path, args, touch_note) == (0, "", "")


@pytest.mark.parametrize(
    "args",
    [
        [*HOOK, "--point=start"],
        [*HOOK, "--detach"],
        [*COMMIT, "--ho", "--poi", "end", "--detac"],
        [*HOOK, "--hook"],
    ],
    ids=["point-equals-form", "detached-abbreviated", "all-abbreviated", "hook-twice"],
)
def test_the_hook_reads_an_abbreviated_repeated_or_equals_form_option(
    args, lone, machine, tmp_path
):
    assert run_one(lone, machine, tmp_path, args, touch_note) == (0, "", "")


def test_a_detached_hook_logs_a_started_and_a_done_record(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, DETACHED, touch_note) == (0, "", "")
    work = reset(machine, tmp_path / "log")
    touch_note(work)
    execute(lone, machine, work, [Call(DETACHED)])
    lines = (
        (work / "home" / "data" / "hooks" / "log.jsonl").read_text(encoding="utf-8").splitlines()
    )
    shapes = [HOOK_MS.sub(rb'"\1": 0', line.encode()).decode() for line in lines]
    assert shapes == [
        '{"t": 0, "hook": "session-start", "phase": "started"}',
        '{"t": 0, "hook": "session-start", "phase": "done", "ms": 0, "committed": true, "failed": false}',
    ]


def test_the_hook_log_ends_each_line_as_python_writes_it(lone, machine, tmp_path):
    """Python appends through `os.open` without `O_BINARY`: its C runtime ends a line with CRLF on Windows (the
    `tempfile` module sets `O_BINARY` for the same reason). The bytes of both sides are compared, so this runs, and
    must hold, on every OS."""
    logs = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "eol")
        touch_note(work)
        execute(command, machine, work, [Call(DETACHED)])
        logs.append((work / HOOK_LOG).read_bytes())
    python, rust = (HOOK_MS.sub(rb'"\1": 0', log) for log in logs)
    assert rust == python
    end = b"\r\n" if os.name == "nt" else b"\n"
    assert python.count(b"\n") == python.count(end) == 2
    assert python.endswith(end)


def test_the_hook_takes_a_message_and_has_nothing_to_commit_in_silence(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, [*HOOK, "-m", "x"], touch_note)
    assert run_one(lone, machine, tmp_path, DETACHED) == (0, "", "")


def test_the_hook_holds_back_a_failing_note_without_a_word(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, HOOK, chain(touch_note, break_note)) == (0, "", "")


def test_a_failed_hook_commit_is_kept_for_the_next_session_start(lone, machine, tmp_path):
    def locked(work: Path) -> None:
        write(store_of(work) / ".git" / "index.lock", "")
        touch_note(work)

    assert run_one(lone, machine, tmp_path, DETACHED, locked) == (0, "", "")
    work = reset(machine, tmp_path / "record")
    locked(work)
    execute(lone, machine, work, [Call(DETACHED)])
    record = (store_of(work) / ".git" / "mem-commit-failed").read_text(encoding="utf-8")
    assert record.startswith("git add failed: ")


def test_a_stopped_merge_is_not_remembered_as_a_failure(lone, machine, tmp_path):
    def stopped(work: Path) -> None:
        write(store_of(work) / ".git" / "MERGE_HEAD", "0" * 40 + "\n")
        write(store_of(work) / ".git" / "mem-commit-failed", "old failure")
        touch_note(work)

    assert run_one(lone, machine, tmp_path, DETACHED, stopped) == (0, "", "")


def test_a_good_hook_commit_drops_the_record_of_an_older_failure(lone, machine, tmp_path):
    def failed(work: Path) -> None:
        write(store_of(work) / ".git" / "mem-commit-failed", "old failure")
        touch_note(work)

    run_one(lone, machine, tmp_path, HOOK, failed)


@pytest.mark.parametrize("value", ["", "1", "2", " 2", "+2", "02", "0_2", "2\t"])
def test_the_hook_runs_natively_under_a_protocol_python_serves(value, lone, machine, tmp_path):
    """The plugin sets `MEM_REQUIRE_PROTOCOL` on every launch: the hook form honors it as `int()` reads it."""
    env = {"MEM_REQUIRE_PROTOCOL": value}
    assert run_one(lone, machine, tmp_path, DETACHED, touch_note, env=env) == (0, "", "")


def test_the_commit_without_the_hook_runs_natively_under_an_accepted_protocol(
    lone, machine, tmp_path
):
    env = {"MEM_REQUIRE_PROTOCOL": "1"}
    code, out, err = run_one(lone, machine, tmp_path, COMMIT, touch_note, env=env)
    assert (code, out, err) == (0, "<id>\n", "")


def test_a_bad_clock_pin_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    env = {"MEM_TODAY": "not-a-day"}
    code, out, _ = run_one(lone, machine, tmp_path, COMMIT, touch_note, env=env)
    assert (code, out) == (2, "")


def test_the_hook_leaves_the_commit_to_a_running_curation(lone, machine, tmp_path):
    try:
        setup = chain(touch_note, hold_curation_lock())
        assert run_one(lone, machine, tmp_path, DETACHED, setup) == (0, "", "")
        assert run_one(lone, machine, tmp_path, HOOK, setup) == (0, "", "")
    finally:
        release_held()


# --- what Python answers --------------------------------------------------------------------------------------------


def defers(rig, args, *, setup=None, oracle=True, **options):
    """Python answers: the binary leaves the machine and the repository as they were and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = (snapshot(work), repository(machine, work))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert (masked(snapshot(work)), repository(machine, work)) == before, (
        "the binary changed things before it deferred"
    )
    assert "mem-py" in err
    assert code != 0


def list_for_push(work: Path) -> None:
    write(work / "home" / "config" / "agent-memory" / "push", f"{store_of(work)}\n")


def other_for_push(work: Path) -> None:
    write(work / "home" / "config" / "agent-memory" / "push", "/somewhere/else\n")


def no_marker(work: Path) -> None:
    (store_of(work) / "mem-store.yaml").unlink()


def gitfile(work: Path) -> None:
    store = store_of(work)
    elsewhere = (
        work / "home" / "gitdirs" / ".git"
    )  # a folder named `.git` stays out of the snapshot
    elsewhere.parent.mkdir()
    shutil.move(store / ".git", elsewhere)
    write(store / ".git", f"gitdir: {elsewhere}\n")


def no_repository(work: Path) -> None:
    remove_tree(store_of(work) / ".git")


def odd_name(work: Path) -> None:
    write(store_of(work).joinpath(os.fsdecode(b"knowledge/odd-\xff.txt")), "x")


def lock_link(work: Path) -> None:
    (store_of(work) / ".git" / "mem-commit.lock").symlink_to(work / "home" / "elsewhere")


def unjudged(work: Path) -> None:
    (store_of(work) / "syntheses").mkdir()
    write(store_of(work) / "syntheses" / "x.md", "---\nbroken: [\n---\n")


DEFERRED = {
    "hook-point-unknown": ([*COMMIT, "--hook", "--point", "middle"], {}, touch_note),
    "message-long": ([*COMMIT, "--message", "x"], {}, touch_note),
    "message-dash": ([*COMMIT, "-m", "-x"], {}, touch_note),
    "message-missing": ([*COMMIT, "-m"], {}, touch_note),
    "listing-count-missing": (["history", "-n"], {}, None),
    "listing-count-not-a-number": (["history", "-n", "x"], {}, None),
    "listing-flag-after-commit": ([*COMMIT, "-n", "2"], {}, touch_note),
    "listing-without-git": (["history"], {"PATH": "/nonexistent"}, None),
    "unknown-flag": ([*COMMIT, "--bogus"], {}, touch_note),
    "help": ([*COMMIT, "--help"], {}, None),
    "no-git-on-path": (COMMIT, {"PATH": "/nonexistent"}, touch_note),
    # the lock fails and names a path under the store, which pathlib prints as `../store`
    "lock-failure-under-a-store-path-pathlib-rewrites": (
        ["--root", "./../store", *COMMIT],
        {},
        chain(gitfile, touch_note),
    ),
}
# Windows hands over only a lock known to fail (history_commit.rs `decide`)
if sys.platform != "win32":
    DEFERRED["store-path-pathlib-rewrites"] = (["--root", "./../store", *COMMIT], {}, touch_note)
if sys.platform.startswith("linux"):  # other file systems refuse a name that is not UTF-8
    DEFERRED["name-that-is-not-text"] = (COMMIT, {}, odd_name)


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_effect(
    case, lone, beside, machine, tmp_path
):
    args, env, setup = DEFERRED[case]
    # Python itself fails there, in words of its own: a traceback for a name that is not text, git missing
    oracle = case not in {"no-git-on-path", "name-that-is-not-text", "listing-without-git"}
    defers((lone, beside, machine, tmp_path), args, setup=setup, oracle=oracle, env=env)


# --- the stores Python refuses or commits through in its own words ---------------------------------------------------


def test_a_store_that_is_not_a_repository_is_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, COMMIT, no_repository)
    assert (code, out) == (2, "") and "is not a git repository" in err


def test_the_session_hook_is_silent_for_a_store_that_is_not_a_repository(lone, machine, tmp_path):
    assert run_one(lone, machine, tmp_path, [*COMMIT, "--hook"], no_repository) == (0, "", "")


def test_a_store_folder_that_does_not_exist_is_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", *COMMIT])
    assert (code, out) == (2, "") and err.startswith("mem: the store folder does not exist: ")


def test_the_session_hook_is_silent_for_a_store_folder_that_does_not_exist(lone, machine, tmp_path):
    args = ["--root", "NOWHERE", *COMMIT, "--hook"]
    assert run_one(lone, machine, tmp_path, args) == (0, "", "")


def test_a_broken_synthesis_is_judged_by_check_and_held_back_as_python_does(
    lone, machine, tmp_path
):
    code, out, _ = run_one(lone, machine, tmp_path, COMMIT, chain(unjudged, touch_note))
    assert code == 0 and out == "<id>\n"


def test_a_store_without_its_marker_is_committed(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, COMMIT, chain(no_marker, touch_note))
    assert (code, out) == (0, "<id>\n")


def test_a_store_that_is_a_repository_through_a_git_file_fails_at_the_lock(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, COMMIT, chain(gitfile, touch_note))
    assert code == 1 and err.startswith("mem: history: lock: ")


@pytest.mark.skipif(sys.platform == "win32", reason="a link needs a privilege there")
def test_a_commit_lock_that_is_a_link_fails_at_the_lock(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, COMMIT, chain(lock_link, touch_note))
    assert code == 1 and err.startswith("mem: history: lock: ")


# --- the options argparse reads and the listing --------------------------------------------------------------------

GLUED_AND_IGNORED = [
    ["-mtext"],
    ["-m=text"],
    ["-m-x"],
    ["-mfoo bar"],
    ["--point", "start"],
    ["--detached"],
    ["-m", "x", "--point", "end", "--detached"],
]


@pytest.mark.parametrize("words", GLUED_AND_IGNORED, ids=repr)
def test_an_option_argparse_reads_is_read_the_same(words, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [*COMMIT, *words], touch_note)
    assert (code, out) == (0, "<id>\n")


def test_a_listing_flag_before_commit_is_read_and_ignored(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["history", "-n", "2", "commit"], touch_note)
    assert code == 0


DATED = {
    "GIT_AUTHOR_DATE": "2026-03-04T05:06:07+0000",
    "GIT_COMMITTER_DATE": "2026-03-04T05:06:07+0000",
}


def fixed_commits(*subjects: str) -> Callable[[Path], None]:
    """Setup: one empty commit per subject, with fixed dates so both runs make the same ids."""

    def apply(work: Path) -> None:
        env = {**os.environ, **DATED}
        for subject in subjects:
            git(store_of(work), *IDENTITY, "commit", "-q", "--allow-empty", "-m", subject, env=env)

    return apply


SUBJECTS = ("second", "ünï 100% {x}", "three\u2028parts", "a" * 200, "fifth")
LISTINGS = {
    "default": [],
    "two": ["-n", "2"],
    "plus-sign": ["-n", "+1"],
    "zero": ["-n", "0"],
    "negative": ["-n", "-5"],
    "leading-zeros": ["-n", "007"],
    "more-than-there-are": ["-n", "99"],
}


@pytest.mark.parametrize("case", list(LISTINGS))
def test_the_listing_prints_the_last_commits_as_python_does(case, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["history", *LISTINGS[case]], fixed_commits(*SUBJECTS)
    )
    assert (code, err) == (0, "")
    if case == "more-than-there-are":
        assert out.splitlines()[-1].endswith(" first")


def test_the_listing_is_read_only(lone, machine, tmp_path):
    """`compare` asserts the store's snapshot and git state equal Python's, which only reads."""
    run_one(lone, machine, tmp_path, ["history"], chain(touch_note, fixed_commits("x")))


def test_a_store_that_is_a_repository_through_a_git_file_is_listed(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["history"], gitfile)
    assert code == 0


def test_a_listing_of_a_repository_without_commits_fails_in_the_words_of_git(
    lone, machine, tmp_path
):
    def empty(work: Path) -> None:
        no_repository(work)
        git(store_of(work), "init", "-q", "-b", "main")

    code, out, err = run_one(lone, machine, tmp_path, ["history"], empty)
    assert (code, out) == (1, "") and err.startswith("mem: history: git log failed")


def test_a_listing_of_a_store_that_is_not_a_repository_is_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["history"], no_repository)
    assert (code, out) == (2, "") and "is not a git repository" in err


def test_a_listing_of_a_store_that_does_not_exist_is_refused(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", "history"])
    assert code == 2 and err.startswith("mem: the store folder does not exist: ")


def test_a_listing_of_a_store_that_is_a_file_is_refused_as_not_existing(lone, machine, tmp_path):
    def file_store(work: Path) -> None:
        write(work / "home" / "afile", "x")

    # the platform's separator: a `/` path on Windows is one Python prints with backslashes, which the port hands over
    up = os.path.join("..", "afile")
    code, _, err = run_one(lone, machine, tmp_path, ["--root", up, "history"], file_store)
    assert code == 2 and err.startswith("mem: the store folder does not exist: ")


# --- a store listed for push: the sync after the commit ------------------------------


def remote_of(work: Path) -> Path:
    return work / "home" / "remote" / ".git"


def work_git(work: Path, *args: str, cwd: Path | None = None) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"HOME": str(work / "home"), "XDG_CONFIG_HOME": str(work / "home" / "config")}
    done = subprocess.run(
        ["git", *IDENTITY, *args],
        cwd=cwd or store_of(work),
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
        env=env,
    )
    return done.stdout


def upstream(work: Path) -> None:
    """The store is listed, has a bare remote it is level with, and an identity (a merge commit needs one)."""
    list_for_push(work)
    remote = remote_of(work)
    remote.parent.mkdir(parents=True)
    work_git(work, "init", "-q", "--bare", "-b", "main", str(remote))
    work_git(work, "remote", "add", "origin", str(remote))
    work_git(work, "push", "-q", "-u", "origin", "main")
    work_git(work, "config", "user.name", "t")
    work_git(work, "config", "user.email", "t@t")


def ahead(work: Path) -> None:
    upstream(work)
    touch_note(work)


def point_at_nothing(work: Path) -> None:
    work_git(work, "remote", "set-url", "origin", str(work / "home" / "nowhere"))


def reject_pushes(work: Path) -> None:
    hook = remote_of(work) / "hooks" / "pre-receive"
    write(hook, "#!/bin/sh\nexit 1\n")
    hook.chmod(hook.stat().st_mode | stat.S_IEXEC)


def elsewhere(rel: str, text: str | Callable[[str], str]) -> Callable[[Path], None]:
    """Another clone pushes a commit that writes `rel` (`text`, or a function of what the file holds): this store
    lacks it, so the sync merges."""

    def push(work: Path) -> None:
        other = work / "home" / "other"
        if not other.exists():
            work_git(work, "clone", "-q", str(remote_of(work)), str(other), cwd=work)
        write(
            other / rel, text((other / rel).read_text(encoding="utf-8")) if callable(text) else text
        )
        work_git(work, "add", "-A", cwd=other)
        work_git(work, "commit", "-q", "-m", "elsewhere", cwd=other)
        work_git(work, "push", "-q", "origin", "main", cwd=other)

    return push


remote_moved_on = elsewhere("elsewhere.txt", "x\n")


def hold_push_lock(work: Path) -> None:
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    fd = locks.open_lock(store_of(work) / ".git" / "mem-push.lock", 0o644)
    HELD.append(fd)
    locks.try_lock(fd)


def pending(work: Path) -> None:
    write(store_of(work) / ".git" / "mem-push-pending", "")


def remote_log(work: Path) -> str:
    remote = remote_of(work)
    if not remote.is_dir():
        return ""
    done = subprocess.run(
        ["git", "--git-dir", str(remote), "log", "--format=%s|%T", "main"],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    return MINUTE.sub("<minute>", done.stdout)


def git_value(work: Path, *args: str) -> str | None:
    try:
        return work_git(work, *args).strip()
    except subprocess.CalledProcessError:
        return None


def sync_config(work: Path) -> dict[str, str | None]:
    """What a sync registers: the attributes and the driver name exactly, the driver down to the call it names (it
    holds the running binary's path, the interpreter's for Python: owner decision 2026-12-13)."""
    attributes = store_of(work) / ".git" / "info" / "attributes"
    driver = git_value(work, "config", "--get", "merge.mem-memory.driver")
    tail = None if driver is None else driver[driver.find("history merge-file") :]
    return {
        "attributes": attributes.read_text(encoding="utf-8") if attributes.is_file() else None,
        "name": git_value(work, "config", "--get", "merge.mem-memory.name"),
        "driver": tail,
    }


def merge_marker(work: Path) -> str | None:
    """The `mem-merging` marker unmasked: `<old head> <new commit>` must be HEAD and the merge of HEAD and the upstream."""
    path = store_of(work) / ".git" / "mem-merging"
    if not path.is_file():
        return None
    text = path.read_text(encoding="utf-8")
    old, _, new = text.strip().partition(" ")
    head = git_value(work, "rev-parse", "HEAD")
    upstream = git_value(work, "rev-parse", "@{u}")
    parents = git_value(work, "rev-list", "--parents", "-n", "1", new)
    if old == head and parents == f"{new} {head} {upstream}":
        return "<head> <merge of head and upstream>"
    return text


def sync_outcome(command, machine, tmp_path, calls, setup):
    results, files, repo, _ = outcome(command, machine, tmp_path, calls, setup)
    work = tmp_path / "m"
    return results, files, repo, remote_log(work), sync_config(work), merge_marker(work)


def sync_compare(lone, machine, tmp_path, calls, setup=None):
    python = sync_outcome([str(LAUNCHER)], machine, tmp_path, calls, setup)
    rust = sync_outcome(lone, machine, tmp_path, calls, setup)
    assert rust == python
    return python


def run_sync(lone, machine, tmp_path, args, setup, **options):
    """The call's (code, stdout, stderr) and the remote's log, equal through `mem-py` and the lone binary."""
    results, _, _, remote, _, _ = sync_compare(
        lone, machine, tmp_path, [Call(args, **options)], setup
    )
    return results[0], remote


def commits(log: str) -> int:
    return len(log.splitlines())


def driver_names(work: Path) -> bool:
    """The store registers the merge driver: the key exists and names a `history merge-file` call."""
    driver = work_git(work, "config", "--get", "merge.mem-memory.driver")
    return "history merge-file %O %A %B %P" in driver


def merge_head(work: Path) -> None:
    write(store_of(work) / ".git" / "MERGE_HEAD", "0" * 40 + "\n")


# --- what is pushed -------------------------------------------------------------------------------------------------


def test_a_commit_ahead_of_its_upstream_is_pushed(lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, COMMIT, ahead)
    assert result == (0, "<id>\n", "mem: history: pushed\n")
    assert commits(remote) == 2


@pytest.mark.parametrize("args", [HOOK, DETACHED], ids=["hook", "detached"])
def test_the_hook_pushes_in_silence(args, lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, args, ahead)
    assert result == (0, "", "")
    assert commits(remote) == 2


def test_commits_left_by_an_earlier_failure_are_pushed_with_nothing_new(lone, machine, tmp_path):
    def left(work: Path) -> None:
        ahead(work)
        work_git(work, "add", "-A")
        work_git(work, "commit", "-q", "-m", "left behind")
        pending(work)

    result, remote = run_sync(lone, machine, tmp_path, COMMIT, left)
    assert result == (0, "nothing to commit\n", "mem: history: pushed\n")
    assert commits(remote) == 2


def test_a_store_level_with_its_upstream_clears_the_pending_marker(lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, COMMIT, chain(upstream, pending))
    assert result == (0, "nothing to commit\n", "")
    assert commits(remote) == 1


@pytest.mark.parametrize("args", [COMMIT, HOOK], ids=["commit", "hook"])
def test_a_store_without_an_upstream_says_so_and_keeps_the_marker(args, lone, machine, tmp_path):
    result, _ = run_sync(lone, machine, tmp_path, args, chain(list_for_push, touch_note))
    assert result[:2] == (0, "<id>\n" if args == COMMIT else "")
    assert result[2] == ("mem: history: push no-upstream\n" if args == COMMIT else "")


def test_a_remote_that_cannot_be_reached_is_one_word(lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, COMMIT, chain(ahead, point_at_nothing))
    assert result[0] == 0
    assert result[2].startswith("mem: history: push ")
    assert "pushed" not in result[2]
    assert result[2] == "mem: history: push network\n"
    assert commits(remote) == 1


@pytest.mark.skipif(os.name == "nt", reason="a shell hook")
def test_a_push_the_remote_refuses_is_one_word_and_not_a_failed_commit(lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, COMMIT, chain(ahead, reject_pushes))
    assert result[0] == 0
    assert result[2].startswith("mem: history: push ")
    assert commits(remote) == 1


def test_a_push_lock_another_sync_holds_skips_the_sync(lone, machine, tmp_path):
    try:
        result, remote = run_sync(lone, machine, tmp_path, COMMIT, chain(ahead, hold_push_lock))
    finally:
        release_held()
    assert result == (0, "<id>\n", "")
    assert commits(remote) == 1


def test_a_store_not_in_the_push_file_is_not_synced(lone, machine, tmp_path):
    def unlisted(work: Path) -> None:
        ahead(work)
        other_for_push(work)

    result, remote = run_sync(lone, machine, tmp_path, COMMIT, unlisted)
    assert result == (0, "<id>\n", "")
    assert commits(remote) == 1


def test_a_sandboxed_session_is_not_synced(lone, machine, tmp_path):
    result, remote = run_sync(lone, machine, tmp_path, COMMIT, ahead, env={"MEM_SANDBOX": "1"})
    assert result == (0, "<id>\n", "")
    assert commits(remote) == 1


# --- what is merged ---------------------------------------------------------------------------------------------------

MEMORY = "memories/retries.md"
LESSON = "---\nkind: lesson\nclaim: Retries need keys.\nobserved: {observed}\nstatus: active\n---\n{body}"


def lesson(observed: int = 1, body: str = "Body.\n") -> str:
    return LESSON.format(observed=observed, body=body)


def with_memory(work: Path) -> None:
    """A memory file both sides start from: committed, so the first push carries it."""
    write(store_of(work) / MEMORY, lesson())
    work_git(work, "add", "-A")
    work_git(work, "commit", "-q", "-m", "a memory")


def merged(lone, machine, tmp_path, args, setup, **options):
    """The call's result, the remote's log and the work folder the binary left."""
    result, remote = run_sync(lone, machine, tmp_path, args, setup, **options)
    return result, remote, tmp_path / "m"


def test_an_upstream_ahead_of_a_commit_is_merged_and_the_merge_pushed(lone, machine, tmp_path):
    result, remote, work = merged(
        lone, machine, tmp_path, COMMIT, chain(upstream, remote_moved_on, touch_note)
    )
    assert result == (0, "<id>\n", "mem: history: pushed\n")
    assert commits(remote) == 4  # the first commit, the other clone's, this one and the merge
    assert driver_names(work)
    assert not (store_of(work) / ".git" / "mem-diverged").exists()
    assert not (store_of(work) / ".git" / "mem-merging").exists()


def test_an_upstream_ahead_of_a_store_with_nothing_new_is_taken_in(lone, machine, tmp_path):
    result, remote, work = merged(lone, machine, tmp_path, COMMIT, chain(upstream, remote_moved_on))
    assert result == (0, "nothing to commit\n", "")
    assert commits(remote) == 2
    assert (store_of(work) / "elsewhere.txt").is_file()


@pytest.mark.parametrize("args", [HOOK, DETACHED], ids=["hook", "detached"])
def test_the_hook_merges_in_silence(args, lone, machine, tmp_path):
    result, remote, _ = merged(
        lone, machine, tmp_path, args, chain(upstream, remote_moved_on, touch_note)
    )
    assert result == (0, "", "")
    assert commits(remote) == 4


def test_a_sync_registers_the_merge_driver_when_the_store_has_none(lone, machine, tmp_path):
    result, remote, work = merged(lone, machine, tmp_path, COMMIT, ahead)
    assert result == (0, "<id>\n", "mem: history: pushed\n")
    assert commits(remote) == 2
    assert driver_names(work)


def test_an_upstream_that_cannot_be_merged_is_diverged(lone, machine, tmp_path):
    setup = chain(
        upstream,
        elsewhere(KNOW, lambda old: old.replace("## Claim\n", "## Claim\n\nFrom elsewhere.\n")),
        touch_note,
    )
    result, remote, work = merged(lone, machine, tmp_path, COMMIT, setup)
    assert result == (0, "<id>\n", "mem: history: push diverged\n")
    assert commits(remote) == 2
    assert (store_of(work) / ".git" / "mem-diverged").exists()
    assert (store_of(work) / ".git" / "mem-push-pending").exists()


def test_two_edits_of_one_memory_file_are_merged_by_the_memory_driver(lone, machine, tmp_path):
    setup = chain(
        with_memory,
        upstream,
        elsewhere(MEMORY, lesson(observed=2)),
        edit(
            MEMORY, "observed: 1", "observed: 3"
        ),  # the same line on both sides: git alone conflicts
    )
    result, remote, work = merged(lone, machine, tmp_path, COMMIT, setup)
    assert result == (0, "<id>\n", "mem: history: pushed\n")
    assert commits(remote) == 5
    assert (store_of(work) / MEMORY).read_text(encoding="utf-8").startswith("---\n")
    assert lone[0] in work_git(
        work, "config", "--get", "merge.mem-memory.driver"
    )  # the merge ran through the binary
    assert not (store_of(work) / ".git" / "mem-diverged").exists()


def broken_in_the_way(work: Path) -> None:
    """A note that fails `mem check` stays out of the commit, and the upstream writes the same path."""
    elsewhere("knowledge/computing/broken.md", "other text\n")(work)
    break_note(work)


def test_a_held_back_file_in_the_way_of_the_merge_is_busy_and_named(lone, machine, tmp_path):
    result, remote, work = merged(
        lone, machine, tmp_path, COMMIT, chain(upstream, broken_in_the_way, touch_note)
    )
    assert result[0] == 0
    assert (
        "mem: history: push busy\nmem: history: held back: knowledge/computing/broken.md\n"
        in result[2]
    )
    assert commits(remote) == 2
    assert (store_of(work) / ".git" / "mem-push-pending").exists()
    assert not (store_of(work) / ".git" / "mem-merging").exists()


def test_the_hook_logs_a_busy_merge_and_the_files_held_back(lone, machine, tmp_path):
    result, _, _ = merged(
        lone, machine, tmp_path, HOOK, chain(upstream, broken_in_the_way, touch_note)
    )
    assert result == (0, "", "")


def hold_write_lock(work: Path) -> None:
    from memory_cli.core.platform import locks  # ruff: ignore[import-outside-top-level]

    folder = work / "home" / "data"
    folder.mkdir(parents=True, exist_ok=True)
    fd = locks.open_lock(folder / "memory-write.lock")
    HELD.append(fd)
    locks.try_lock(fd)


@pytest.mark.skipif(os.name == "nt", reason="a held lock file cannot be read there")
def test_a_memory_write_lock_that_stays_busy_stops_the_merge_and_leaves_its_marker(
    lone, machine, tmp_path
):
    try:
        result, remote, work = merged(
            lone,
            machine,
            tmp_path,
            COMMIT,
            chain(upstream, remote_moved_on, touch_note, hold_write_lock),
        )
    finally:
        release_held()
    assert result[2].endswith("mem: history: push timeout\n")
    assert (
        commits(remote) == 2
    )  # the first commit and the other clone's; the local commit was never pushed
    assert merge_marker(work) == "<head> <merge of head and upstream>"


# --- a stopped merge ----------------------------------------------------------------------------------------------------


def stopped_merge(work: Path) -> None:
    """The marker a merge cut between `read-tree` and `update-ref` leaves: HEAD and the upstream's commit."""
    work_git(work, "fetch", "-q", "origin")
    old = work_git(work, "rev-parse", "HEAD").strip()
    new = work_git(work, "rev-parse", "@{u}").strip()
    write(store_of(work) / ".git" / "mem-merging", f"{old} {new}\n")


def test_a_stopped_merge_is_finished_by_the_next_commit(lone, machine, tmp_path):
    result, _, work = merged(
        lone, machine, tmp_path, COMMIT, chain(upstream, remote_moved_on, stopped_merge)
    )
    assert result == (0, "nothing to commit\n", "")
    assert not (store_of(work) / ".git" / "mem-merging").exists()
    assert (store_of(work) / "elsewhere.txt").is_file()


def test_a_stopped_merge_the_files_do_not_allow_is_rolled_back_and_the_commit_goes_on(
    lone, machine, tmp_path
):
    setup = chain(upstream, broken_in_the_way, stopped_merge, touch_note)
    result, _, work = merged(lone, machine, tmp_path, COMMIT, setup)
    assert result[0] == 0
    assert not (store_of(work) / ".git" / "mem-merging").exists()


@pytest.mark.parametrize("marker", ["garbage\n", "", "a b c\n"], ids=["one-word", "empty", "three"])
def test_a_marker_that_cannot_be_read_is_dropped(marker, lone, machine, tmp_path):
    def unreadable(work: Path) -> None:
        write(store_of(work) / ".git" / "mem-merging", marker)

    for args in (COMMIT, HOOK):
        run_one(lone, machine, tmp_path, args, chain(unreadable, touch_note))


def test_a_marker_of_another_head_is_dropped(lone, machine, tmp_path):
    def elsewhere_head(work: Path) -> None:
        write(store_of(work) / ".git" / "mem-merging", f"{'1' * 40} {'2' * 40}\n")

    run_one(lone, machine, tmp_path, COMMIT, chain(elsewhere_head, touch_note))


# --- what Python answers ---------------------------------------------------------------------------------------------


def test_a_sync_that_finds_a_merge_in_progress_is_left_to_python_before_any_effect(
    lone, beside, machine, tmp_path
):
    defers((lone, beside, machine, tmp_path), COMMIT, setup=chain(ahead, merge_head))
