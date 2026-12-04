"""`restore`, `move` and `promote`: put back an earlier text, move a project memory, draft a global one."""

from __future__ import annotations

import datetime
import json
import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING, Any

import yaml

from memory_cli.commands import common
from memory_cli.commands.memory.shared import (
    _act,
    _memory_of,
    _memory_refused,
    _memory_scopes,
    _moved_refused,
    _writable_store,
    register_project,
)
from memory_cli.core import safe_io, write_lock
from memory_cli.memories import journal, move, records
from memory_cli.notes import index as index_files
from memory_cli.notes import links as link_rules
from memory_cli.notes import note as note_files
from memory_cli.syntheses import document

if TYPE_CHECKING:
    import argparse


def parser_add_move(sub: Any) -> None:
    move_parser = sub.add_parser(
        "move", help="move a project memory to the parent project or a child project"
    )
    move_parser.add_argument("handle", metavar="m:HANDLE")
    move_parser.add_argument(
        "--to",
        required=True,
        metavar="parent|CHILD_PATH",
        help="the nearest parent project, or a registered child project by its path from here",
    )
    move_parser.set_defaults(func=cmd_move)


def _synthesis_ref_path(root: Path, ref: str) -> tuple[str, Path] | None:
    """The handle and file of the synthesis `ref` names; None when it names no synthesis (or a section of one)."""
    handle, section = document.split_ref(ref)
    path = document.path_of(root / document.SYNTHESES_DIR, handle)
    if section is not None or path is None or not path.is_file():
        return None
    return handle, path


def _synthesis_newest_group(root: Path, rel: str, path: Path, entry: dict | None) -> dict | None:
    """The logged group action (rename or remove) that is the newest change to a synthesis; None when its own entry is."""
    group = records.last_log_entry(
        _StoreLog(root / "note", rel)
    )  # a rename or remove logs its files as a group
    if (
        group is not None
        and group.get("group")
        and (entry is None or common._sha(path.read_bytes()) == group.get("after"))
    ):
        # the file is as the group's action left it (or has no own entry): the group is the newest change; when
        # the file differs, a change came after the group and its own entry is the one to undo
        return group
    return None


def _restore_logged_text(syn: document.Synthesis, entry: dict) -> bool:
    """Put back the text before the logged change; False, with the error printed, when the file cannot be written."""
    if entry["skipped"]:
        print(
            f"mem: skipped {entry['skipped']} unreadable lines in the curation log", file=sys.stderr
        )
    try:
        records.restore(syn, entry)
    except OSError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return False
    return True


def _restore_synthesis(args: argparse.Namespace) -> int:
    root = _writable_store(args, "restore")
    if root is None:
        return 2
    located = _synthesis_ref_path(root, args.handle)
    if located is None:
        print(f"mem: no synthesis named {args.handle}", file=sys.stderr)
        return 2
    handle, path = located
    syn = document.Synthesis(path, handle)
    entry = records.last_log_entry(syn)
    rel = f"{document.SYNTHESES_DIR}/{path.name}"
    group = _synthesis_newest_group(root, rel, path, entry)
    if group is not None:
        return _restore_group(root, rel, group, f"s:{handle}")
    if entry is None:
        print(f"mem: no logged text for s:{handle}: nothing to restore", file=sys.stderr)
        return 2
    if not _restore_logged_text(syn, entry):
        return 2
    print(f"s:{handle}\trestored to before {entry.get('action')} of {str(entry.get('t'))[:10]}")
    common.log_usage(root, {"cmd": "restore", "scope": "synthesis"})
    return 0


@dataclass
class _StoreLog:
    """A note's entry in the store-level `.curation-log` (the log sits beside `path`, the store's root)."""

    path: Path
    handle: str


def _restore_log_record(line: str) -> dict | None:
    """A curation log line as a record; None for a line that is not JSON or not an object."""
    try:
        logged = json.loads(line)
    except ValueError:
        return None
    return logged if isinstance(logged, dict) else None


def _restore_group_members(root: Path, entry: dict) -> list[tuple[str, dict]]:
    """The log records (key, record) of the group `entry` belongs to that no restore has undone yet.

    Read from the tail of the log, like `last_log_entry`, and keyed by line text, not position."""
    lines = journal.tail_lines(root / records.CURATION_LOG)
    parsed = [
        (n, key, _restore_log_record(line))
        for n, (line, key) in enumerate(zip(lines, journal.entry_keys(lines), strict=True))
    ]
    undone = journal.undone_refs(logged for _, _, logged in parsed if logged)
    return [
        (key, logged)
        for number, key, logged in parsed
        if logged is not None
        and logged.get("action") != "restore"
        and logged.get("group") == entry["group"]
        and isinstance(logged.get("before"), str)
        and not journal.is_undone(undone, number, key)
    ]


