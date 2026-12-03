"""A listed store fetches and merges its upstream before it pushes: two clones of one local bare remote, no network."""

import json
import os
import time
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.commands import common
from memory_cli.core import auto_state, jobs, store_git
from support.push import REAL_RUN, add_remote, clone, git, head, list_store
from support.store import put


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch, tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (tmp_path / "gitconfig").write_text("", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(tmp_path / "gitconfig"))
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", os.devnull)


@pytest.fixture
def pair(tmp_path):
    """Clones A and B of one bare remote that holds `memories/lesson.md` (claim `Same claim`, observed 1)."""
    a = tmp_path / "a"
    a.mkdir()
    put(a / "memories", "lesson", "Same claim", observed=1)
    store_git.init(a)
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
    return (store / ".git" / store_git.PENDING_NAME).exists()


def test_different_memories_on_each_clone_reach_both(pair):
    a, b, remote = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    assert store_git.sync(b) == store_git.PUSHED
    both = {".gitignore", "memories/from-a.md", "memories/from-b.md", "memories/lesson.md"}
    assert files(remote) == both and files(b) == both
    assert store_git.sync(a) is None
    assert both <= files(a) and (a / "memories" / "from-b.md").exists()
    assert head(a) == head(remote)


def test_the_same_memory_observed_on_both_is_merged_by_the_driver(pair):
    a, b, remote = pair
    observe(a, "2026-11-11")
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12")
    assert store_git.sync(b) == store_git.PUSHED
    assert "observed: 3" in text(b)
    assert "observed: 3" in git(remote, "show", "HEAD:memories/lesson.md")
    assert store_git.sync(a) is None
    assert "observed: 3" in text(a)


def test_a_claim_changed_on_both_sides_is_diverged_and_nothing_is_applied(pair):
    a, b, remote = pair
    observe(a, "2026-11-11", "Claim of A")
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    before = head(b)
    assert store_git.sync(b) == "diverged"
    assert head(b) == before
    assert not git(b, "status", "--porcelain") and not git(b, "diff", "--cached")
    assert "Claim of B" in text(b) and store_git.diverged(b)
    assert head(remote) != before  # B's commit stays local
    observe(a, "2026-11-13", "Claim of B")  # the remote is fixed to agree with B
    assert store_git.sync(a) == store_git.PUSHED
    assert store_git.sync(b) == store_git.PUSHED
    assert not store_git.diverged(b)


def test_a_store_brought_in_step_by_hand_loses_the_diverged_marker(pair):
    a, b, remote = pair
    observe(a, "2026-11-11", "Claim of A")
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    assert store_git.sync(b) == "diverged" and store_git.diverged(b)
    git(b, "fetch", "-q", "origin")
    git(b, "merge", "-q", "-s", "ours", "-m", "by hand", "origin/main")  # the owner resolves it
    assert store_git.sync(b) == store_git.PUSHED
    assert not store_git.diverged(b)
    assert head(remote) == head(b)


def test_a_memory_deleted_on_one_side_and_observed_on_the_other_is_diverged(pair):
    a, b, _ = pair
    git(a, "rm", "-q", "memories/lesson.md")
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12")
    assert store_git.sync(b) == "diverged"
    assert (b / "memories" / "lesson.md").exists()


def test_near_identical_memories_are_never_paired_by_similarity(pair):
    a, b, _ = pair
    git(a, "rm", "-q", "memories/lesson.md")
    put(a / "memories", "lesson-new", "Same claim", observed=1)  # the same text under another name
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12")
    assert store_git.sync(b) == "diverged"
    assert not (b / "memories" / "lesson-new.md").exists()
    assert "observed: 2" in text(b)


