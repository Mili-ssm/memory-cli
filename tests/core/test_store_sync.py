"""A listed store fetches and merges its upstream before it pushes: two clones of one local bare remote, no network."""

import json
import os
import subprocess
import time
from pathlib import Path
from types import SimpleNamespace

import pytest
from memory_cli import mem
from memory_cli.commands import common
from memory_cli.core import write_lock
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import git_run, merge_apply
from memory_cli.core.store_history import sync as history_sync
from support.push import REAL_RUN, add_remote, clone, git, head, list_store
from support.store import put

REAL_SYNC_BUDGET = history_sync.SYNC_BUDGET  # read at import, before any test patches it


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch, tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (tmp_path / "gitconfig").write_text("", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(tmp_path / "gitconfig"))
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", os.devnull)
    if os.name == "nt":
        # a loaded Windows runner can take over 10 s for one `git init` or `commit`, over the 8-15 s a fetch, push
        # or merge-tree may take, and over the 25 s budget for a whole sync; the budget tests run on the fake
        # `Clock`, which restores the real budget (and need these own timeouts above the 5-13 s they compute)
        monkeypatch.setattr(git_run, "TIMEOUT", 60)
        monkeypatch.setattr(history_sync, "SYNC_BUDGET", 120)
        for step in ("PUSH_TIMEOUT", "FETCH_TIMEOUT", "MERGE_TIMEOUT"):
            monkeypatch.setattr(history_sync, step, 4 * getattr(history_sync, step))


@pytest.fixture
def pair(tmp_path):
    """Clones A and B of one bare remote that holds `memories/lesson.md` (claim `Same claim`, observed 1)."""
    a = tmp_path / "a"
    a.mkdir()
    put(a / "memories", "lesson", "Same claim", observed=1)
    history_commit.init(a)
    git(a, "branch", "-M", "main")
    remote = add_remote(a, tmp_path / "remote.git")
    git(remote, "symbolic-ref", "HEAD", "refs/heads/main")
    b = clone(remote, tmp_path / "b")
    list_store(os.environ, str(a.resolve()), str(b.resolve()))
    return a, b, remote


def commit(store: Path, message: str = "change") -> None:
    git(store, "add", "-A")
    git(store, "commit", "-qm", message)


def observe(store: Path, day: str, claim: str = "Same claim", observed: int = 2) -> None:
    put(store / "memories", "lesson", claim, observed=observed, extra=f"last_observed: '{day}'\n")
    commit(store)


def files(repo: Path, rev: str = "HEAD") -> set[str]:
    return set(git(repo, "ls-tree", "-r", "--name-only", rev).split())


def text(store: Path, name: str = "lesson") -> str:
    return (store / "memories" / f"{name}.md").read_text(encoding="utf-8")


def pending(store: Path) -> bool:
    return (store / ".git" / history_sync.PENDING_NAME).exists()


def test_different_memories_on_each_clone_reach_both(pair):
    a, b, remote = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    assert history_sync.sync(b) == history_sync.PUSHED
    both = {".gitignore", "memories/from-a.md", "memories/from-b.md", "memories/lesson.md"}
    assert files(remote) == both and files(b) == both
    assert history_sync.sync(a) is None
    assert both <= files(a) and (a / "memories" / "from-b.md").exists()
    assert head(a) == head(remote)


def test_the_same_memory_observed_on_both_is_merged_by_the_driver(pair):
    a, b, remote = pair
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12")
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "observed: 3" in text(b)
    assert "observed: 3" in git(remote, "show", "HEAD:memories/lesson.md")
    assert history_sync.sync(a) is None
    assert "observed: 3" in text(a)


