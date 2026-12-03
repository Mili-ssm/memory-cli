"""The curation log: each record file's text before an action changes it, and the undo that puts it back."""

from __future__ import annotations

import datetime
import hashlib
import json
from typing import TYPE_CHECKING, Protocol

from memory_cli.core import safe_io

if TYPE_CHECKING:
    from collections.abc import Iterable, Sequence
    from pathlib import Path

CURATION_LOG = ".curation-log"
# undo needs the newest entries of an append-only log: a larger log is read from its tail, never whole
LOG_TAIL_BYTES = 4 * 1024 * 1024


def entry_keys(lines: Sequence[str]) -> list[str]:
    """A key for each log line that does not depend on its position: a short hash of its text, with `#n` added to
    the n-th repeat of an identical line (an entry logged twice in one second, with the same text)."""
    seen: dict[str, int] = {}
    keys = []
    for line in lines:
        digest = hashlib.sha256(line.encode("utf-8")).hexdigest()[:16]
        count = seen.get(digest, 0)
        seen[digest] = count + 1
        keys.append(digest if count == 0 else f"{digest}#{count}")
    return keys


def tail_lines(log: Path) -> list[str]:
    """The lines of the newest LOG_TAIL_BYTES of a curation log (OSError when it cannot be read).

    Split on a line feed only: splitlines() would also cut at U+0085 or U+2028 inside a JSON string."""
    return safe_io.read_tail(log, LOG_TAIL_BYTES).decode("utf-8").split("\n")


def undo_marker_line(handle: str, entry: dict, stamp: str | None = None) -> str:
    """The text of the log line that says a restore used `entry` (a log entry that carries its `key`)."""
    marker = {
        "t": stamp or datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "action": "restore",
        "handle": handle,
        "undone": entry["key"],
    }
    return json.dumps(marker, ensure_ascii=False) + "\n"


def undone_refs(records: Iterable[dict]) -> set[int | str]:
    """What the restore markers among `records` name: an entry key, or (markers of older versions) a line number."""
    return {
        e["undone"]
        for e in records
        if e.get("action") == "restore" and isinstance(e.get("undone"), int | str)
    }


def is_undone(refs: set[int | str], number: int, key: str) -> bool:
    """Whether a marker names the entry at line `number` with key `key`; a numeric ref is best effort, as it was."""
    return key in refs or number in refs


class Logged(Protocol):
    """What the curation log needs of a record: a file and a handle (a memory or a synthesis)."""

    path: Path
    handle: str


def log_before(memory: Logged, action: str) -> None:
    """Append the file's whole current text to the `.curation-log` beside it, before an action changes the file."""
    entry = {
        "t": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "action": action,
        "handle": memory.handle,
        "before": memory.path.read_bytes().decode("utf-8"),
    }
    safe_io.append_text(
        memory.path.parent / CURATION_LOG, json.dumps(entry, ensure_ascii=False) + "\n"
    )


def _log_lines(memory: Logged) -> list[str] | None:
    try:
        return tail_lines(memory.path.parent / CURATION_LOG)
    except OSError:
        return None


def _parsed_log(lines: Sequence[str], handle: str) -> tuple[list[dict | None], int]:
    """The entries of the memory's handle, None for every other line, and the count of unreadable lines."""
    parsed: list[dict | None] = []
    skipped = 0
    for line in lines:
        entry = None
        if line.strip():
            try:
                entry = json.loads(line)
            except ValueError:
                skipped += 1
        parsed.append(entry if isinstance(entry, dict) and entry.get("handle") == handle else None)
    return parsed, skipped


def last_log_entry(memory: Logged) -> dict | None:
    """The newest `.curation-log` entry for the memory's handle that no restore has used yet, or None.

    Undo is a stack over an append-only log: a restore appends a marker naming the entry (by its `key`) it used.
    The entry returned gains `key` (a hash of its line, stable when the log grows or is cut), `line` (its number in
    the part read) and `skipped` (the unreadable lines of the log)."""
    lines = _log_lines(memory)
    if lines is None:
        return None
    parsed, skipped = _parsed_log(lines, memory.handle)
    undone = undone_refs(e for e in parsed if e)
    keys = entry_keys(lines)
    for number in range(len(parsed) - 1, -1, -1):
        entry = parsed[number]
        key = keys[number]
        if entry and isinstance(entry.get("before"), str) and not is_undone(undone, number, key):
            return {**entry, "key": key, "line": number, "skipped": skipped}
    return None


def restore(memory: Logged, entry: dict) -> None:
    """Put back the text a log entry holds, byte for byte, through a temporary file, then log that it was used."""
    safe_io.replace_file(memory.path, entry["before"].encode("utf-8"))
    safe_io.append_text(memory.path.parent / CURATION_LOG, undo_marker_line(memory.handle, entry))