def test_local_changes_in_the_way_are_busy_and_untouched(pair, monkeypatch):
    monkeypatch.setenv("LANG", "es_ES.UTF-8")
    a, b, _ = pair
    observe(a, "2026-11-11")
    assert store_git.sync(a) == store_git.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # not committed
    mine = text(b)
    before = head(b)
    assert store_git.sync(b) == "busy"
    assert text(b) == mine and head(b) == before
    assert not git(b, "diff", "--cached")  # the index is untouched too
    assert pending(b) and not (b / ".git" / store_git.MERGING_NAME).exists()


def test_a_merge_the_owner_stopped_is_left_alone(pair):
    a, b, _ = pair
    observe(a, "2026-11-11", "Claim of A")
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12", "Claim of B")
    git(b, "fetch", "-q", "origin")
    REAL_RUN(["git", "-C", str(b), "merge", "-q", "origin/main"], capture_output=True, check=False)
    assert (b / ".git" / "MERGE_HEAD").exists()
    before = text(b)
    assert store_git.sync(b) == "other"
    assert (b / ".git" / "MERGE_HEAD").exists() and text(b) == before


@pytest.mark.parametrize("sandbox", [False, True])
def test_a_store_that_is_not_listed_or_is_sandboxed_never_fetches(pair, monkeypatch, sandbox):
    a, b, _ = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    tracking = git(b, "rev-parse", "origin/main")
    if sandbox:
        monkeypatch.setenv("MEM_SANDBOX", "1")
    else:
        list_store(os.environ, str(a.resolve()))
    assert store_git.sync(b) is None
    assert git(b, "rev-parse", "origin/main") == tracking


def test_a_branch_only_behind_is_fast_forwarded_without_a_merge_commit(pair):
    a, b, remote = pair
    observe(a, "2026-11-11")
    assert store_git.sync(a) == store_git.PUSHED
    assert store_git.sync(b) is None
    assert head(b) == head(remote) == head(a)
    assert git(b, "rev-list", "--merges", "--count", "HEAD").strip() == "0"
    assert "observed: 2" in text(b)


def test_the_merge_commit_has_both_parents(pair):
    a, b, _ = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    assert store_git.sync(b) == store_git.PUSHED
    parents = git(b, "rev-list", "--parents", "-n", "1", "HEAD").split()[1:]
    assert len(parents) == 2
    assert git(b, "log", "-1", "--format=%s").strip() == "sync: merge origin/main"


def test_a_push_in_the_commit_path_syncs_first(pair, capsys):
    a, b, remote = pair
    put(a / "memories", "from-a", "Claim of A")
    commit(a)
    assert store_git.sync(a) == store_git.PUSHED
    put(b / "memories", "from-b", "Claim of B")
    commit(b)
    pushed: list[str] = []
    common._push_after(b, pushed, lambda reason: None)
    assert pushed == ["pushed"] and "memories/from-a.md" in files(remote)


def fail_git_once(
    monkeypatch, command: str, error: type[Exception] = store_git.GitError
) -> list[int]:
    """Make the next `command` of `store_git._git` raise `error`, once; the list counts the failures."""
    real = store_git._git
    failures: list[int] = []

    def flaky(store, *args):
        if args[0] == command and not failures:
            failures.append(1)
            raise error(f"git {command} failed")
        return real(store, *args)

    monkeypatch.setattr(store_git, "_git", flaky)
    return failures


def behind_and_ahead(a: Path, b: Path) -> None:
    """Both clones observed the same memory; A pushed, B committed and fetched: B's sync merges them."""
    observe(a, "2026-11-11")
    assert store_git.sync(a) == store_git.PUSHED
    observe(b, "2026-11-12")