def _restore_file_current(root: Path, e: dict) -> bool:
    """True when the file of the logged change is still as that change left it."""
    return (root / e["handle"]).is_file() and common._sha(
        (root / e["handle"]).read_bytes()
    ) == e.get("after")


def _restore_member(root: Path, e: dict, key: str, stamp: str) -> None:
    """Undo one logged file change (moving a renamed note and its sources back) and log the undo."""
    target = root / e.get("from", e["handle"])
    safe_io.replace_file(target, e["before"].encode("utf-8"))
    if "from" in e:
        (root / e["handle"]).unlink()
        sources, was = (
            root / common.SOURCES_DIR / Path(e["handle"]).stem,
            root / common.SOURCES_DIR / Path(e["from"]).stem,
        )
        if sources.is_dir() and not was.exists():
            sources.rename(was)
    safe_io.append_text(
        root / records.CURATION_LOG,
        journal.undo_marker_line(e["handle"], {"key": key}, stamp),
    )


def _restore_members(
    root: Path, members: list[tuple[str, dict]], rebuild: bool, stamp: str
) -> None:
    for key, e in members:
        _restore_member(root, e, key, stamp)
    if rebuild:
        index_files.apply_index(root)


def _restore_group(root: Path, rel: str, entry: dict, label: str | None = None) -> int:
    """Undo every file of the unify, rename or distinct that logged `entry`, or none: refused when any changed since.

    A README listing that changed since is left alone (not a refusal) and rebuilt by `apply_index`; one that is
    as the action left it gets its exact previous bytes back."""
    members = _restore_group_members(root, entry)
    listing = {n: link_rules._is_index_readme(e["handle"]) for n, e in members}
    moved = [
        e["handle"] for n, e in members if not listing[n] and not _restore_file_current(root, e)
    ]
    if moved:
        print(
            f"mem: {', '.join(moved)} changed since {entry.get('action')}, so nothing was restored: "
            "restore or edit those files by hand",
            file=sys.stderr,
        )
        return 2
    kept = [(n, e) for n, e in members if not listing[n] or _restore_file_current(root, e)]
    rebuild = not any(listing.values()) or len(kept) < len(members)
    members = kept
    stamp = datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    try:
        _restore_members(root, members, rebuild, stamp)
    except (OSError, note_files.FrontmatterError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    print(
        f"{label or note_files._handle(rel)}\trestored to before {entry.get('action')} of {str(entry.get('t'))[:10]} "
        f"({len(members)} files)"
    )
    common.log_usage(root, {"cmd": "restore", "scope": "note"})
    return 0


def _restore_note(args: argparse.Namespace, root: Path, note: Path) -> int:
    rel = note.relative_to(root.resolve()).as_posix()
    log = _StoreLog(root / "note", rel)
    entry = records.last_log_entry(log)
    if entry is None:
        print(
            f"mem: no logged text for {note_files._handle(rel)}: nothing to restore",
            file=sys.stderr,
        )
        return 2
    if entry.get("group"):
        return _restore_group(root, rel, entry)
    try:
        safe_io.replace_file(note, entry["before"].encode("utf-8"))
        safe_io.append_text(root / records.CURATION_LOG, journal.undo_marker_line(rel, entry))
    except OSError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    print(
        f"{note_files._handle(rel)}\trestored to before {entry.get('action')} of {str(entry.get('t'))[:10]}"
    )
    common.log_usage(root, {"cmd": "restore", "scope": "note"})
    return 0


def _restore_store_note(args: argparse.Namespace) -> int | None:
    """Restore the note of the store that `args.handle` names; None when it names no note."""
    if args.handle.startswith("m:"):
        return None
    store = common._optional_store(args)
    if store is None or not isinstance(found := common.resolve_note(store, args.handle), Path):
        return None
    root = _writable_store(args, "restore")
    return 2 if root is None else _restore_note(args, root, found)


def _restore_memory_text(found: list[records.Memory], today: datetime.date) -> list[str]:
    m = found[0]
    entry = records.last_log_entry(m)
    if entry is None:
        raise ValueError(f"no logged text for m:{m.handle}: nothing to restore")
    if entry["skipped"]:
        print(
            f"mem: skipped {entry['skipped']} unreadable lines in the curation log",
            file=sys.stderr,
        )
    if entry.get("action") in {"move", "unmove"}:
        raise ValueError(
            f"the last change to m:{m.handle} was a move: not replayed; "
            f"to move it again run mem move m:{m.handle} --to <rel>"
        )
    records.restore(m, entry)
    return [f"m:{m.handle}\trestored to before {entry.get('action')} of {str(entry.get('t'))[:10]}"]


@write_lock.locked
def cmd_move(args: argparse.Namespace) -> int:
    """`mem move m:<h> --to parent|<child path>`: copy the project memory to the target, mark this one as moved."""
    handle = args.handle.removeprefix("m:")
    project = records.project_root(Path.cwd(), os.environ)
    source = _memory_scopes(args)["project"].get(handle) if project else None
    if project is None or source is None:
        print(f"mem: no memory named m:{handle} in this project", file=sys.stderr)
        return 2
    if _memory_refused([source], common._optional_store(args)) or _moved_refused([source]):
        return 2
    if source.superseded_by is not None:
        print(f"mem: m:{handle} is superseded: only a live memory moves", file=sys.stderr)
        return 2
    today = datetime.date.today()
    target_root = project
    try:
        target_root, target_folder = move.resolve_target(args, project, args.to)
        move.move_memory(source, project, target_folder, target_root, today)
    except (OSError, ValueError, yaml.YAMLError) as exc:
        print(f"mem: {move.scrub(str(exc), project, target_root, start=project)}", file=sys.stderr)
        return 2
    register_project(project)
    print(f"m:{handle}\tmoved to {move.relative_path(target_root, project)}")
    common.log_usage(common._optional_store(args), {"cmd": "move", "scope": "project"})
    return 0


def _restore_text(
    args: argparse.Namespace, found: list[records.Memory], today: datetime.date
) -> list[str]:
    """Restore one memory: the undo of a move when it carries `moved_to` or `moved_from`, else the logged text."""
    m = found[0]
    if m.moved_to is None and m.moved_from is None:
        return _restore_memory_text(found, today)
    project = records.project_root(Path.cwd(), os.environ)
    if project is None:
        raise ValueError(f"m:{m.handle} is not in a project")
    try:
        move.unmove(m, project, today, args)
    except (ValueError, OSError) as exc:
        raise ValueError(move.scrub(str(exc), project, start=project)) from None
    return [f"m:{m.handle}\tmove undone: the source is active again, the copy is forgotten"]


@write_lock.locked
def cmd_restore(args: argparse.Namespace) -> int:
    if args.handle.startswith("s:"):
        return _restore_synthesis(args)
    if (done := _restore_store_note(args)) is not None:
        return done
    return _act(
        args, [args.handle], lambda found, today: _restore_text(args, found, today), "restore"
    )


def _global_memory_exists(args: argparse.Namespace, handle: str) -> bool:
    """True when a readable global memory has this handle."""
    return any(
        m.handle == handle and m.error is None
        for m in records.load_memories(
            records.memories_root(os.environ, common._optional_store(args)), "global"
        )
    )


def _promote_mark(args: argparse.Namespace, target: str | None) -> int:
    """`mem promote --no` or `--done`: mark each lesson as not to be promoted, or promoted (to `target`)."""
    value, text = ("no", "not to be promoted") if args.no else ("done", "promoted")
    extra = {"general": target} if target else {}

    def apply(found, today):
        records.log_before(found[0], "promote")
        records.update(found[0], today, promote=value, **extra)
        return [f"m:{found[0].handle}\t{text}"]

    for handle in args.handles:
        if _act(args, [handle], apply, "promote") != 0:
            return 2
    return 0


def _promote_draft(args: argparse.Namespace) -> int:
    """`mem promote`: print the lessons to rewrite as one general lesson, and the command that records the promotion."""
    found = []
    for handle in args.handles:
        got = _memory_of(args, [handle])
        if got is None:
            return 2
        found.append(got[0])
    print('Draft for: mem remember --global --kind lesson --claim "\u2026"')
    for m in found:
        print(f"m:{m.handle}\t{' '.join(m.claim.split())}")
        if m.context:
            print(f"  context: {' '.join(m.context.split())}")
    print(
        "Rewrite the claim in general terms, with no name of a project, system, client or person, "
        "before you run it; then run: mem promote --done <h>"
    )
    return 0


@write_lock.locked
def cmd_promote(args: argparse.Namespace) -> int:
    args.is_global = False
    if args.to and not args.done:
        print("mem: --to goes with --done.", file=sys.stderr)
        return 2
    target = args.to.removeprefix("m:") if args.to else None
    if args.to and not _global_memory_exists(args, args.to.removeprefix("m:")):
        print(f"mem: --to names no global memory: {args.to}", file=sys.stderr)
        return 2
    if args.no or args.done:
        return _promote_mark(args, target)
    return _promote_draft(args)
