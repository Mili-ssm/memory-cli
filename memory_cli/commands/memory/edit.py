"""`memory edit`: replace the claim, the context or the body of a memory."""

from __future__ import annotations

import datetime
import os
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

import yaml

from memory_cli.commands import common
from memory_cli.commands.memory.shared import (
    _approval,
    _check_short_claim,
    _check_short_topic,
    _memory_of,
    register_project,
)
from memory_cli.core import safe_io, write_lock
from memory_cli.memories import records
from memory_cli.settle import state as settle_state
from memory_cli.syntheses import edit as synthesis_edit

if TYPE_CHECKING:
    import argparse


def _undo_failed_edit(
    m: records.Memory, original: bytes, updating: bool, log: Path, log_before: bytes | None
) -> None:
    """Put a memory file and its curation log back as they were before an edit that failed."""
    if updating and m.path.read_bytes() != original:
        common._swap_file(m.path, original)
    if log_before is None:
        log.unlink(missing_ok=True)
    else:
        safe_io.replace_file(log, log_before)


def _reword_failed_conflicts(args: argparse.Namespace) -> bool:
    """True when `--reword-failed` comes with another change."""
    others = (args.claim, args.context, args.body_file, args.short, args.topic)
    flags = (args.no_load, args.load, args.index_only, args.reworded, args.user_read)
    return any(o is not None for o in others) or any(flags)


def _reword_failed(args: argparse.Namespace) -> int:
    """`mem memory edit <h> --reword-failed`: note the version the automatic rewording gave up on; nothing else changes."""
    if _reword_failed_conflicts(args):
        print(
            "mem: --reword-failed stands alone: it changes no other part of the lesson.",
            file=sys.stderr,
        )
        return 2
    found = _memory_of(args, [args.handle])
    if found is None:
        return 2
    m = found[0]
    versions = records.version_list(m)
    if not versions:
        print(f"mem: m:{m.handle} has no short form version to give up on.", file=sys.stderr)
        return 2
    log = m.path.parent / records.CURATION_LOG
    log_before = log.read_bytes() if log.exists() else None
    original = m.path.read_bytes()
    updating = False
    try:
        records.log_before(m, "edit")
        updating = True
        records.update(m, datetime.date.today(), reword_failed=versions[-1][0])
    except (
        OSError,
        ValueError,
        yaml.YAMLError,
    ) as exc:  # any failure leaves the memory and its log as they were
        _undo_failed_edit(m, original, updating, log, log_before)
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    print(f"m:{m.handle}\tedited reword failed")
    common.log_usage(
        common._optional_store(args),
        {"cmd": "memory", "action": "edit", "scope": m.scope, **_approval(args)},
    )
    return 0


@dataclass(frozen=True)
class _MemoryEditInputs:
    """What `mem memory edit` was asked to write, cleaned: whitespace folded, the body file read."""

    claim: str | None
    context: str | None
    body: str | None
    texts: list[str]


def _memory_edit_flags_refused(args: argparse.Namespace) -> int | None:
    """The exit code of an edit whose flags contradict each other or ask for nothing; None when they are fine."""
    if args.reworded and (not args.short or args.user_read):
        print(
            "mem: --reworded goes with a non-empty --short and without --user-read: it marks a model's rewording.",
            file=sys.stderr,
        )
        return 2
    asks = (args.claim, args.context, args.body_file, args.short, args.topic)
    if all(a is None for a in asks) and not args.no_load and not args.load and not args.index_only:
        raise common.UsageError(
            "memory edit needs --claim, --context, --body-file, --short, --topic, --no-load, --index-only or --load"
        )
    return None


def _memory_edit_inputs(args: argparse.Namespace) -> _MemoryEditInputs | int:
    """The cleaned texts of an edit, or the exit code of the refusal (empty claim, bad short form, secret)."""
    claim = " ".join(args.claim.split()) if args.claim is not None else None
    context = " ".join(args.context.split()) if args.context is not None else None
    try:
        body = common._read_body(args.body_file) if args.body_file else None
    except common.NewNoteError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    if claim is not None and not claim:
        print("mem: the claim is empty.", file=sys.stderr)
        return 2
    if (refused := _check_short_topic(args)) is not None:
        return refused
    texts = [t for t in (claim, context, body, args.short) if t]
    if common._refuse_secret(texts):
        return 4
    return _MemoryEditInputs(claim, context, body, texts)


def _memory_edit_target(args: argparse.Namespace, edit: _MemoryEditInputs) -> records.Memory | int:
    """The memory to edit, or the exit code of the refusal (unknown, not active, bad short form, forbidden terms)."""
    found = _memory_of(args, [args.handle])
    if found is None:
        return 2
    m = found[0]
    if m.status != "active":
        print(
            f"mem: m:{m.handle} is {m.status}: run mem restore m:{m.handle} to bring it back before editing it.",
            file=sys.stderr,
        )
        return 2
    if (
        refused := _check_short_claim(args, edit.claim if edit.claim is not None else m.claim)
    ) is not None:
        return refused
    if (
        m.scope == "global"
        and edit.texts
        and (
            refused := common._check_terms(
                edit.texts, m.kind, getattr(args, "owner_approved", False)
            )
        )
    ):
        return refused
    return m