def test_a_merge_cut_before_update_ref_is_finished_by_the_next_commit(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    with monkeypatch.context() as patched:
        fail_git_once(patched, "update-ref")
        assert store_git.sync(b) == "other"
    marker = b / ".git" / store_git.MERGING_NAME
    assert marker.exists() and head(b) == old
    assert git(b, "diff", "--cached", "--name-only").strip()  # the merged files sit in the index
    reported: list[str] = []
    assert store_git.commit_if_changed(b, "mem test", report=reported.append) is None
    assert not reported and not marker.exists()
    assert len(git(b, "rev-list", "--parents", "-n", "1", "HEAD").split()) == 3
    assert git(b, "log", "-1", "--format=%s").strip() == "sync: merge origin/main"
    assert store_git.sync(b) == store_git.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_a_marker_whose_old_head_moved_is_dropped(pair):
    _, b, _ = pair
    observe(b, "2026-11-12")
    marker = b / ".git" / store_git.MERGING_NAME
    marker.write_text(f"{'0' * 40} {head(b)}\n", encoding="utf-8")
    before = head(b)
    store_git.finish_interrupted_merge(b)
    assert not marker.exists() and head(b) == before


def test_a_merge_that_cannot_be_finished_blocks_the_commit(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    with monkeypatch.context() as patched:
        fail_git_once(patched, "update-ref")
        assert store_git.sync(b) == "other"
    old = head(b)
    real = store_git._git

    def no_read_tree(store, *args):  # neither the forward `read-tree` nor the rollback's can run
        if args[0] == "read-tree":
            raise store_git.GitError("git read-tree failed")
        return real(store, *args)

    monkeypatch.setattr(store_git, "_git", no_read_tree)
    reported: list[str] = []
    assert store_git.commit_if_changed(b, "mem test", report=reported.append) is None
    assert reported == ["a store merge was interrupted: run mem history commit again"]
    assert head(b) == old and (b / ".git" / store_git.MERGING_NAME).exists()


def test_a_killed_read_tree_keeps_the_marker_and_is_a_timeout(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    fail_git_once(monkeypatch, "read-tree", store_git.GitTimeoutError)
    assert store_git.sync(b) == "timeout"
    assert (b / ".git" / store_git.MERGING_NAME).exists() and head(b) == old
    assert store_git.commit_if_changed(b, "mem test") is None  # recovered by the next commit
    assert not (b / ".git" / store_git.MERGING_NAME).exists() and head(b) != old


def interrupted_merge(a: Path, b: Path, monkeypatch) -> str:
    """B holds a merge it could not apply: marker written, index and tree at `old`.

    The merge changes `lesson` (observed on both sides) and adds `second`; B also has its own `other`. Returns `new`."""
    put(a / "memories", "second", "Claim of A")
    observe(a, "2026-11-11")
    assert store_git.sync(a) == store_git.PUSHED
    put(b / "memories", "other", "Claim of B")
    observe(b, "2026-11-12")
    with monkeypatch.context() as patched:
        fail_git_once(patched, "read-tree", store_git.GitTimeoutError)
        assert store_git.sync(b) == "timeout"
    return (b / ".git" / store_git.MERGING_NAME).read_text(encoding="utf-8").split()[1]


def merged_version(store: Path, new: str, name: str) -> str:
    return git(store, "show", f"{new}:memories/{name}.md")


def test_a_writer_edit_to_a_merged_file_does_not_block_the_recovery(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    old = head(b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # a writer, no lock
    mine = text(b)
    assert store_git.commit_if_changed(b, "mem test") is not None
    assert text(b) == mine
    assert git(b, "show", "HEAD:memories/lesson.md") == mine
    assert git(b, "rev-parse", "HEAD^").strip() == old
    assert not (b / ".git" / store_git.MERGING_NAME).exists()
    assert store_git.sync(b) in {store_git.PUSHED, "diverged"}


@pytest.mark.parametrize("written", ["second", "lesson"])  # a file the merge adds, one it changes
def test_a_half_applied_merge_is_rolled_back_and_never_committed(pair, monkeypatch, written):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    before = text(b)
    (b / "memories" / f"{written}.md").write_text(merged_version(b, new, written), encoding="utf-8")
    put(b / "memories", "other", "Claim of B", observed=7)  # an unrelated writer
    assert store_git.commit_if_changed(b, "mem test") is not None
    assert text(b) == before and not (b / "memories" / "second.md").exists()
    assert files(b) - {".gitignore"} == {"memories/lesson.md", "memories/other.md"}
    assert git(b, "rev-parse", "HEAD^").strip() == old
    assert not (b / ".git" / store_git.MERGING_NAME).exists()
    assert store_git.sync(b) == store_git.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_an_untracked_file_where_the_merge_adds_one_is_left_alone(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    (b / "memories" / "second.md").write_text("mine\n", encoding="utf-8")
    assert store_git.commit_if_changed(b, "mem test") is not None
    assert (b / "memories" / "second.md").read_text(encoding="utf-8") == "mine\n"
    assert not (b / ".git" / store_git.MERGING_NAME).exists()


def test_a_read_tree_that_died_half_way_is_rolled_back_and_busy(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    (b / ".git" / store_git.MERGING_NAME).unlink()
    real = store_git._git
    old = head(b)

    def killed(store, *args):
        if args[0] == "read-tree" and "-m" in args:
            new = args[-1]
            (b / "memories" / "second.md").write_text(
                merged_version(b, new, "second"), encoding="utf-8"
            )
            raise store_git.GitError("git read-tree failed: killed")
        return real(store, *args)

    monkeypatch.setattr(store_git, "_git", killed)
    assert store_git.sync(b) == "busy"
    monkeypatch.setattr(store_git, "_git", real)
    assert not (b / "memories" / "second.md").exists() and head(b) == old
    assert not git(b, "diff", "--cached") and not (b / ".git" / store_git.MERGING_NAME).exists()
    assert store_git.commit_if_changed(b, "mem test") is None  # nothing of the merge is local
    assert store_git.sync(b) == store_git.PUSHED
    assert "observed: 3" in text(b) and "observed: 4" not in text(b)


def test_a_dirty_file_makes_the_apply_busy_and_leaves_everything_as_it_was(pair):
    a, b, _ = pair
    behind_and_ahead(a, b)
    put(b / "memories", "lesson", "Same claim", observed=5)  # a writer
    mine = text(b)
    index = (b / ".git" / "index").read_bytes()
    assert store_git.sync(b) == "busy"
    assert text(b) == mine and (b / ".git" / "index").read_bytes() == index
    assert not (b / ".git" / store_git.MERGING_NAME).exists()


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
    store_git.commit_if_changed(b, "mem test")
    assert not reverts_the_merge(b, "memories/second.md")
    assert head(b) in {old, new}
    assert not (b / ".git" / store_git.MERGING_NAME).exists()
    assert store_git.sync(b) == store_git.PUSHED
    assert "memories/second.md" in files(b)


def test_a_rollback_resets_the_index_before_it_undoes_the_files(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    git(
        b, "read-tree", "-m", "-u", old, new
    )  # index and files at the merge, `update-ref` never ran
    real, real_bytes = store_git._git, store_git._git_bytes

    def stops_in_the_undo(store, *args):
        if args[:2] == ("read-tree", "-m"):
            raise store_git.GitError("git read-tree failed")  # the forward way is shut: roll back
        return real(store, *args)

    def no_blob(store, *args):
        raise store_git.GitError("stopped while undoing the files")

    monkeypatch.setattr(store_git, "_git", stops_in_the_undo)
    monkeypatch.setattr(store_git, "_git_bytes", no_blob)
    reported: list[str] = []
    assert store_git.commit_if_changed(b, "mem test", report=reported.append) is None
    monkeypatch.setattr(store_git, "_git", real)
    monkeypatch.setattr(store_git, "_git_bytes", real_bytes)
    assert reported == [store_git.INTERRUPTED_TEXT]
    assert (b / ".git" / store_git.MERGING_NAME).exists() and head(b) == old
    assert not git(
        b, "diff", "--cached"
    )  # already the old head's: the files still at the merge are a half-applied one
    store_git.commit_if_changed(b, "mem test")  # the next recovery finishes the rollback
    assert not (b / ".git" / store_git.MERGING_NAME).exists()
    assert not reverts_the_merge(b, "memories/second.md")


def test_a_rollback_step_that_fails_commits_nothing_and_keeps_the_marker(pair, monkeypatch):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    old = head(b)
    git(b, "read-tree", new)
    real = store_git._git

    def no_reset(store, *args):
        if args[0] == "read-tree":
            raise store_git.GitError("git read-tree failed")
        return real(store, *args)

    monkeypatch.setattr(store_git, "_git", no_reset)
    reported: list[str] = []
    assert store_git.commit_if_changed(b, "mem test", report=reported.append) is None
    assert reported == [store_git.INTERRUPTED_TEXT]
    assert head(b) == old and (b / ".git" / store_git.MERGING_NAME).exists()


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
    store_git.commit_if_changed(b, "mem test")
    assert not lock.exists() and not (b / ".git" / store_git.MERGING_NAME).exists()
    assert not reverts_the_merge(b, "memories/second.md")


def test_a_stale_index_lock_does_not_block_the_apply_of_a_sync(pair, monkeypatch):
    a, b, _ = pair
    interrupted_merge(a, b, monkeypatch)
    lock = age_lock(b)
    assert store_git.sync(b) in {store_git.PUSHED, "busy"}  # busy: the recovery itself moved HEAD
    assert not lock.exists() and not (b / ".git" / store_git.MERGING_NAME).exists()
    assert "memories/second.md" in files(b)


@pytest.mark.parametrize("step", ["diff-tree", "hash-object", "read-tree"])
def test_a_timeout_inside_the_recovery_keeps_the_marker(pair, monkeypatch, step):
    a, b, _ = pair
    new = interrupted_merge(a, b, monkeypatch)
    (b / "memories" / "second.md").write_text(merged_version(b, new, "second"), encoding="utf-8")
    marker = b / ".git" / store_git.MERGING_NAME
    with monkeypatch.context() as patched:
        fail_git_once(patched, step, store_git.GitTimeoutError)
        assert store_git.sync(b) == "timeout"
    assert marker.exists()
    store_git.commit_if_changed(b, "mem test")  # the next commit point goes on
    assert not marker.exists() and not (b / "memories" / "second.md").exists()


def test_a_busy_sync_prints_the_held_back_paths(pair, monkeypatch, capsys):
    _, b, _ = pair
    store_git._write_held(b, ["memories/odd.md"])
    monkeypatch.setattr(store_git, "sync", lambda store: "busy")
    common._push_after(b, None, print)
    assert capsys.readouterr().out.splitlines() == [
        "push busy",
        "held back: memories/odd.md",
    ]


def test_an_unreadable_count_is_other_and_never_raises(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    real = store_git._git

    def garbled(store, *args):
        return (
            "x\n"
            if args[:2] == ("rev-list", "--count") and "HEAD..@{u}" in args
            else real(store, *args)
        )

    monkeypatch.setattr(store_git, "_git", garbled)
    assert store_git.sync(b) == "other"


class Clock:
    """A fake `store_git._clock`: time moves only when a test says so."""

    def __init__(self, monkeypatch):
        self.now = 1000.0
        monkeypatch.setattr(store_git, "_clock", lambda: self.now)

    def slow(self, monkeypatch, step: str, seconds: float) -> None:
        """Make `step` (a `store_git` function) take `seconds` of the fake time."""
        real = getattr(store_git, step)

        def slowed(*args):
            self.now += seconds
            return real(*args)

        monkeypatch.setattr(store_git, step, slowed)


def record_step_timeouts(monkeypatch) -> list[tuple[float, float]]:
    real = store_git._step_timeout
    seen: list[tuple[float, float]] = []

    def recorder(own):
        seen.append((own, got := real(own)))
        return got

    monkeypatch.setattr(store_git, "_step_timeout", recorder)
    return seen


def test_a_slow_fetch_leaves_the_merge_its_reduced_time(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 20)
    seen = record_step_timeouts(monkeypatch)
    assert store_git.sync(b) == store_git.PUSHED
    assert (store_git.MERGE_TIMEOUT, 5.0) in seen  # 25 - 20 left, of the 15 the merge may take


def test_with_no_time_left_nothing_is_merged_and_it_is_a_timeout(pair, monkeypatch):
    a, b, _ = pair
    behind_and_ahead(a, b)
    old = head(b)
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 24)  # 1 s left, under the 2 a step needs
    assert store_git.sync(b) == "timeout"
    assert head(b) == old and pending(b) and not (b / ".git" / store_git.MERGING_NAME).exists()
    assert not git(b, "diff", "--cached")


def test_with_no_time_left_the_push_is_skipped(pair, monkeypatch):
    _, b, remote = pair
    observe(b, "2026-11-12")
    clock = Clock(monkeypatch)
    clock.slow(monkeypatch, "_run_fetch", 24)
    assert store_git.sync(b) == "timeout"
    assert head(remote) != head(b) and pending(b)


def test_the_budget_ends_with_the_sync(pair, monkeypatch):
    _, b, _ = pair
    Clock(monkeypatch)
    assert store_git.sync(b) is None
    assert store_git._DEADLINE.get() is None


# ---- the history commit at a session point ----


def hook_records(name: str) -> list[dict]:
    log = Path(os.environ["MEM_DATA"]) / "hooks" / "log.jsonl"
    rows = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
    return [row for row in rows if row.get("hook") == name]


def last_subject(store: Path) -> str:
    return git(store, "log", "-1", "--format=%s").strip()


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


def test_a_start_run_commits_local_changes_with_a_session_start_message(pair, monkeypatch):
    _, b, _ = pair
    (b / "scratch.txt").write_text("x\n", encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(b))
    assert mem.main(["history", "commit", "--hook", "--point", "start"]) == 0
    assert last_subject(b).startswith("session start ")


def test_a_start_run_while_an_automatic_run_holds_the_lock_commits_nothing(pair, monkeypatch):
    _, b, _ = pair
    (b / "scratch.txt").write_text("x\n", encoding="utf-8")
    before = head(b)
    monkeypatch.setenv("MEM_STORE", str(b))
    folder = auto_state.auto_dir(Path(os.environ["MEM_DATA"]), b)
    fd = jobs.take_run_lock(folder)
    assert fd is not None
    try:
        assert mem.main(["history", "commit", "--hook", "--detached", "--point", "start"]) == 0
    finally:
        os.close(fd)
    assert head(b) == before
    done = hook_records("session-start")[-1]
    assert done["phase"] == "done" and done["committed"] is False


def test_a_hook_commit_that_finds_the_commit_lock_busy_exits_0_and_the_next_point_commits(
    pair, monkeypatch
):
    _, b, _ = pair
    (b / "scratch.txt").write_text("x\n", encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(b))
    monkeypatch.setattr(store_git._lock, "__defaults__", (0.2,))  # the wait is one default argument
    before = head(b)
    fd = store_git._lock(b)
    try:
        assert mem.main(["history", "commit", "--hook", "--point", "start"]) == 0
    finally:
        os.close(fd)
    assert head(b) == before
    assert mem.main(["history", "commit", "--hook"]) == 0
    assert "scratch.txt" in files(b)


def test_a_push_that_succeeded_is_pushed_even_when_the_level_check_has_no_time(pair, monkeypatch):
    _, b, remote = pair
    observe(b, "2026-11-12")
    clock = Clock(monkeypatch)
    real = store_git._run_push

    def spends_the_budget(*args):
        result = real(*args)
        clock.now += 24  # the push went through; 1 s is left, under the 2 a step needs
        return result

    monkeypatch.setattr(store_git, "_run_push", spends_the_budget)
    assert store_git.sync(b) == store_git.PUSHED
    assert head(remote) == head(b) and pending(b)  # left for the next commit point to clear
    assert store_git.sync(b) is None and not pending(b)
