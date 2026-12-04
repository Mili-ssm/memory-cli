"""The store lines of the session index: files held back from history commits, the sync state and notes due for re-reading.

Keeps the day's due count in the data folder. Imports notes.due and store_history, never mem."""

from __future__ import annotations

import contextlib
import json
import logging
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core.platform import files
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import sync as history_sync
from memory_cli.notes import due

if TYPE_CHECKING:
    import datetime

logger = logging.getLogger(__name__)

DUE_CACHE_NAME = "due-counts.json"


def _cached(cache: Path, key: str, today: str) -> tuple[int, int] | None:
    try:
        hit = json.loads(cache.read_text(encoding="utf-8")).get(key)
    except (OSError, ValueError, AttributeError):
        return None
    if (
        isinstance(hit, dict)
        and hit.get("date") == today
        and all(type(hit.get(k)) is int for k in ("retests", "rereads"))
    ):
        return hit["retests"], hit["rereads"]
    return None


def _store(cache: Path, key: str, today: str, counts: tuple[int, int]) -> None:
    """Keep only today's entries; a unique temp name in the folder lets two session starts write at once."""
    try:
        known = json.loads(cache.read_text(encoding="utf-8"))
        known = {k: v for k, v in known.items() if isinstance(v, dict) and v.get("date") == today}
    except (OSError, ValueError, AttributeError):
        known = {}
    known[key] = {"date": today, "retests": counts[0], "rereads": counts[1]}
    cache.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(
        "w",
        encoding="utf-8",
        dir=cache.parent,
        prefix=cache.name + ".",
        suffix=".tmp",
        delete=False,
        newline="\n",
    ) as handle:
        tmp = handle.name
    try:
        Path(tmp).write_text(
            json.dumps(known, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n"
        )
        files.replace(tmp, cache)
    except OSError:
        Path(tmp).unlink(missing_ok=True)  # a failed write leaves no temp file behind
        raise


def cached_due_counts(
    root: Path, today: datetime.date, cache_dir: Path | None = None
) -> tuple[int, int]:
    """`due.due_counts`, kept per store and day in `cache_dir` when given.

    The count refreshes once a day: a note edited or re-read later the same day shows from the next day."""
    if cache_dir is None:
        return due.due_counts(root, today)
    cache = cache_dir / DUE_CACHE_NAME
    key, day = str(root.resolve()), today.isoformat()
    counts = _cached(cache, key, day)
    if counts is None:
        counts = due.due_counts(root, today)
        with contextlib.suppress(OSError):
            _store(cache, key, day, counts)
    return counts


DIVERGED_LINE = (
    "History: this store and its remote changed the same file in ways mem cannot merge: "
    "merge by hand in the store folder (git merge), then run mem history commit."
)
STOPPED_LINE = (
    "History: a merge or rebase is stopped in the store: finish or abort it there (git status), "
    "then run mem history commit."
)
UNPUSHED_LINE = (
    "History: the store is not in step with its remote since the last attempt: "
    "run mem history commit, it prints the cause."
)


def _sync_lines(store: Path) -> list[str]:
    """The sync line of a store: a stopped merge or rebase (any store with a history), else, for a store listed for
    sync, diverged, else not in step with its remote. File checks only.

    Each check has its own guard, so a failing diverged check does not drop the pending line."""
    try:
        if history_commit.integration_marker(store):
            return [STOPPED_LINE]
    except Exception:
        logger.debug("stopped-integration check failed", exc_info=True)
    try:
        if history_sync.diverged(store) and history_sync.push_listed(store):
            return [DIVERGED_LINE]
    except Exception:
        logger.debug("diverged check failed", exc_info=True)
    try:
        pending = history_sync.push_pending(store)
    except Exception:
        logger.debug("pending check failed", exc_info=True)
        return []
    return [UNPUSHED_LINE] * pending


def _history_lines(store: Path) -> list[str]:
    """The lines for files held back from the last commit and for a failed automatic commit."""
    lines = []
    # Broad on purpose: one unreadable note or file must cost only its line, never the whole session index.
    try:
        held = len(history_commit.held_back(store))
    except Exception:
        logger.debug("held-back count failed", exc_info=True)
        held = 0
    if held:
        lines.append(
            f"History: {held} changed {'file' if held == 1 else 'files'} held back from the last "
            "commit: run mem check."
        )
    try:
        failure = history_commit.commit_failure(store)
    except Exception:
        logger.debug("commit failure check failed", exc_info=True)
        failure = None
    if failure:
        lines.append(
            f"History: the last automatic commit failed ({failure}): run mem history commit to see more."
        )
    return lines


def store_due_lines(store: Path, today: datetime.date, cache_dir: Path | None) -> list[str]:
    """Lines for files held back from the last history commit, the sync state and for notes past their review date; none at zero.

    Never raises: a failing count leaves its line out so the session start goes on."""
    lines = _history_lines(store)
    lines += _sync_lines(store)
    try:
        retests, rereads = cached_due_counts(store, today, cache_dir)
    except Exception:
        logger.debug("due count failed", exc_info=True)
        return lines
    n = retests + rereads
    if n:
        lines.append(
            f"Re-read due: {n} {'note is' if n == 1 else 'notes are'} past "
            f"{'its' if n == 1 else 'their'} review date: mem review."
        )
    return lines
