"""`triage`, `supersede`, `merge` and `distinct`: the curation actions on one memory or on a pair."""

from __future__ import annotations

import dataclasses
import os
import re
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

import yaml

from memory_cli.commands import common
from memory_cli.commands.memory.shared import _act, _text_change, _with_note, _writable_store
from memory_cli.core import safe_io, write_lock
from memory_cli.corroborate import decide as corroborate_decide
from memory_cli.memories import model, records
from memory_cli.memories.parents import edge_entries
from memory_cli.notes import note as note_files

if TYPE_CHECKING:
    import argparse
    import datetime

    from memory_cli.memories.lifetimes import Lifetimes


def _project_md_files(folder: Path, n: int, total: int) -> list[Path]:
    try:  # os.listdir raises on a folder that cannot be read; Path.glob would return nothing
        return [folder / name for name in os.listdir(folder) if name.endswith(".md")]
    except OSError as exc:
        raise ValueError(f"project memory folder {n} of {total} cannot be read ({exc})") from exc


def _bounded_text(path: Path) -> str:
    """The text of a project record that failed to parse, read within the size cap; empty when it cannot be."""
    try:
        return safe_io.read_bounded(path, model.MAX_FILE_BYTES).decode("utf-8", "replace")
    except OSError:
        return ""


def _linked_in_folder(
    handle: str, named: re.Pattern[str], folder: Path, files: list[Path]
) -> list[records.Memory]:
    found = []
    for m in records.load_memories(folder, "project"):
        if m.error is None:
            if m.general == handle:
                found.append(m)
        elif m.path in files and named.search(_bounded_text(m.path)):
            raise ValueError(
                f"project record m:{m.handle} names it in `general` but cannot be parsed "
                f"({m.error})"
            )
    return found


def _linked_in_counted_projects(handle: str) -> list[records.Memory]:
    named = re.compile(rf"^general:\s*['\"]?{re.escape(handle)}['\"]?\s*$", re.MULTILINE)
    found: list[records.Memory] = []
    projects = corroborate_decide.counted_projects(
        records.read_registry(common.data_dir(os.environ))
    )
    for n, project in enumerate(projects, 1):
        folder = records.memory_folder(project, os.environ)
        files = _project_md_files(folder, n, len(projects))
        found += _linked_in_folder(handle, named, folder, files)
    return found


def _linked_project_records(handle: str) -> list[records.Memory]:
    """Step 1 of a reject: every project record, in every counted project, whose `general` names `handle`.
    ValueError, with nothing changed yet, when a registry, a folder or a file that may name it cannot be read."""
    try:
        return _linked_in_counted_projects(handle)
    except (OSError, ValueError) as exc:
        raise ValueError(
            f"reject stopped while looking for the project records that name it: {exc}; "
            "no change was made"
        ) from exc


def _reject(found: list[records.Memory], today: datetime.date) -> list[str]:
    m = found[0]
    linked = _linked_project_records(
        m.handle
    )  # before any change: a refusal leaves everything as it was
    done: list[str] = []
    try:
        for record in linked:
            records.log_before(record, "triage")
            records.update(record, today, promote="no", general=None)
            done.append(f"m:{record.handle}")
    except (OSError, ValueError, yaml.YAMLError) as exc:
        raise ValueError(
            f"reject failed while unlinking the project records ({exc}); unlinked so far: "
            f"{', '.join(done) or 'none'}; the global record is still active"
        ) from exc
    try:
        _text_change(found, "forgotten", "Forgotten", None, today, triage=None, triage_reason=None)
    except (OSError, ValueError, yaml.YAMLError) as exc:
        raise ValueError(
            f"reject failed while retiring m:{m.handle} ({exc}); the project records were already "
            f"unlinked: {', '.join(done) or 'none'}; the global record is still active"
        ) from exc
    return [
        f"m:{m.handle}\trejected",
        f"unlinked {len(done)} project record{'' if len(done) == 1 else 's'}",
        *(f"{h}\tunlinked" for h in done),
    ]


def _triage_hold(m: records.Memory, today: datetime.date, because: str | None) -> list[str]:
    if m.status != "active":
        raise ValueError(f"m:{m.handle} is {m.status}: only an active lesson can be held")
    if records.quarantined(m):
        raise ValueError(
            f"m:{m.handle} is in quarantine: it is not shown anyway until corroborated"
        )
    records.log_before(m, "triage")
    records.update(m, today, triage="pending", triage_reason=because)
    return [f"m:{m.handle}\theld"]


