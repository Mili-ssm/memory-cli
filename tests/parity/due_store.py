"""Deterministic stores for the due counts parity check (Task 10d2 of the Rust port plan).

`nofill_store` writes one lesson for every branch of `corroborate.decide.fill_wont_write` and the fill attempts that
decide them; `write_json` writes the state files (`curated.json`, `curated-items.json`, `fill-attempts.json`) and
`attempts_for` builds the attempts entries of one folder's lessons. Fixed dates, invented text.
"""

from __future__ import annotations

import hashlib
import json
from typing import TYPE_CHECKING

from parity import rules_store

if TYPE_CHECKING:
    from collections.abc import Mapping
    from pathlib import Path

PROJECT_LESSONS = {
    # handle -> (fields, attempt count on the present claim or None)
    "p-plain": ({}, None),
    "p-gave-up": ({}, 2),
    "p-under": ({}, 1),
    "p-strong": ({"weight": "strong"}, None),
    "p-strong-confirmed": ({"weight": "strong", "owner_confirmed": rules_store.day(-5)}, None),
    "p-confirmed": ({"owner_confirmed": rules_store.day(-5)}, None),
    "p-valid-short": ({"short": "A valid short form", "weight": "strong"}, 2),
    "p-pending": ({"triage": "pending", "triage_reason": "a reason"}, 2),
    "p-index": ({"load": "index"}, 2),
    "p-not-loaded": ({"load": "no"}, 2),
}
GLOBAL_LESSONS = {
    "g-plain": ({}, None),
    "g-gave-up": ({}, 2),
    "g-three": ({}, 3),
    "g-under": ({}, 1),
    "g-stale-digest": ({}, "stale"),
    "g-bool": ({}, True),
    "g-false": ({}, False),
    "g-null": ({}, "null"),
    "g-negative": ({}, -5),
    "g-stale-high": ({}, "stale-high"),
    "g-float": ({}, 2.0),
    "g-text": ({}, "2"),
    "g-no-count": ({}, "none"),
    "g-entry-list": ({}, "list"),
    "g-valid-short": ({"short": "A valid short form"}, 2),
    "g-bad-short": ({"short": "two\nlines"}, 2),
    "g-padded-short": ({"short": " padded "}, 2),
    "g-long-short": ({"short": "x" * 121}, 2),
    "g-pending": ({"triage": "pending", "triage_reason": "a reason"}, 2),
    "g-index": ({"load": "index"}, 2),
    "g-web": ({"origin": "web"}, 2),
    "g-strong": ({"weight": "strong"}, None),
    "g-accents": ({}, 2),
}


def digest_of(claim: str) -> str:
    return hashlib.sha256(claim.encode("utf-8")).hexdigest()


def claim_of(handle: str) -> str:
    return f"Claim of {handle} about unrelated things {handle[::-1]}" + (
        " café ñandú" if handle == "g-accents" else ""
    )


def entry(claim: str, count: object) -> object:
    """The attempts entry a `count` stands for: a number on the claim, or one of the malformed shapes."""
    if count == "list":
        return [2]
    if count == "null":
        return {"digest": digest_of(claim), "count": None}
    if count == "stale-high":
        return {"digest": digest_of(claim + " older"), "count": 9}
    if count == "none":
        return {"digest": digest_of(claim)}
    if count == "stale":
        return {"digest": digest_of(claim + " older"), "count": 2}
    return {"digest": digest_of(claim), "count": count}


def _write(folder: Path, handle: str, fields: dict, *, sessions: int | None = None) -> None:
    extra = {k: v for k, v in fields.items() if k != "short"}
    rules_store.write(
        folder,
        handle,
        **rules_store.lesson(claim_of(handle), fields.get("short"), sessions=sessions, **extra),
    )


def nofill_store(project: Path, global_: Path) -> None:
    """Write the lessons into `project` and `global_` (memory folders)."""
    for handle, (fields, _) in PROJECT_LESSONS.items():
        _write(project, handle, fields, sessions=4)
    for handle, (fields, _) in GLOBAL_LESSONS.items():
        _write(global_, handle, fields)


def attempts_for(handles: Mapping[str, tuple[dict, object]], prefix: str) -> dict[str, object]:
    """`lessons` of `fill-attempts.json`: `<prefix>:<handle>` -> entry for each handle with a count."""
    return {
        f"{prefix}:{handle}": entry(claim_of(handle), count)
        for handle, (_, count) in handles.items()
        if count is not None
    }


def write_json(path: Path, content: object) -> None:
    """A state file: JSON text, or raw text written as it is."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content if isinstance(content, str) else json.dumps(content), encoding="utf-8")
