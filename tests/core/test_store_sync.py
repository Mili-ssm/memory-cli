"""A listed store fetches and merges its upstream before it pushes: two clones of one local bare remote, no network."""

import os
from pathlib import Path

import pytest
from memory_cli.commands import common
from memory_cli.core import store_git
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
    fail_git_once(monkeypatch, "read-tree")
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