def _triage_refuse_unawaited(m: records.Memory) -> None:
    """Raise: `m` is not awaiting triage, and say why."""
    if records.quarantined(m):
        raise ValueError(
            f"m:{m.handle} is still in quarantine: it leaves quarantine when seen in a second "
            "project or confirmed with mem confirm --by-owner"
        )
    raise ValueError(f"m:{m.handle} was already accepted or never awaited triage")


def _triage_decide(command: str, found: list[records.Memory], today: datetime.date) -> list[str]:
    """Accept or reject (`command`) the lesson `found[0]`, which must be active and awaiting triage."""
    m = found[0]
    if m.status != "active":
        raise ValueError(f"m:{m.handle} is {m.status}: only an active general lesson awaits triage")
    if command == "accept" and m.triage != "pending" and records.got_worse(m):
        records.log_before(m, "triage")
        records.update(m, today, reviewed=today)
        return [f"m:{m.handle}\tkept as worded"]
    if m.triage != "pending":
        _triage_refuse_unawaited(m)
    if command == "accept":
        records.log_before(m, "triage")
        records.update(m, today, triage=None, triage_reason=None)
        return [f"m:{m.handle}\taccepted"]
    return _reject(found, today)


def _triage_apply(
    args: argparse.Namespace,
    because: str | None,
    found: list[records.Memory],
    today: datetime.date,
) -> list[str]:
    m = found[0]
    if (
        getattr(args, "project_scope", False) and m.scope != "project"
    ):  # the lookup falls back to the global scope
        raise ValueError(f"no memory named m:{m.handle}")
    if args.triage_command == "hold":
        return _triage_hold(m, today, because)
    return _triage_decide(args.triage_command, found, today)


@write_lock.locked
def cmd_triage(args: argparse.Namespace) -> int:
    """Accept or reject a general lesson that left quarantine, on the global scope; accept also keeps the wording
    of a lesson that got worse, and with --project-scope that lesson may be a project one."""
    args.is_global = not getattr(args, "project_scope", False)
    because = None
    if args.triage_command == "hold":
        because = " ".join((args.because or "").split())
        if not because or not records.valid_triage_reason(because):
            print(
                f"mem: hold needs --because, one line of at most {records.TRIAGE_REASON_LIMIT} characters.",
                file=sys.stderr,
            )
            return 2

    def apply(found, today):
        return _triage_apply(args, because, found, today)

    return _act(args, [args.handle], apply, f"triage-{args.triage_command}", because)


def _two(args: argparse.Namespace, first: str, second: str, name: str, apply) -> int:
    if first.removeprefix("m:") == second.removeprefix("m:"):
        print(f"mem: {name} needs two different memories.", file=sys.stderr)
        return 2
    return _act(args, [first, second], apply, name)


def _supersede_pair(old: records.Memory, new: records.Memory, today: datetime.date) -> list[str]:
    records.log_before(old, "supersede")
    records.update(old, today, status="superseded", superseded_by=new.handle)
    return [f"m:{old.handle}\tsuperseded by m:{new.handle}"]


@write_lock.locked
def cmd_supersede(args: argparse.Namespace) -> int:
    def apply(found: list[records.Memory], today: datetime.date) -> list[str]:
        return _supersede_pair(found[0], found[1], today)

    return _two(args, args.old, args.new, "supersede", apply)


def _merge_session_changes(
    keep: records.Memory,
    drop: records.Memory,
    today: datetime.date,
    lifetimes: Lifetimes | None = None,
) -> dict[str, Any]:
    """The `sources` of a merge, and the standing that goes with them when the kept record came from a session."""
    sources = records.normalized_sources([*keep.sources, *drop.sources])
    if keep.origin == "transcript":  # the merged keys may be a project and one of its parents
        sources = [*sources, *edge_entries(sources, os.environ)]
    changes: dict[str, Any] = {"sources": sources}
    if keep.origin == "transcript":
        after = dataclasses.replace(keep, sources=sources)
        standing_changes = records.standing_changes(keep, after, today, lifetimes)
        if records.standing(after) == "established" or len(records.sessions(after)) > len(
            records.sessions(keep)
        ):
            changes.update(
                standing_changes
            )  # enough evidence now, or a new session renews the 30 days
    return changes