def test_the_same_project_memory_observed_on_both_adds_up(pair):
    a, b, remote = pair

    def seen(store: Path, day: str, observed: int) -> None:
        put(
            store / "projects" / "x",
            "lesson",
            "Same claim",
            observed=observed,
            extra=f"last_observed: '{day}'\n",
        )
        commit(store)

    seen(a, "2026-11-10", 1)
    assert history_sync.sync(a) == history_sync.PUSHED
    assert history_sync.sync(b) is None  # B takes the file
    seen(a, "2026-11-11", 2)
    assert history_sync.sync(a) == history_sync.PUSHED
    seen(b, "2026-11-12", 2)
    assert history_sync.sync(b) == history_sync.PUSHED
    assert not history_sync.diverged(b)
    path = "projects/x/lesson.md"
    assert "observed: 3" in (b / path).read_text(encoding="utf-8")
    assert "observed: 3" in git(remote, "show", f"HEAD:{path}")
    assert history_sync.sync(a) is None
    assert "observed: 3" in (a / path).read_text(encoding="utf-8")


def test_a_note_added_on_each_clone_to_a_body_less_memory_is_merged(pair):
    a, b, _ = pair
    for store, day, note in ((a, "2026-11-11", "Note A.\n"), (b, "2026-11-12", "Note B.\n")):
        put(
            store / "memories", "lesson", "Same claim", observed=2, body=note,
            extra=f"last_observed: '{day}'\n",
        )  # fmt: skip
        commit(store)
    assert history_sync.sync(a) == history_sync.PUSHED
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "observed: 3" in text(b) and text(b).endswith("---\nNote B.\nNote A.\n")  # ours first
    assert history_sync.sync(a) is None
    assert text(a) == text(b)


def test_a_claim_changed_on_both_sides_is_diverged_and_nothing_is_applied(pair):
    a, b, remote = pair
    observe(a, "2026-11-11", "Claim of A")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    before = head(b)
    assert history_sync.sync(b) == "diverged"
    assert head(b) == before
    assert not git(b, "status", "--porcelain") and not git(b, "diff", "--cached")
    assert "Claim of B" in text(b) and history_sync.diverged(b)
    assert head(remote) != before  # B's commit stays local
    observe(a, "2026-11-13", "Claim of B")  # the remote is fixed to agree with B
    assert history_sync.sync(a) == history_sync.PUSHED
    assert history_sync.sync(b) == history_sync.PUSHED
    assert not history_sync.diverged(b)


def test_a_store_brought_in_step_by_hand_loses_the_diverged_marker(pair):
    a, b, remote = pair
    observe(a, "2026-11-11", "Claim of A")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    assert history_sync.sync(b) == "diverged" and history_sync.diverged(b)
    git(b, "fetch", "-q", "origin")
    git(b, "merge", "-q", "-s", "ours", "-m", "by hand", "origin/main")  # the owner resolves it
    assert history_sync.sync(b) == history_sync.PUSHED
    assert not history_sync.diverged(b)
    assert head(remote) == head(b)


def test_a_memory_deleted_on_one_side_and_observed_on_the_other_is_diverged(pair):
    a, b, _ = pair
    git(a, "rm", "-q", "memories/lesson.md")
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12")
    assert history_sync.sync(b) == "diverged"
    assert (b / "memories" / "lesson.md").exists()


def test_near_identical_memories_are_never_paired_by_similarity(pair):
    a, b, _ = pair
    git(a, "rm", "-q", "memories/lesson.md")
    put(a / "memories", "lesson-new", "Same claim", observed=1)  # the same text under another name
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12")
    assert history_sync.sync(b) == "diverged"
    assert not (b / "memories" / "lesson-new.md").exists()
    assert "observed: 2" in text(b)


def test_local_changes_in_the_way_are_busy_and_untouched(pair, monkeypatch):
    monkeypatch.setenv("LANG", "es_ES.UTF-8")
    a, b, _ = pair
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # not committed
    mine = text(b)
    before = head(b)
    assert history_sync.sync(b) == "busy"
    assert text(b) == mine and head(b) == before
    assert not git(b, "diff", "--cached")  # the index is untouched too
    assert pending(b) and not (b / ".git" / merge_apply.MERGING_NAME).exists()