def _memory_edit_wording(
    args: argparse.Namespace,
    m: records.Memory,
    edit: _MemoryEditInputs,
    changes: dict[str, Any],
    what: list[str],
) -> None:
    """Add the claim, context and body changes to `changes`, refusing a shrink the guard stops."""
    if edit.claim is not None:
        if not args.shrink:
            synthesis_edit._guard_shrink(m.claim, edit.claim, sentences=False)
        changes["claim"] = edit.claim
        what.append("claim")
    if edit.context is not None:
        changes["context"] = edit.context or None
        what.append("context")
    if edit.body is not None:
        if not args.shrink:
            synthesis_edit._guard_shrink(m.body.strip("\n"), edit.body.strip("\n"))
        changes["body"] = edit.body
        what.append("body")


def _memory_edit_short(
    args: argparse.Namespace,
    m: records.Memory,
    claim: str | None,
    changes: dict[str, Any],
    what: list[str],
) -> bool:
    """Add the short form change to `changes`; True when a new claim removed the old short form."""
    if args.short is not None:
        changes["short"] = args.short or None
        changes["short_by"] = "model" if args.short and not args.user_read else None
        if args.reworded:
            changes["reworded"] = datetime.date.today()
        what.append("short")
    elif claim is not None and claim != m.claim and (m.short or m.short_by):
        changes["short"] = None  # a short form never outlives the claim it was drawn from
        changes["short_by"] = None
        if m.short:
            what.append("short removed")
            return True
    return False


def _memory_edit_topic_load(
    args: argparse.Namespace, changes: dict[str, Any], what: list[str]
) -> None:
    """Add the topic and load changes to `changes`."""
    if args.topic is not None:
        changes["topic"] = args.topic or None
        what.append("topic")
    if args.no_load:
        changes["load"] = "no"
        what.append("load")
    elif args.index_only:
        changes["load"] = "index"
        what.append("load")
    elif args.load:
        changes["load"] = None
        what.append("load")


def _memory_edit_commit(
    m: records.Memory,
    changes: dict[str, Any],
    original: bytes,
    log: Path,
    log_before: bytes | None,
) -> None:
    """Write `changes` with undo: refused when the file changed since `original`, and any failure restores it."""
    updating = False
    try:
        records.log_before(m, "edit")
        if m.path.read_bytes() != original:
            raise ValueError(
                f"{m.path.name} changed since it was read, so nothing was written: run the command again"
            )
        updating = True
        records.update(m, datetime.date.today(), **changes)
    except BaseException:  # any failure leaves the memory and its log as they were
        _undo_failed_edit(m, original, updating, log, log_before)
        raise


def _memory_edit_write(
    args: argparse.Namespace,
    m: records.Memory,
    edit: _MemoryEditInputs,
    log: Path,
    log_before: bytes | None,
) -> tuple[list[str], bool]:
    """Write an edit; the parts it changed, and whether a new claim removed the short form."""
    original = m.path.read_bytes()
    what: list[str] = []
    changes: dict[str, Any] = {}
    _memory_edit_wording(args, m, edit, changes, what)
    short_removed = _memory_edit_short(args, m, edit.claim, changes, what)
    _memory_edit_topic_load(args, changes, what)
    _memory_edit_commit(m, changes, original, log, log_before)
    return what, short_removed


def _memory_edit_finish(
    args: argparse.Namespace, m: records.Memory, what: list[str], short_removed: bool
) -> None:
    """Report an edit that was written: register the project, print the result, log the use."""
    if m.scope == "project":
        register_project(records.project_root(Path.cwd(), os.environ))
    if short_removed:
        print(
            "mem: the short form was removed with the old claim: write a new one with --short",
            file=sys.stderr,
        )
    print(f"m:{m.handle}\tedited {', '.join(what)}")
    common.log_usage(
        common._optional_store(args),
        {"cmd": "memory", "action": "edit", "scope": m.scope, **_approval(args)},
    )
    if m.scope == "global" and m.origin != "pipeline":
        settle_state.maybe_start(
            m.path.parent,
            common._optional_store(args),
            os.environ,
            time.time(),
            datetime.date.today(),
        )


@write_lock.locked
def cmd_memory(args: argparse.Namespace) -> int:
    """`mem memory edit`: the claim, context or body of a memory, through the guard, with undo."""
    if args.reword_failed:
        return _reword_failed(args)
    if (refused := _memory_edit_flags_refused(args)) is not None:
        return refused
    edit = _memory_edit_inputs(args)
    if isinstance(edit, int):
        return edit
    m = _memory_edit_target(args, edit)
    if isinstance(m, int):
        return m
    log = m.path.parent / records.CURATION_LOG
    log_before = log.read_bytes() if log.exists() else None
    try:
        what, short_removed = _memory_edit_write(args, m, edit, log, log_before)
    except (OSError, ValueError, yaml.YAMLError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    _memory_edit_finish(args, m, what, short_removed)
    return 0