def _merge_pair(
    keep: records.Memory,
    drop: records.Memory,
    today: datetime.date,
    lifetimes: Lifetimes | None = None,
) -> list[str]:
    records.log_before(keep, "merge")
    records.log_before(drop, "merge")
    records.update(drop, today, status="superseded", superseded_by=keep.handle)
    changes: dict[str, Any] = {"observed": keep.observed + drop.observed}
    if drop.body.strip():
        changes["body"] = _with_note(
            keep.body, f"Merged from m:{drop.handle} on {today.isoformat()}:", drop.body
        )
    if "transcript" in {
        keep.origin,
        drop.origin,
    }:  # a session must survive the merge, whichever record holds it
        changes.update(_merge_session_changes(keep, drop, today, lifetimes))
    log = records.merged_log(keep, drop)
    if log != keep.log:
        changes["log"] = log
    versions = records.merged_versions(keep, drop, today)
    if versions and versions != keep.versions:
        changes["versions"] = versions
    updated = records.update(keep, today, **changes)
    return [f"m:{updated.handle}\tobserved {updated.observed}, merged m:{drop.handle}"]


@write_lock.locked
def cmd_merge(args: argparse.Namespace) -> int:
    def apply(found, today):
        keep, drop = found
        flagged = records.flagged_words(keep.claim, drop.claim)
        if flagged and not args.force:
            raise ValueError(
                f"these claims differ in {', '.join(flagged)}: they may be opposites or different "
                "versions; use --force to merge anyway."
            )
        return _merge_pair(keep, drop, today, common.lifetimes_for(args, keep.scope))

    return _two(args, args.keep, args.drop, "merge", apply)


def _distinct_note_paths(args: argparse.Namespace, store: Path) -> tuple[Path, Path] | None:
    """The two notes `mem distinct` names; None when the arguments are not both notes of the store."""
    if args.a.startswith("m:") or args.b.startswith("m:"):
        return None
    first, second = common.resolve_note(store, args.a), common.resolve_note(store, args.b)
    if not isinstance(first, Path) or not isinstance(second, Path):
        return None
    return first, second


def _distinct_edit(path: Path, other_name: str) -> tuple[bytes, str]:
    """A note's current bytes, and its text with `other_name` added to `distinct_from`."""
    text = note_files._read_text(path)
    meta, _, _ = note_files.split_frontmatter(text)
    listed = meta.get("distinct_from") if isinstance(meta, dict) else None
    known = [h for h in listed if isinstance(h, str)] if isinstance(listed, list) else []
    return (
        path.read_bytes(),
        common._set_field(text, "distinct_from", sorted({*known, other_name})),
    )


def _distinct_write(root: Path, first: Path, second: Path) -> dict[Path, str]:
    """Mark the two notes as distinct from each other and log the group; the handle of each note."""
    names = {p: note_files._handle(p.relative_to(root).as_posix()) for p in (first, second)}
    originals, edits = {}, {}
    for path, other in ((first, second), (second, first)):
        originals[path], edits[path] = _distinct_edit(path, names[other])
    for path, text in edits.items():
        safe_io.replace_file(path, text.encode("utf-8"))
    common._log_group(root, originals, "distinct")
    return names


def _distinct_notes(args: argparse.Namespace, store: Path) -> int | None:
    """`mem distinct` for two notes of the store; None when the arguments are not both notes."""
    paths = _distinct_note_paths(args, store)
    if paths is None:
        return None
    first, second = paths
    root = _writable_store(args, "distinct")
    if root is None:
        return 2
    root = root.resolve()
    if first == second:
        print("mem: distinct needs two different notes.", file=sys.stderr)
        return 2
    try:
        names = _distinct_write(root, first, second)
    except (OSError, ValueError, note_files.FrontmatterError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    print(f"{names[first]}\tkept apart from {names[second]}")
    common.log_usage(root, {"cmd": "distinct", "scope": "note"})
    return 0


def _distinct_pair(a: records.Memory, b: records.Memory, today: datetime.date) -> list[str]:
    for m in (a, b):
        records.log_before(m, "distinct")
    for m, other in ((a, b), (b, a)):
        records.update(m, today, distinct_from=sorted({*m.distinct_from, other.handle}))
    return [f"m:{a.handle}\tkept apart from m:{b.handle}"]


@write_lock.locked
def cmd_distinct(args: argparse.Namespace) -> int:
    store = common._optional_store(args)
    if store is not None and store.is_dir() and (done := _distinct_notes(args, store)) is not None:
        return done

    def apply(found: list[records.Memory], today: datetime.date) -> list[str]:
        return _distinct_pair(found[0], found[1], today)

    return _two(args, args.a, args.b, "distinct", apply)
