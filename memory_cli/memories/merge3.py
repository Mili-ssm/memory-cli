"""Three-way merge of one memory file against the version both sides started from: text in, text out.

Used by the store's git merge driver. A conflict is None; nothing here raises for bad input. "Changed" on a side
means different from the base value; with no base (both sides added the file) the base is empty."""

from __future__ import annotations

import datetime
from dataclasses import replace
from pathlib import Path

import yaml

from memory_cli.memories.model import MANUAL, Memory
from memory_cli.memories.parse import _date, _parse_text, _split
from memory_cli.memories.sightings import merged_log, standing_changes
from memory_cli.memories.write import _RENDER_ALWAYS, _RENDER_ORDER

_ABSENT = object()
_CLASH = object()
_COUNTER = "observed"
_SET_KEYS = ("sources", "log", "distinct_from", "versions")
_EARLIER = ("created",)
_LATER = (
    "last_observed",
    "reviewed",
    "reworded",
    "reword_failed",
    "owner_confirmed",
    "refuted",
    "released",
)
_DATE_KEYS = (*_EARLIER, *_LATER, "valid_until")
_LEADING = ("kind", "claim")
_NO_MEMORY = Memory(
    "project", Path(), "", "lesson", "", None, 1, "active", None, None, [], "", None
)


class _ConflictError(Exception):
    """Two sides changed one thing in ways no rule can join."""


def _date_of(value, name: str) -> datetime.date | None:
    return None if value is _ABSENT else _date(value, name)


def _counter(b, o, t) -> int:
    """The count only grows from its base: a side that lost the key or went below the base is a conflict."""
    if b is not _ABSENT and (o is _ABSENT or t is _ABSENT):
        raise _ConflictError
    values = [1 if v is _ABSENT else v for v in (b, o, t)]
    if any(isinstance(v, bool) or not isinstance(v, int) for v in values):
        raise _ConflictError
    base, ours, theirs = values
    if b is _ABSENT:
        return max(ours, theirs)
    if ours < base or theirs < base:
        raise _ConflictError
    return base + (ours - base) + (theirs - base)


def _as_list(value) -> list:
    if value is _ABSENT or value is None:
        return []
    if not isinstance(value, list) or not all(isinstance(e, str) for e in value):
        raise _ConflictError
    return value


def _set_merge(b, o, t) -> list[str]:
    """Ours' entries that theirs did not remove, then theirs' entries that are new."""
    base, ours, theirs = _as_list(b), _as_list(o), _as_list(t)
    kept = [e for e in ours if e not in base or e in theirs]
    added = [e for e in theirs if e not in base and e not in ours]
    return list(dict.fromkeys([*kept, *added]))


def _list_of(key: str, b, o, t) -> list[str]:
    merged = _set_merge(b, o, t)
    if key == "log":
        return merged_log(replace(_NO_MEMORY, log=merged), _NO_MEMORY)
    if key == "versions":
        return sorted(merged, key=lambda e: e[:10])
    return merged


def _later_or_earlier(key: str, o, t):
    found = [d for d in (_date_of(o, key), _date_of(t, key)) if d is not None]
    if not found:
        return _ABSENT
    return min(found) if key in _EARLIER else max(found)


def _changed_side(b, o, t):
    """The value of the side that changed from `b`; `_CLASH` when both changed to different values."""
    if o == b:
        return t
    if t == b:
        return o
    return o if o == t else _CLASH


def _valid_until(b, o, t):
    base, ours, theirs = (_date_of(v, "valid_until") for v in (b, o, t))
    found = _changed_side(base, ours, theirs)
    if found is not _CLASH:
        return found
    return None if ours is None or theirs is None else max(ours, theirs)


def _marked(meta: dict) -> bool:
    mark = meta.get("valid_until_set")
    if mark is not None and mark != MANUAL:
        raise _ConflictError  # the parser would refuse it
    return mark == MANUAL


def _manual_choices(base: dict, ours: dict, theirs: dict) -> tuple[bool, bool, bool]:
    """(merged mark, ours chose the end, theirs chose the end). A side chose the end when it carries the mark and
    either the base did not or the date moved: a side that only renewed (or observed) did not, so its automatic
    date never beats a date or a "no date" chosen by hand (D8). A mark the base had and one side removed
    (`--for default`) stays removed unless the other side chose a date meanwhile."""
    base_marked = _marked(base)
    base_date = _date_of(base.get("valid_until", _ABSENT), "valid_until")
    marked = (_marked(ours), _marked(theirs))
    chose = [
        is_marked
        and (
            not base_marked
            or _date_of(side.get("valid_until", _ABSENT), "valid_until") != base_date
        )
        for is_marked, side in zip(marked, (ours, theirs), strict=True)
    ]
    return any(chose) or all(marked), chose[0], chose[1]


def _manual_end(b, o, t, chose: tuple[bool, bool]):
    """The merged `valid_until` when some side chose the end by hand: the side that did, else (both did) the
    ordinary rule, which lets a cleared date win and otherwise takes the later one."""
    if all(chose):
        return _valid_until(b, o, t)
    return _date_of(o if chose[0] else t, "valid_until")


def _scalar(b, o, t):
    found = _changed_side(b, o, t)
    if found is _CLASH:
        raise _ConflictError
    return found


def _status(b, o, t, ours_edited: bool, theirs_edited: bool):
    """Leaving `active` is taken only when the other side is byte-equal to the base: the other side's evidence
    belongs on the record that replaced this one."""
    base, ours, theirs = ("active" if v is _ABSENT else v for v in (b, o, t))
    if ours == theirs:
        return ours
    if base not in {ours, theirs}:
        raise _ConflictError
    ours_moved = ours != base
    if base == "active" and (theirs_edited if ours_moved else ours_edited):
        raise _ConflictError
    return ours if ours_moved else theirs


