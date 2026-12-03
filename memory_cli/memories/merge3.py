"""Three-way merge of one memory file against the version both sides started from: text in, text out.

Used by the store's git merge driver. A conflict is None; nothing here raises for bad input. "Changed" on a side
means different from the base value; with no base (both sides added the file) the base is empty."""

from __future__ import annotations

import datetime
from dataclasses import replace
from pathlib import Path

import yaml

from memory_cli.memories.model import Memory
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
    values = [1 if v is _ABSENT else v for v in (b, o, t)]
    if any(isinstance(v, bool) or not isinstance(v, int) for v in values):
        raise _ConflictError
    base, ours, theirs = values
    return max(ours, theirs) if b is _ABSENT else base + (ours - base) + (theirs - base)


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
    for key in dict.fromkeys([*ours, *theirs]):
        b, o, t = (side.get(key, _ABSENT) for side in (base, ours, theirs))
        value = _merge_value(key, b, o, t, edited)
        if value is not _ABSENT and value is not None:
            merged[key] = value
    return merged


def _merge_body(base: str, ours: str, theirs: str) -> str:
    """Scalar rule, except that two bodies which both grew from the base keep both additions, ours' first."""
    found = _changed_side(base, ours, theirs)
    if isinstance(found, str):
        return found
    if ours.startswith(base) and theirs.startswith(base):
        mine, others = ours[len(base) :], theirs[len(base) :]
        return base + (mine if mine.endswith("\n") else mine + "\n") + others
    raise _ConflictError


def _dump(meta: dict) -> dict:
    """The frontmatter in the order `write._render` writes it, unknown keys after the known ones; as there, a
    known key with an empty value is left out (`observed` and `status` always stay) and dates are ISO strings."""
    known = (*_LEADING, *_RENDER_ORDER)
    out: dict = {}
    for key in known:
        value = meta.get(key)
        if (key in _LEADING or value or key in _RENDER_ALWAYS) and (
            key in meta or key in _RENDER_ALWAYS
        ):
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


def _without_end_date_when_established(text: str, today: datetime.date) -> str:
    """The derived field: a transcript record the union of sessions establishes loses its end date, as a local
    sighting would (`standing_changes`). Only that change is applied; the scope of the file is not known here,
    so a record with a `released` date or a `triage` counts as global and the rest as project."""
    meta, body = _split(text)
    try:
        record = _parse_text(
            replace(
                _NO_MEMORY, scope="global" if "released" in meta or "triage" in meta else "project"
            ),
            text,
        )
    except ValueError:
        return text  # an invalid record is the writer's business, not the merge's
    if "valid_until" in meta and standing_changes(None, record, today)["valid_until"] is None:
        del meta["valid_until"]
        return _render_text(meta, body)
    return text


def merge_texts(base: str | None, ours: str, theirs: str, today: datetime.date) -> str | None:
    """The text of the memory file that joins `ours` and `theirs`, which both grew from `base` (None: both sides
    added the file); None for a conflict, including a side whose frontmatter cannot be read."""
    if ours == theirs and (base is None or ours == base):
        return ours  # two equal edits of a base still add up (`observed`), so they go through the rules
    if base is not None and theirs == base:
        return ours
    if base is not None and ours == base:
        return theirs
    try:
        return _merge_parsed(base, ours, theirs, today)
    except (_ConflictError, ValueError, TypeError, yaml.YAMLError):
        return None


def _merge_parsed(base: str | None, ours: str, theirs: str, today: datetime.date) -> str:
    base_meta, base_body = _split(base) if base is not None else ({}, "")
    our_meta, our_body = _split(ours)
    their_meta, their_body = _split(theirs)
    edited = (base is None or ours != base, base is None or theirs != base)
    meta = _merge_meta(base_meta, our_meta, their_meta, edited)
    body = _merge_body(base_body, our_body, their_body)
    return _without_end_date_when_established(_render_text(meta, body), today)
