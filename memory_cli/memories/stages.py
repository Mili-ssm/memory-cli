"""The stage of a memory (live, cold or forgotten), computed when it is read from its status, its end date, today
and the lifetimes in force. Nothing is written when a memory changes stage: a settings change moves it at once."""

from __future__ import annotations

from typing import TYPE_CHECKING, Literal

if TYPE_CHECKING:
    import datetime

    from memory_cli.memories.lifetimes import Lifetimes
    from memory_cli.memories.model import Memory

Stage = Literal["live", "cold", "forgotten"]


def stage(memory: Memory, today: datetime.date, lifetimes: Lifetimes) -> Stage | None:
    """`live`: active, no end date or one not past. `cold`: active, ended at most `forget_after` days ago (for
    ever when `forget_after` is none). `forgotten`: ended longer ago, or status `forgotten`. None for an
    unreadable, refuted or superseded record."""
    if memory.error is not None:
        return None
    if memory.status == "forgotten":
        return "forgotten"
    if memory.status != "active":
        return None
    if memory.valid_until is None or memory.valid_until >= today:
        return "live"
    limit = lifetimes.of("forget_after")
    return "cold" if limit is None or (today - memory.valid_until).days <= limit else "forgotten"
