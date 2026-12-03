"""`settle`: apply, list and undo the verdicts of a settle run."""

from __future__ import annotations

import datetime
import json
import os
import sys
import time
from pathlib import Path
from typing import TYPE_CHECKING

import yaml

from memory_cli.commands import common
from memory_cli.commands.memory.pairs import _distinct_pair, _merge_pair, _supersede_pair
from memory_cli.core import write_lock
from memory_cli.memories import records
from memory_cli.settle import verdicts as settle_verdicts

if TYPE_CHECKING:
    import argparse
    from collections.abc import Callable

    from memory_cli.memories.lifetimes import Lifetimes


def _settle_actions(lifetimes: Lifetimes) -> settle_verdicts.Actions:
    def merge(keep: records.Memory, drop: records.Memory, today: datetime.date) -> list[str]:
        return _merge_pair(keep, drop, today, lifetimes)

    return settle_verdicts.Actions(merge, _supersede_pair, _distinct_pair)


def _settle_reason_ok(reason: str) -> bool:
    return (
        not common._refuse_secret([reason]) and common._check_terms([reason], "lesson", False) == 0
    )


def _settle_missing_folder(command: str) -> int:
    """The exit code of a settle subcommand when there is no global memories folder."""
    if command == "due":
        return 1
    if command in {"pending", "log"}:
        return 0
    print("mem: there is no global memories folder.", file=sys.stderr)
    return 2


def _settle_due(args: argparse.Namespace, folder: Path, today: datetime.date) -> int:
    count = settle_verdicts.due(folder, args.minutes, time.time(), today)
    if count is None:
        return 1
    print(count)
    return 0


def _settle_pending(args: argparse.Namespace, folder: Path, today: datetime.date) -> int:
    with settle_verdicts.locked(folder):
        state = settle_verdicts.load_state(folder)
        found = settle_verdicts.pending(
            records.load_memories(folder, "global"), state, today, tokenize=records.tokenize
        )
        settle_verdicts.offer(folder, state, found, time.time())
    if args.json:
        print(json.dumps(found, ensure_ascii=False, indent=1))
    else:
        for p in found:
            flagged = f"  flagged: {', '.join(p['flagged_words'])}" if p["flagged_words"] else ""
            print(
                f"pair {p['pair']}  newer: m:{p['newer']}{flagged}\n  m:{p['a']}\t{p['claim_a']}\n  "
                f"m:{p['b']}\t{p['claim_b']}"
            )
    return 0


def _settle_apply(args: argparse.Namespace, folder: Path, today: datetime.date) -> int:
    try:
        rows = json.loads(Path(args.verdicts).read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        print(f"mem: cannot read the verdicts: {exc}", file=sys.stderr)
        return 2
    try:
        with settle_verdicts.locked(folder), write_lock.held():  # the write lock is the innermost
            lines = settle_verdicts.apply_verdicts(
                folder,
                records.load_memories(folder, "global"),
                rows,
                today,
                time.time(),
                actions=_settle_actions(common.lifetimes_for(args, "global")),
                reason_ok=_settle_reason_ok,
                tokenize=records.tokenize,
            )
    except settle_verdicts.NoListing as exc:
        print("\n".join(exc.lines))
        print(f"mem: {exc}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    return 0


def _settle_log(args: argparse.Namespace, folder: Path, _today: datetime.date) -> int:
    out = settle_verdicts.listing(folder, args.all)
    if out:
        print("\n".join(out))
    return 0


def _settle_ack(_args: argparse.Namespace, folder: Path, _today: datetime.date) -> int:
    print(f"acknowledged {settle_verdicts.ack(folder)}")
    return 0


def _settle_undo(args: argparse.Namespace, folder: Path, today: datetime.date) -> int:
    try:
        with settle_verdicts.locked(folder), write_lock.held():
            print("\n".join(settle_verdicts.undo(folder, args.number, today)))
    except settle_verdicts.NothingToUndo as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 1
    return 0


_SETTLE_HANDLERS: dict[str, Callable[[argparse.Namespace, Path, datetime.date], int]] = {
    "due": _settle_due,
    "pending": _settle_pending,
    "apply": _settle_apply,
    "log": _settle_log,
    "ack": _settle_ack,
}  # any other subcommand is `undo`


@write_lock.exits_busy
def cmd_settle(args: argparse.Namespace) -> int:
    """`mem settle`: the engine side of settling new global memories (see settle.py)."""
    store = common._optional_store(args)
    folder = records.memories_root(os.environ, store)
    command = args.settle_command
    if folder is None or not folder.is_dir():
        return _settle_missing_folder(command)
    if common._read_only_store(store, folder.resolve()):
        print(common._READ_ONLY_MEMORIES, file=sys.stderr)
        return 2
    today = datetime.date.today()
    try:
        return _SETTLE_HANDLERS.get(command, _settle_undo)(args, folder, today)
    except (OSError, ValueError, yaml.YAMLError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
