"""The check of a compaction summary behind `mem compact-log` and `mem hook post-compact`: the handoff mismatch
lines to print, and one log line of counts and flags. Light on purpose: the hook loads it without the commands."""

from __future__ import annotations

import re
import time
from typing import TYPE_CHECKING, Any

from memory_cli.core import hook_log
from memory_cli.session import handoff

if TYPE_CHECKING:
    from collections.abc import Mapping
    from pathlib import Path

PARSE_LIMIT = 1_000_000
OUT_LIMIT = 300
_SESSION_ID = re.compile(r"[A-Za-z0-9_-]{1,64}")


def _entry(
    data: dict[str, Any], summary: str, found: dict[str, str], lines: list[str], started: float
) -> dict[str, Any]:
    """The hook log line of a compaction: counts and flags only."""
    text = summary[:PARSE_LIMIT]
    trigger, session = data.get("trigger"), data.get("session_id")
    return {
        "hook": "post-compact",
        "trigger": trigger if isinstance(trigger, str) and trigger in {"manual", "auto"} else None,
        "session": session if isinstance(session, str) and _SESSION_ID.fullmatch(session) else None,
        "chars": len(summary),
        "marker": handoff.has_marker(text),
        "handoff": [f for f in handoff.FIELDS if f in found],
        "plan_named": handoff.names_plan(found.get("plan", "")),
        "unrecorded": handoff.unrecorded(text),
        "mismatches": len(lines),
        "ms": int((time.monotonic() - started) * 1000),
    }


def _nudge(items: int) -> str:
    noun = "1 item" if items == 1 else f"{items} items"
    return f'The summary lists {noun} marked "not yet recorded": record each with mem remember before you continue.'


def check(
    data: dict[str, Any], env: Mapping[str, str], cwd: Path, started: float, *, log: bool
) -> str:
    """The text to print (empty for none) for the hook JSON `data`; with `log` also appends the log line to the
    data folder `env` locates. Empty without a `compact_summary` string."""
    summary = data.get("compact_summary")
    if not isinstance(summary, str):
        return ""
    text = summary[:PARSE_LIMIT]
    found = handoff.parse(text)
    lines = handoff.mismatches(found, cwd)
    items = handoff.unrecorded(text)
    out = [_nudge(items), *lines] if items else lines
    if log:
        hook_log.append(_entry(data, summary, found, lines, started), env)
    return "\n".join(out)[:OUT_LIMIT] if out else ""