def test_a_merge_the_owner_stopped_is_left_alone(pair):
    a, b, remote = pair
    observe(a, "2026-11-11", "Claim of A")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    git(b, "fetch", "-q", "origin")
    REAL_RUN(["git", "-C", str(b), "merge", "-q", "origin/main"], capture_output=True, check=False)
    assert (b / ".git" / "MERGE_HEAD").exists()
    before = text(b)
    remote_head = head(remote)
    assert history_sync.sync(b) == "other"
    assert (b / ".git" / "MERGE_HEAD").exists() and text(b) == before
    assert head(remote) == remote_head


@pytest.mark.parametrize("sandbox", [False, True])
def test_a_store_that_is_not_listed_or_is_sandboxed_never_fetches(pair, monkeypatch, sandbox):
    a, b, _ = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    tracking = git(b, "rev-parse", "origin/main")
    if sandbox:
        monkeypatch.setenv("MEM_SANDBOX", "1")
    else:
        list_store(os.environ, str(a.resolve()))
    assert history_sync.sync(b) is None
    assert git(b, "rev-parse", "origin/main") == tracking


def test_a_failed_fetch_of_a_store_only_behind_leaves_the_marker_until_a_sync_is_in_step(pair):
    a, b, remote = pair
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    git(b, "remote", "set-url", "origin", str(remote) + "-gone")
    assert history_sync.sync(b) not in {None, history_sync.PUSHED}
    assert pending(b)
    git(b, "remote", "set-url", "origin", str(remote))
    assert history_sync.sync(b) is None
    assert not pending(b) and "observed: 2" in text(b)


def test_a_branch_only_behind_is_fast_forwarded_without_a_merge_commit(pair):
    a, b, remote = pair
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    assert history_sync.sync(b) is None
    assert head(b) == head(remote) == head(a)
    assert git(b, "rev-list", "--merges", "--count", "HEAD").strip() == "0"
    assert "observed: 2" in text(b)


def test_the_merge_commit_has_both_parents(pair):
    a, b, _ = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    assert history_sync.sync(b) == history_sync.PUSHED
    parents = git(b, "rev-list", "--parents", "-n", "1", "HEAD").split()[1:]
    assert len(parents) == 2
    assert git(b, "log", "-1", "--format=%s").strip() == "sync: merge origin/main"


def test_a_push_in_the_commit_path_syncs_first(pair, capsys):
    a, b, remote = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert history_sync.sync(a) == history_sync.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    pushed: list[str] = []
    common._push_after(b, pushed, lambda reason: None)
    assert pushed == ["pushed"] and "memories/from-a.md" in files(remote)


def fail_git_once(
    monkeypatch, command: str, error: type[Exception] = git_run.GitError
) -> list[int]:
    """Make the next `command` of `git_run._git` raise `error`, once; the list counts the failures."""
    real = git_run._git
    failures: list[int] = []

    def flaky(store, *args):
        if args[0] == command and not failures:
            failures.append(1)
            raise error(f"git {command} failed")
        return real(store, *args)

    monkeypatch.setattr(git_run, "_git", flaky)
    return failures


def behind_and_ahead(a: Path, b: Path) -> None:
    """Both clones observed the same memory; A pushed, B committed and fetched: B's sync merges them."""
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12")


