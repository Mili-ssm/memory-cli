"""What `mem-integrate` remembers between and within runs: the done list and the record of each run.

Both live in a state folder: `done.json` (`{note handle: digest}`) and `<run id>/record.json`. A file that is
missing or unreadable reads as empty, so a damaged state costs a repeated check, never a failed run.
"""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass, field, fields
from typing import TYPE_CHECKING

from memory_cli.core import safe_io

if TYPE_CHECKING:
    from pathlib import Path

type Done = dict[str, str]

DONE_FILE = "done.json"
RECORD_FILE = "record.json"
INTENT_FILE = "intent.json"
STATE_MODE = 0o600


@dataclass
class GroupRecord:
    """One group a command wrote: the files it changed (`s:<handle>` for a synthesis, a note handle for a note)."""

    handles: list[str]
    group_id: str
    kind: str  # `integrate` today
    undone: bool = False


@dataclass
class RunRecord:
    run_id: str
    started: str
    groups: list[GroupRecord] = field(default_factory=list)
    cost: float = 0.0
    failures: list[str] = field(default_factory=list)


@dataclass
class Intent:
    """An apply about to run: its reserved group, the synthesis, the notes (handle, digest) and the run."""

    group: str
    synthesis: str
    notes: list[dict[str, str]]
    run_id: str


class IntentError(Exception):
    """The intent file exists but is not a valid intent."""


def _write_json(path: Path, data: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    safe_io.replace_file(path, json.dumps(data, indent=2).encode("utf-8"), mode=STATE_MODE)


def _read_json(path: Path) -> object:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def read_done(folder: Path) -> Done:
    data = _read_json(folder / DONE_FILE)
    if not isinstance(data, dict):
        return {}
    return {k: v for k, v in data.items() if isinstance(k, str) and isinstance(v, str)}


def write_done(folder: Path, done: Done) -> None:
    _write_json(folder / DONE_FILE, done)


def is_done(done: Done, handle: str, digest: str) -> bool:
    """True when the note was handled at exactly this digest; an edited note is offered again."""
    return done.get(handle) == digest


def mark_done(folder: Path, handle: str, digest: str) -> None:
    done = read_done(folder)
    done[handle] = digest
    write_done(folder, done)


def write_record(folder: Path, record: RunRecord) -> None:
    """Rewrite the run's record; the runner calls it after every applied command."""
    _write_json(folder / record.run_id / RECORD_FILE, asdict(record))


def _known[T](cls: type[T], data: dict) -> dict:
    """`data` without the keys `cls` does not have: a record written by a newer version still reads."""
    names = {f.name for f in fields(cls)}  # type: ignore[arg-type]
    return {k: v for k, v in data.items() if k in names}


def read_record(folder: Path, run_id: str) -> RunRecord | None:
    data = _read_json(folder / run_id / RECORD_FILE)
    if not isinstance(data, dict):
        return None
    try:
        groups = [GroupRecord(**_known(GroupRecord, g)) for g in data.pop("groups", [])]
        return RunRecord(**_known(RunRecord, data), groups=groups)
    except (TypeError, AttributeError):
        return None


def last_run_id(folder: Path) -> str | None:
    """The newest run in the state folder that has a record (run ids start with their start time)."""
    try:
        runs = [p.name for p in folder.iterdir() if (p / RECORD_FILE).is_file()]
    except OSError:
        return None
    return max(runs, default=None)


def write_intent(folder: Path, intent: Intent) -> None:
    """Writes the intent; an existing one is never overwritten (`IntentError`): it is the only record of its apply."""
    if (folder / INTENT_FILE).exists():
        raise IntentError("an unresolved intent file exists")
    _write_json(folder / INTENT_FILE, asdict(intent))


def read_intent(folder: Path) -> Intent | None:
    """The pending intent; None when there is none, `IntentError` when the file is not a valid intent."""
    path = folder / INTENT_FILE
    if not path.exists():
        return None
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        notes = data["notes"]
        ok = (
            isinstance(data, dict)
            and all(isinstance(data[k], str) for k in ("group", "synthesis", "run_id"))
            and isinstance(notes, list)
            and all(
                isinstance(n, dict)
                and isinstance(n.get("handle"), str)
                and isinstance(n.get("digest"), str)
                for n in notes
            )
        )
    except (OSError, ValueError, KeyError, TypeError) as exc:
        raise IntentError(str(exc)) from exc
    if not ok:
        raise IntentError("unexpected shape")
    return Intent(data["group"], data["synthesis"], notes, data["run_id"])


def delete_intent(folder: Path) -> None:
    (folder / INTENT_FILE).unlink(missing_ok=True)