def _merge_value(key: str, b, o, t, edited: tuple[bool, bool]):
    if key == _COUNTER:
        return _counter(b, o, t)
    if key == "status":
        return _status(b, o, t, *edited)
    if key == "valid_until":
        return _valid_until(b, o, t)
    if key in _SET_KEYS:
        return _list_of(key, b, o, t)
    if key in _EARLIER or key in _LATER:
        return _later_or_earlier(key, o, t)
    return _scalar(b, o, t)


def _merge_meta(base: dict, ours: dict, theirs: dict, edited: tuple[bool, bool]) -> dict:
    """The merged frontmatter; `edited` says whether ours and theirs differ from the base text. An empty `base`
    is the no-base case: every key reads as absent there."""
    merged: dict = {}
    mark, *picked = _manual_choices(base, ours, theirs)
    chose = (picked[0], picked[1])
    for key in dict.fromkeys([*ours, *theirs]):
        b, o, t = (side.get(key, _ABSENT) for side in (base, ours, theirs))
        if key == "valid_until_set":
            value = MANUAL if mark else None
        elif key == "valid_until" and any(chose):
            value = _manual_end(b, o, t, chose)
        else:
            value = _merge_value(key, b, o, t, edited)
        if value is _ABSENT or (value is None and not (o is None and t is None)):
            continue
        merged[key] = (
            value  # a null both sides carry stays (an unknown key; a known one is left out by `_dump`)
        )
    return merged


def _merge_body(base: str | None, ours: str, theirs: str) -> str:
    """Scalar rule, except that two bodies which both grew from a base body (empty, or ending with a newline) keep
    both additions, ours' first. Without a base (both sides added the file) two different bodies are a conflict."""
    found = _changed_side(base or "", ours, theirs)
    if isinstance(found, str):
        return found
    if (
        base is not None
        and (not base or base.endswith("\n"))
        and ours.startswith(base)
        and theirs.startswith(base)
    ):
        mine, others = ours[len(base) :], theirs[len(base) :]
        if others.startswith(mine):  # theirs holds ours' addition already: joining would repeat it
            return theirs
        if mine.startswith(others):
            return ours
        return base + (mine if mine.endswith("\n") else mine + "\n") + others
    raise _ConflictError


def _dump(meta: dict) -> dict:
    """The frontmatter in the order `write._render` writes it, unknown keys after the known ones; as there, a
    known key with an empty value is left out (`observed` and `status` stay when present) and dates are ISO
    strings. A key neither side had is not written."""
    known = (*_LEADING, *_RENDER_ORDER)
    out: dict = {}
    for key in known:
        value = meta.get(key)
        if key in meta and (key in _LEADING or value or key in _RENDER_ALWAYS):
            out[key] = value.isoformat() if isinstance(value, datetime.date) else value
    for key, value in meta.items():
        if key not in known:
            out[key] = value.isoformat() if key in _DATE_KEYS else value
    return out


def _render_text(meta: dict, body: str) -> str:
    head = yaml.safe_dump(
        _dump(meta), sort_keys=False, allow_unicode=True, default_flow_style=False, width=10**6
    )
    return f"---\n{head}---\n{body}"


def _without_end_date_when_established(
    meta: dict, body: str, record: Memory, today: datetime.date
) -> str:
    """The derived field: a transcript record the union of sessions establishes loses its end date, as a local
    sighting would (`standing_changes`). Only that change is applied: `released` and `triage` would overwrite the
    merged values of a record the other side already released or triaged."""
    changes = standing_changes(None, record, today)  # a marked record has no change to its date
    if "valid_until" in meta and "valid_until" in changes and changes["valid_until"] is None:
        del meta["valid_until"]
    return _render_text(meta, body)


def _check_readable(texts: list[str | None]) -> None:
    """Every side given must read, or a shortcut would return a broken file; CRLF is not normalized."""
    for text in texts:
        if text is not None:
            if "\r\n" in text:
                raise _ConflictError
            _split(text)


def merge_texts(
    base: str | None, ours: str, theirs: str, today: datetime.date, scope: str = "global"
) -> str | None:
    """The text of the memory file that joins `ours` and `theirs`, which both grew from `base` (None: both sides
    added the file); `scope` is the record's scope ("global" or "project"). None for a conflict: a side that
    cannot be read, a side with CRLF line endings (no normalization), or a result the parser would reject.

    Order: byte-equal sides return `ours` as it is (git never calls the driver for two equal blobs); every side
    must parse; a side byte-equal to the base returns the other as it is; then the rules."""
    if ours == theirs:
        return ours
    try:
        _check_readable([base, ours, theirs])
        if base is not None and theirs == base:
            return ours
        if base is not None and ours == base:
            return theirs
        return _merge_parsed(base, ours, theirs, today, scope)
    except (_ConflictError, ValueError, TypeError, yaml.YAMLError):
        return None


def _merge_parsed(
    base: str | None, ours: str, theirs: str, today: datetime.date, scope: str
) -> str:
    base_meta, base_body = _split(base) if base is not None else ({}, None)
    our_meta, our_body = _split(ours)
    their_meta, their_body = _split(theirs)
    edited = (base is None or ours != base, base is None or theirs != base)
    meta = _merge_meta(base_meta, our_meta, their_meta, edited)
    body = _merge_body(base_body, our_body, their_body)
    text = _render_text(meta, body)
    record = _parse_text(
        replace(_NO_MEMORY, scope=scope), text
    )  # ValueError: the writer would refuse it
    return _without_end_date_when_established(meta, body, record, today)
