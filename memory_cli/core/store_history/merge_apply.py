"""A store merge in two steps (`read-tree`, then `update-ref`), the marker that records it, and the recovery of one that was cut."""

from __future__ import annotations

import os
from pathlib import Path
from typing import NamedTuple

from memory_cli.core import safe_io
from memory_cli.core.store_history.git_run import (
    GitError,
    GitTimeoutError,
    _git,
    _git_bytes,
    _rev,
)

MERGING_NAME = "mem-merging"  # `<old head> <new commit>` while a merge is applied


class _Merge(NamedTuple):
    old: str  # HEAD when the merge was computed
    new: str  # the commit HEAD moves to


def _move_head(store: Path, merge: _Merge) -> None:
    """The end of step 2: HEAD to the new commit, then the marker goes."""
    _git(store, "update-ref", "HEAD", merge.new, merge.old)
    (store / ".git" / MERGING_NAME).unlink(missing_ok=True)


def _read_marker(marker: Path) -> _Merge | None:
    try:
        old, new = marker.read_text(encoding="utf-8").split()
    except FileNotFoundError:
        return None
    except (OSError, ValueError):  # unreadable: it cannot be finished
        marker.unlink(missing_ok=True)
        return None
    return _Merge(old, new)


INTERRUPTED_TEXT = "a store merge was interrupted: run mem history commit again"


class _Change(NamedTuple):
    path: str
    old: (
        str | None
    )  # blob ids in the trees of the old head and of the new commit; None: no such path
    new: str | None


def _readable(store: Path, rev: str) -> bool:
    try:
        _git(store, "cat-file", "-e", f"{rev}^{{commit}}")
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _changes(store: Path, merge: _Merge) -> list[_Change]:
    """The paths whose blob differs between the trees of the old head and of the new commit."""
    raw = _git(store, "diff-tree", "-r", "--no-renames", "-z", merge.old, merge.new)
    fields = raw.split("\0")
    changes: list[_Change] = []
    for meta, path in zip(fields[0::2], fields[1::2], strict=False):
        _, _, old, new, *_ = meta.split()
        changes.append(
            _Change(path, None if set(old) == {"0"} else old, None if set(new) == {"0"} else new)
        )
    return changes


def _work_blob(store: Path, path: str) -> str | None:
    """The blob id of the working-tree file; None when absent, `?` for anything that is not a regular file."""
    target = store / path
    if not os.path.lexists(target):
        return None
    if target.is_symlink() or not target.is_file():
        return "?"
    return _git(store, "hash-object", "--", path).strip()


def _remove_empty_parents(store: Path, target: Path) -> None:
    for folder in target.parents:
        if folder == store:
            return
        try:
            folder.rmdir()
        except OSError:
            return


def _undo_write(store: Path, change: _Change) -> None:
    """Put `change.path` back to the old head's blob when the merge wrote it; a file a writer changed stays."""
    work = _work_blob(store, change.path)
    if work != change.new or work == change.old:
        return
    target = store / change.path
    if change.old is None:
        target.unlink(missing_ok=True)
        _remove_empty_parents(store, target)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    safe_io.replace_file(target, _git_bytes(store, "cat-file", "blob", change.old))


def _index_holds(store: Path, rev: str) -> bool:
    """Whether the index is exactly the tree of `rev`: then it is left as it is, byte for byte."""
    try:
        _git(store, "diff-index", "--cached", "--quiet", rev)
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _roll_back(store: Path, merge: _Merge) -> None:
    """Undo what a `read-tree` that failed may have written, then the marker goes; the index is the old head's again.

    The index goes first: a stop at any later step leaves the index at the old head and some files at the new
    commit, the half-applied case this rolls back again. The reverse order leaves the files old under an index
    that holds the merge, which a commit would turn into a revert. A file the merge wrote (it equals the new blob and not the old one) goes back to the old blob; every other file is
    a writer's and stays. A timeout keeps the marker, so the next commit point repeats this."""
    if not _index_holds(store, merge.old):
        _git(store, "read-tree", merge.old)
    if _readable(store, merge.new):
        for change in _changes(store, merge):
            _undo_write(store, change)
    (store / ".git" / MERGING_NAME).unlink(missing_ok=True)


def _roll_back_or_report(store: Path, merge: _Merge) -> None:
    try:
        _roll_back(store, merge)
    except GitTimeoutError:
        raise
    except GitError:
        raise GitError(INTERRUPTED_TEXT) from None


def _tree_behind_index(store: Path, merge: _Merge) -> bool:
    """Whether the index holds the new commit while a path it changes still has the old content in the files.

    Going forward would then leave the index and HEAD at the merge over files at the old head: the next commit would
    revert it. Only a rollback cut after it undid the files leaves this state; it is rolled back again."""
    if not _index_holds(store, merge.new):
        return False
    return any(_work_blob(store, change.path) == change.old for change in _changes(store, merge))


def _read_tree_forward(store: Path, merge: _Merge) -> bool:
    """Whether `read-tree -m -u` applied the merge to the index and the files."""
    try:
        _git(store, "read-tree", "-m", "-u", merge.old, merge.new)
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _finish_or_roll_back(store: Path, merge: _Merge) -> None:
    if _tree_behind_index(store, merge) or not _read_tree_forward(store, merge):
        _roll_back_or_report(store, merge)
        return
    try:
        _move_head(store, merge)
    except GitTimeoutError:
        raise
    except GitError:
        raise GitError(INTERRUPTED_TEXT) from None


def finish_interrupted_merge(store: Path) -> None:
    """Finish a merge cut between `read-tree` and `update-ref`, or roll it back; call it under the commit lock.

    A marker whose old head is still HEAD gets its `read-tree` and `update-ref` again; when `read-tree` fails (a writer
    changed a file the merge touches, an untracked file is in its way) the merge is rolled back and the commit goes on.
    Any other marker is dropped. Raises GitTimeoutError when a git call timed out (the marker stays) and GitError when
    it can neither finish nor roll back: until then the index may hold the merged files, so nothing may be committed."""
    store = Path(store)
    marker = store / ".git" / MERGING_NAME
    merge = _read_marker(marker)
    if merge is None:
        return
    if _rev(store, "HEAD") != merge.old:
        marker.unlink(missing_ok=True)
        return
    _finish_or_roll_back(store, merge)