def test_a_merge_cut_before_update_ref_is_finished_by_the_next_commit(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    with monkeypatch.context() as patched:
        fail_git_once(patched, "update-ref")
        assert history_sync.sync(b) == "other"
    marker = b / ".git" / merge_apply.MERGING_NAME
    assert marker.exists() and head(b) == old
    assert git(b, "diff", "--cached", "--name-only").strip()  # the merged files sit in the index
    reported: list[str] = []
    assert history_commit.commit_if_changed(b, "mem test", report=reported.append) is None
    assert not reported and not marker.exists()
    assert len(git(b, "rev-list", "--parents", "-n", "1", "HEAD").split()) == 3
    assert git(b, "log", "-1", "--format=%s").strip() == "sync: merge origin/main"
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_a_marker_whose_old_head_moved_is_dropped(pair):
    _, b, _ = pair
    observe(b, "2026-11-12")
    marker = b / ".git" / merge_apply.MERGING_NAME
    marker.write_text(f"{'0' * 40} {head(b)}\n", encoding="utf-8")
    before = head(b)
    merge_apply.finish_interrupted_merge(b)
    assert not marker.exists() and head(b) == before


def test_a_merge_that_cannot_be_finished_blocks_the_commit(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    with monkeypatch.context() as patched:
        fail_git_once(patched, "update-ref")
        assert history_sync.sync(b) == "other"
    old = head(b)
    real = git_run._git

    def no_read_tree(store, *args):  # neither the forward `read-tree` nor the rollback's can run
        if args[0] == "read-tree":
            raise git_run.GitError("git read-tree failed")
        return real(store, *args)

    monkeypatch.setattr(git_run, "_git", no_read_tree)
    reported: list[str] = []
    assert history_commit.commit_if_changed(b, "mem test", report=reported.append) is None
    assert reported == ["a store merge was interrupted: run mem history commit again"]
    assert head(b) == old and (b / ".git" / merge_apply.MERGING_NAME).exists()


def test_a_merge_waits_for_the_write_lock_so_a_confirm_in_flight_loses_nothing(pair, monkeypatch):
    """A `mem confirm` holds the write lock from its load to its write: the merge, which rewrites memory files under
    the commit lock, must not write meanwhile. A busy lock acts as a timeout: files and HEAD stay, the marker stays,
    and the next commit finishes the merge once the confirm is done."""
    a, b, _ = pair
    behind_and_ahead(a, b)
    old, mine = head(b), text(b)
    monkeypatch.setattr(write_lock, "LOCK_WAIT", 0.05)
    fd = write_lock._take(1)  # the confirm, paused between its load and its write
    assert fd is not None
    try:
        assert history_sync.sync(b) == "timeout"
        assert text(b) == mine and head(b) == old
        assert (b / ".git" / merge_apply.MERGING_NAME).exists()
    finally:
        os.close(fd)
    assert history_commit.commit_if_changed(b, "mem test") is None
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists() and head(b) != old


def test_a_killed_read_tree_keeps_the_marker_and_is_a_timeout(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    fail_git_once(monkeypatch, "read-tree", git_run.GitTimeoutError)
    assert history_sync.sync(b) == "timeout"
    assert (b / ".git" / merge_apply.MERGING_NAME).exists() and head(b) == old
    assert history_commit.commit_if_changed(b, "mem test") is None  # recovered by the next commit
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists() and head(b) != old


def interrupted_merge(a: Path, b: Path, monkeypatch) -> str:
    """B holds a merge it could not apply: marker written, index and tree at `old`.

    The merge changes `lesson` (observed on both sides) and adds `second`; B also has its own `other`. Returns `new`."""
    put(a / "memories", "second", "Claim of A")
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    put(b / "memories", "other", "Claim of B")
    observe(b, "2026-11-12")
    with monkeypatch.context() as patched:
        fail_git_once(patched, "read-tree", git_run.GitTimeoutError)
        assert history_sync.sync(b) == "timeout"
    return (b / ".git" / merge_apply.MERGING_NAME).read_text(encoding="utf-8").split()[1]


def merged_version(store: Path, new: str, name: str) -> str:
    return git(store, "show", f"{new}:memories/{name}.md")


def test_a_writer_edit_to_a_merged_file_does_not_block_the_recovery(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    old = head(b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # a writer, no lock
    mine = text(b)
    assert history_commit.commit_if_changed(b, "mem test") is not None
    assert text(b) == mine
    assert git(b, "show", "HEAD:memories/lesson.md") == mine
    assert git(b, "rev-parse", "HEAD^").strip() == old
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert history_sync.sync(b) in {history_sync.PUSHED, "diverged"}


@pytest.mark.parametrize("written", ["second", "lesson"])  # a file the merge adds, one it changes
def test_a_half_applied_merge_is_rolled_back_and_never_committed(pair, monkeypatch, written):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    before = text(b)
    (b / "memories" / f"{written}.md").write_text(merged_version(b, new, written), encoding="utf-8")
    put(b / "memories", "other", "Claim of B", observed=7)  # an unrelated writer
    assert history_commit.commit_if_changed(b, "mem test") is not None
    assert text(b) == before and not (b / "memories" / "second.md").exists()
    assert files(b) - {".gitignore"} == {"memories/lesson.md", "memories/other.md"}
    assert git(b, "rev-parse", "HEAD^").strip() == old
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_an_untracked_file_where_the_merge_adds_one_is_left_alone(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    (b / "memories" / "second.md").write_text("mine\n", encoding="utf-8")
    assert history_commit.commit_if_changed(b, "mem test") is not None
    assert (b / "memories" / "second.md").read_text(encoding="utf-8") == "mine\n"
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()


def test_a_read_tree_that_died_half_way_is_rolled_back_and_busy(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    (b / ".git" / merge_apply.MERGING_NAME).unlink()
    real = git_run._git
    old = head(b)

    def killed(store, *args):
        if args[0] == "read-tree" and "-m" in args:
            new = args[-1]
            (b / "memories" / "second.md").write_text(
                merged_version(b, new, "second"), encoding="utf-8"
            )
            raise git_run.GitError("git read-tree failed: killed")
        return real(store, *args)

    monkeypatch.setattr(git_run, "_git", killed)
    assert history_sync.sync(b) == "busy"
    monkeypatch.setattr(git_run, "_git", real)
    assert not (b / "memories" / "second.md").exists() and head(b) == old
    assert not git(b, "diff", "--cached") and not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert history_commit.commit_if_changed(b, "mem test") is None  # nothing of the merge is local
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_a_dirty_file_makes_the_apply_busy_and_leaves_everything_as_it_was(pair):
    a, b, _ = pair
    behind_and_ahead(a, b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # a writer
    mine = text(b)
    index = (b / ".git" / "index").read_bytes()
    assert history_sync.sync(b) == "busy"
    assert text(b) == mine and (b / ".git" / "index").read_bytes() == index
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()


def reverts_the_merge(repo: Path, path: str) -> bool:
    """Whether some commit drops `path` that its parent holds."""
    for line in git(repo, "rev-list", "--parents", "HEAD").splitlines():
        commit_id, *parents = line.split()
        if parents and path in files(repo, parents[0]) and path not in files(repo, commit_id):
            return True
    return False


def test_an_index_at_the_merge_over_an_old_tree_never_becomes_a_revert(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    git(
        b, "read-tree", new
    )  # what a rollback cut after the files went back, before the index did, left
    assert not (b / "memories" / "second.md").exists()
    history_commit.commit_if_changed(b, "mem test")
    assert not reverts_the_merge(b, "memories/second.md")
    assert head(b) in {old, new}
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert history_sync.sync(b) == history_sync.PUSHED
    assert "memories/second.md" in files(b)


def test_a_rollback_resets_the_index_before_it_undoes_the_files(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    git(
        b, "read-tree", "-m", "-u", old, new
    )  # index and files at the merge, `update-ref` never ran
    real, real_bytes = git_run._git, git_run._git_bytes

    def stops_in_the_undo(store, *args):
        if args[:2] == ("read-tree", "-m"):
            raise git_run.GitError("git read-tree failed")  # the forward way is shut: roll back
        return real(store, *args)

    def no_blob(store, *args):
        raise git_run.GitError("stopped while undoing the files")

    monkeypatch.setattr(git_run, "_git", stops_in_the_undo)
    monkeypatch.setattr(git_run, "_git_bytes", no_blob)
    reported: list[str] = []
    assert history_commit.commit_if_changed(b, "mem test", report=reported.append) is None
    monkeypatch.setattr(git_run, "_git", real)
    monkeypatch.setattr(git_run, "_git_bytes", real_bytes)
    assert reported == [merge_apply.INTERRUPTED_TEXT]
    assert (b / ".git" / merge_apply.MERGING_NAME).exists() and head(b) == old
    assert not git(
        b, "diff", "--cached"
    )  # already the old head's: the files still at the merge are a half-applied one
    history_commit.commit_if_changed(b, "mem test")  # the next recovery finishes the rollback
    assert not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert not reverts_the_merge(b, "memories/second.md")


def test_a_rollback_step_that_fails_commits_nothing_and_keeps_the_marker(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    git(b, "read-tree", new)
    real = git_run._git

    def no_reset(store, *args):
        if args[0] == "read-tree":
            raise git_run.GitError("git read-tree failed")
        return real(store, *args)

    monkeypatch.setattr(git_run, "_git", no_reset)
    reported: list[str] = []
    assert history_commit.commit_if_changed(b, "mem test", report=reported.append) is None
    assert reported == [merge_apply.INTERRUPTED_TEXT]
    assert head(b) == old and (b / ".git" / merge_apply.MERGING_NAME).exists()


def age_lock(store: Path, seconds: float = 3600) -> Path:
    lock = store / ".git" / "index.lock"
    lock.write_text("", encoding="utf-8")
    old = time.time() - seconds
    os.utime(lock, (old, old))
    return lock


def test_a_stale_index_lock_does_not_block_the_recovery_of_a_commit(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    git(b, "read-tree", new)
    lock = age_lock(b)
    history_commit.commit_if_changed(b, "mem test")
    assert not lock.exists() and not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert not reverts_the_merge(b, "memories/second.md")


def test_a_stale_index_lock_does_not_block_the_apply_of_a_sync(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    lock = age_lock(b)
    assert history_sync.sync(b) in {
        history_sync.PUSHED,
        "busy",
    }  # busy: the recovery itself moved HEAD
    assert not lock.exists() and not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert "memories/second.md" in files(b)


@pytest.mark.parametrize("step", ["diff-tree", "hash-object", "read-tree"])
def test_a_timeout_inside_the_recovery_keeps_the_marker(pair, monkeypatch, step):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    (b / "memories" / "second.md").write_text(merged_version(b, new, "second"), encoding="utf-8")
    marker = b / ".git" / merge_apply.MERGING_NAME
    with monkeypatch.context() as patched:
        fail_git_once(patched, step, git_run.GitTimeoutError)
        assert history_sync.sync(b) == "timeout"
    assert marker.exists()
    history_commit.commit_if_changed(b, "mem test")  # the next commit point goes on
    assert not marker.exists() and not (b / "memories" / "second.md").exists()


def test_a_stopped_merge_makes_the_commit_point_print_the_refusal_only(pair, capsys):
    a, b, _ = pair
    observe(a, "2026-11-11", "Claim of A")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    git(b, "fetch", "-q", "origin")
    REAL_RUN(["git", "-C", str(b), "merge", "-q", "origin/main"], capture_output=True, check=False)
    assert (b / ".git" / "MERGE_HEAD").exists()
    _, failed = common._commit_points(b, "mem b")
    assert failed
    assert capsys.readouterr().err.splitlines() == [
        f"mem: history: {history_commit.IN_PROGRESS_TEXT}"
    ]


def test_a_stopped_merge_is_not_kept_as_a_failed_automatic_commit(pair):
    a, b, _ = pair
    observe(a, "2026-11-11", "Claim of A")
    assert history_sync.sync(a) == history_sync.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    git(b, "fetch", "-q", "origin")
    REAL_RUN(["git", "-C", str(b), "merge", "-q", "origin/main"], capture_output=True, check=False)
    history_commit.record_commit_result(b, "an older failure")
    _, failed = common._commit_points(b, "mem b", quiet=True)
    assert failed
    assert history_commit.commit_failure(b) is None


def test_a_file_held_back_for_conflict_markers_blocks_the_sync_until_it_is_fixed(
    pair, monkeypatch, capsys
):
    a, b, _ = pair
    observe(a, "2026-11-11")
    assert history_sync.sync(a) == history_sync.PUSHED
    broken = text(b).replace(
        "observed: 1", "<<<<<<< ours\nobserved: 4\n=======\nobserved: 5\n>>>>>>> theirs"
    )
    (b / "memories" / "lesson.md").write_text(broken, encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(b))
    capsys.readouterr()
    assert mem.main(["history", "commit"]) == 0
    err = capsys.readouterr().err.splitlines()
    assert "mem: history: push busy" in err
    assert "mem: history: held back: memories/lesson.md" in err
    assert text(b) == broken  # the local text is intact
    fixed = broken.split("<<<<<<<")[0] + "observed: 4\n" + broken.split(">>>>>>> theirs\n")[1]
    (b / "memories" / "lesson.md").write_text(fixed, encoding="utf-8")
    assert mem.main(["history", "commit"]) == 0
    assert "memories/lesson.md" not in capsys.readouterr().err
    assert history_sync.sync(b) is None
    assert "observed: 5" in text(b) and "last_observed: '2026-11-11'" in text(
        b
    )  # 1 + 3 + 1: merged


def test_a_busy_sync_prints_the_held_back_paths(pair, monkeypatch, capsys):
    _, b, _ = pair
    history_commit._write_held(b, ["memories/odd.md"])
    monkeypatch.setattr(history_sync, "sync", lambda store, start=None: "busy")
    common._push_after(b, None, print)
    assert capsys.readouterr().out.splitlines() == [
        "push busy",
        "held back: memories/odd.md",
    ]


def test_an_unreadable_count_is_other_and_never_raises(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    real = git_run._git

    def garbled(store, *args):
        return (
            "x\n"
            if args[:2] == ("rev-list", "--count") and "HEAD..@{u}" in args
            else real(store, *args)
        )

    monkeypatch.setattr(git_run, "_git", garbled)
    assert history_sync.sync(b) == "other"


REAL_STEP_TIMEOUT = git_run._step_timeout  # read at import, before any test patches it
GENEROUS = 120.0  # real seconds a real git call may take under the fake clock, whatever the fake budget says


class Clock:
    """A fake `git_run._clock`: time moves only when a test says so.

    The engine's step-timeout rule runs for real (it still raises when under MIN_STEP is left) and every value it
    computes lands in `seen` as `(own, computed)`; but the git process gets `GENEROUS` real seconds: a limit derived
    from fake time (5 s for a merge) would kill real git on a loaded runner and read as a timeout."""

    def __init__(self, monkeypatch):
        self.now = 1000.0
        self.seen: list[tuple[float, float]] = []
        monkeypatch.setattr(git_run, "_clock", lambda: self.now)
        monkeypatch.setattr(
            history_sync, "SYNC_BUDGET", REAL_SYNC_BUDGET
        )  # fake time: the real budget again

        def step_timeout(own):
            computed = REAL_STEP_TIMEOUT(own)  # raises GitTimeoutError with no time left
            self.seen.append((own, computed))
            return GENEROUS

        monkeypatch.setattr(git_run, "_step_timeout", step_timeout)

    def slow(self, monkeypatch, step: str, seconds: float) -> None:
        """Make `step` (a `store_history.sync` function) take `seconds` of the fake time."""
        real = getattr(history_sync, step)

        def slowed(*args):
            self.now += seconds
            return real(*args)

        monkeypatch.setattr(history_sync, step, slowed)


def test_a_slow_fetch_leaves_the_merge_its_reduced_time(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 20)
    assert history_sync.sync(b) == history_sync.PUSHED
    assert (
        history_sync.MERGE_TIMEOUT,
        5.0,
    ) in clock.seen  # 25 - 20 left, of the 15 the merge may take


def test_with_no_time_left_nothing_is_merged_and_it_is_a_timeout(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 24)  # 1 s left, under the 2 a step needs
    assert history_sync.sync(b) == "timeout"
    assert head(b) == old and pending(b) and not (b / ".git" / merge_apply.MERGING_NAME).exists()
    assert not git(b, "diff", "--cached")


def test_with_no_time_left_the_push_is_skipped(pair, monkeypatch):
    _, b, remote = pair
    observe(b, "2026-11-12")
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 24)
    assert history_sync.sync(b) == "timeout"
    assert head(remote) != head(b) and pending(b)


def test_the_budget_counts_from_the_start_of_the_commit_point(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    clock = Clock(monkeypatch)
    assert history_sync.sync(b, start=clock.now - 12) == history_sync.PUSHED
    assert (
        history_sync.MERGE_TIMEOUT,
        13.0,
    ) in clock.seen  # 25 - 12 left, of the 15 the merge may take


def test_a_commit_that_spent_the_budget_skips_the_sync_with_the_marker(pair, monkeypatch, capsys):
    _, b, remote = pair
    clock = Clock(monkeypatch)
    real = history_commit.commit_if_changed

    def slow_commit(*args, **kwargs):
        clock.now += 24  # staging and validation took the budget
        return real(*args, **kwargs)

    monkeypatch.setattr(history_commit, "commit_if_changed", slow_commit)
    put(b / "memories", "from-b", "Claim of B")
    common._commit_points(b, "mem b")
    assert capsys.readouterr().err.splitlines() == ["mem: history: push timeout"]
    assert pending(b) and head(remote) != head(b)


def test_a_push_that_went_through_is_pushed_even_when_the_level_check_has_no_time(
    pair, monkeypatch
):
    _, b, remote = pair
    observe(b, "2026-11-12")
    clock = Clock(monkeypatch)
    real = history_sync._run_push

    def slow_push(*args):
        result = real(*args)
        clock.now += 24  # the push ends with 1 s left, under the 2 the level check needs
        return result

    monkeypatch.setattr(history_sync, "_run_push", slow_push)
    assert history_sync.sync(b) == history_sync.PUSHED
    assert head(remote) == head(b) and pending(b)  # the marker waits for the next commit point


def test_the_budget_ends_with_the_sync(pair, monkeypatch):
    _, b, _ = pair
    Clock(monkeypatch)
    assert history_sync.sync(b) is None
    assert git_run._DEADLINE.get() is None


def test_the_computed_step_timeout_is_what_each_git_call_is_handed(tmp_path, monkeypatch):
    """Only the clock is fake: the limit the engine computes must reach the git process, not just be computed."""
    now = [1000.0]
    monkeypatch.setattr(git_run, "_clock", lambda: now[0])
    handed: list[tuple[str, float | None]] = []

    def run(cmd, **kwargs):
        handed.append(("run", kwargs["timeout"]))
        return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

    def communicate(timeout: float | None = None):
        handed.append(("grouped", timeout))
        return "", ""

    proc = SimpleNamespace(returncode=0, communicate=communicate, poll=lambda: 0)

    monkeypatch.setattr(
        git_run.subprocess, "run", run
    )  # not executed: no real git runs under a derived limit
    monkeypatch.setattr(history_sync.processes, "popen_detached", lambda *a, **k: proc)
    token = git_run._DEADLINE.set(now[0] + history_sync.SYNC_BUDGET)
    try:
        now[0] += (
            history_sync.SYNC_BUDGET - 5
        )  # 5 s of the budget left, under the 10 s a git call and the 15 s a merge may take
        git_run._git(tmp_path, "status")
        history_sync._run_grouped(tmp_path, ["merge-tree"], history_sync.MERGE_TIMEOUT)
    finally:
        git_run._DEADLINE.reset(token)
    git_run._git(tmp_path, "status")  # no sync running: its own limit
    assert handed == [("run", 5.0), ("grouped", 5.0), ("run", git_run.TIMEOUT)]


# ---- the history commit at a session point ----


def hook_records(name: str) -> list[dict]:
    log = Path(os.environ["MEM_DATA"]) / "hooks" / "log.jsonl"
    rows = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
    return [row for row in rows if row.get("hook") == name]


def test_a_detached_start_run_brings_in_what_the_other_clone_pushed(pair, monkeypatch):
    a, b, _ = pair
    put(a / "memories", "fresh", "Brought by A", observed=1)
    commit(a)
    git(a, "push", "-q")
    monkeypatch.setenv("MEM_STORE", str(b))
    assert mem.main(["history", "commit", "--hook", "--detached", "--point", "start"]) == 0
    assert (b / "memories" / "fresh.md").is_file()
    assert [r["phase"] for r in hook_records("session-start")] == ["started", "done"]
    assert not hook_records("session-end")
