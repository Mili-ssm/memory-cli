"""Move one project memory to its parent or a child project (`mem move`): copy, then mark the source.

The target gets the source file's keys and body under the same handle, so every key survives, unknown ones
included; the source stays as a superseded record that names where it went. The copy is written to a temporary file,
given `moved_from` and `moved_on`, and published under its final name in one step (`os.link`, which never
overwrites), so the final name never holds a copy without them. A crash between the copy and the mark leaves the
memory in both places, and running the move again only marks the source. The only file removed is that temporary
one."""

from __future__ import annotations

import os
import tempfile
from pathlib import Path, PurePosixPath
from typing import TYPE_CHECKING

from memory_cli.core import safe_io
from memory_cli.core.platform import files, modes
from memory_cli.memories import journal, locations, project_links
from memory_cli.memories.children import find_children
from memory_cli.memories.model import MAX_FILE_BYTES, PROJECT_DIR
from memory_cli.memories.parents import find_parents
from memory_cli.memories.parse import _parse, _split, read_memory_text
from memory_cli.memories.write import update

if TYPE_CHECKING:
    import argparse
    import datetime

    from memory_cli.memories.model import Memory

PARENT = "parent"


def relative_path(of: Path, start: Path) -> str:
    """The path of project `of` from project `start`, in POSIX form: what the frontmatter and messages carry."""
    return PurePosixPath(Path(files.relpath(of, start)).as_posix()).as_posix()


def reference(root_of_target: Path, root_of_file: Path, handle: str) -> str:
    """`<project path>/m:<handle>`: where `handle` lives, seen from the project that holds the file."""
    return f"{relative_path(root_of_target, root_of_file)}/m:{handle}"


def moved_project(reference_text: str) -> str:
    """The project path part of a `moved_to` / `moved_from` value."""
    return reference_text.rpartition("/")[0]


def _linked(args: argparse.Namespace, folder: Path) -> bool:
    store = _store(args)
    return store is not None and folder.parent == store / project_links.PROJECTS_DIR


def _store(args: argparse.Namespace) -> Path | None:
    """The store the command runs with, as `commands.common._optional_store` says."""
    return args.root if isinstance(args.root, Path) and args.root.is_dir() else None


def _refuse_symlinks(args: argparse.Namespace, root: Path, folder: Path) -> None:
    if _linked(args, folder):
        safe_io.refuse_symlink_chain(folder.parent, folder)
    elif folder.parent == root and folder.name == PROJECT_DIR:
        safe_io.refuse_symlink_chain(root, folder)
    else:
        raise ValueError("its memory folder is not a folder this command may write")


def side_folder(args: argparse.Namespace, root: Path) -> Path:
    """The memory folder of a project, refused when it is not a plain folder of that project (local `.memory/`
    with no symlink in its path) or `<store>/projects/<slug>` (a linked folder that is no symlink)."""
    folder = locations.memory_folder(root, os.environ, _store(args))
    try:
        _refuse_symlinks(args, root, folder)
    except safe_io.UnsafePathError:
        raise ValueError("its memory folder or a folder above it is a symlink") from None
    if not folder.is_dir():
        raise ValueError("it has no memory folder")
    return folder


def _target_root(args: argparse.Namespace, here_root: Path, to: str) -> Path:
    if to == PARENT:
        parents = find_parents(here_root, os.environ).paths
        if not parents:
            raise ValueError("no parent project with a memory folder: nothing to move to")
        return parents[0]
    wanted = (here_root / to).resolve()
    children = find_children(here_root, os.environ)
    child = next((c for c in children if c.path == wanted or c.name == to), None)
    if child is None:
        raise ValueError(
            f"{to} is not the parent or a registered child project of this project: "
            "mem projects children lists them"
        )
    if child.folder is None:
        raise ValueError(f"the child {child.name} is unreachable: {child.problem}")
    return child.path


def resolve_target(args: argparse.Namespace, here_root: Path, to: str) -> tuple[Path, Path]:
    """The target project root and its memory folder for `--to parent|<child path>`. ValueError, with a message
    that prints no home path, when the target is outside the parent and child set, is the project itself, sits
    behind a symlink, or when a linked project would move into a local folder (the copy would not reach the
    other machines while the superseded source does)."""
    root = _target_root(args, here_root, to)
    if root == here_root:
        raise ValueError("the target is this project")
    try:
        target = side_folder(args, root)
    except ValueError as exc:
        raise ValueError(f"cannot move to {relative_path(root, here_root)}: {exc}") from None
    source = locations.memory_folder(here_root, os.environ, _store(args))
    if _linked(args, source) and not _linked(args, target):
        raise ValueError(
            "this project's memories are linked in the store and the target's are local: the copy "
            "would not reach the other machines"
        )
    return root, target


_MOVE_KEYS = ("moved_from", "moved_on")


def _content(memory: Memory) -> tuple[dict, str]:
    meta, body = _split(read_memory_text(memory.path, "project"))
    return {k: v for k, v in meta.items() if k not in _MOVE_KEYS}, body


def _require_same_content(
    source: Memory, copy: Memory, source_root: Path, target_root: Path
) -> None:
    """ValueError unless the copy an interrupted run left still holds what the source holds now."""
    if _content(source) != _content(copy):
        raise ValueError(
            f"m:{source.handle} changed in this project since the interrupted move to "
            f"{relative_path(target_root, source_root)}: not moved again, compare both copies"
        )


def _publish(tmp: Path, path: Path) -> None:
    """Give the finished temporary file its final name; FileExistsError when the name is taken. A file system
    without hard links gets an exclusive create of the finished bytes: still no overwrite, and the text is
    complete before the name appears."""
    try:
        os.link(tmp, path)
    except FileExistsError:
        raise
    except OSError:
        data = safe_io.read_bounded(tmp, MAX_FILE_BYTES)
        with path.open("xb") as out:
            out.write(data)


def _written_mode() -> int:
    """The mode a memory file gets from `mem remember`: `0o666 & ~umask`, not the 0600 of a temporary file."""
    return 0o666 & ~modes.umask()


def _publish_copy(source: Memory, path: Path, came_from: str, today: datetime.date) -> Memory:
    data = safe_io.read_bounded(source.path, MAX_FILE_BYTES)
    fd, name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.", suffix=".tmp")
    tmp = Path(name)
    try:
        with os.fdopen(
            fd, "wb"
        ) as out:  # owns the descriptor: closed before the link, as Windows needs
            modes.chmod_fd(out.fileno(), _written_mode())
            out.write(data)
        update(_parse(tmp, "project"), today, moved_from=came_from, moved_on=today)
        _publish(tmp, path)
    except FileExistsError:
        raise ValueError(
            f"m:{source.handle} already exists at the target: not overwritten"
        ) from None
    finally:
        tmp.unlink(missing_ok=True)
    return _parse(path, "project")


def scrub(message: str, *roots: Path, start: Path) -> str:
    """`message` with each absolute path under `roots` (and the home folder) shown from project `start`."""
    for root in sorted({*roots, Path.home()}, key=lambda r: -len(str(r))):
        shown = "~" if root == Path.home() else relative_path(root, start)
        message = message.replace(str(root), shown)
    return message


def move_memory(
    source: Memory,
    source_root: Path,
    target_folder: Path,
    target_root: Path,
    today: datetime.date,
) -> Memory:
    """Copy `source` into `target_folder` and mark the source as moved; the copy. A copy that an earlier,
    interrupted run left (its `moved_from` names this source) is not written again, only the source is marked.
    ValueError when another memory holds the handle at the target; nothing is written then."""
    handle = source.handle
    path = target_folder / f"{handle}.md"
    came_from = reference(source_root, target_root, handle)
    if os.path.lexists(path):
        copy = _parse(path, "project")
        if copy.moved_from is None and copy.moved_to == reference(source_root, target_root, handle):
            raise ValueError(
                f"m:{handle} in {relative_path(target_root, source_root)} is the original of this "
                f"move: bring it back with mem restore m:{handle} (from either side)"
            )
        if copy.moved_from != came_from:
            raise ValueError(
                f"m:{handle} already exists in {relative_path(target_root, source_root)}: "
                "not overwritten"
            )
        _require_same_content(source, copy, source_root, target_root)
    else:
        copy = _publish_copy(source, path, came_from, today)
    journal.log_before(source, "move")
    update(
        source,
        today,
        status="superseded",
        superseded_by=f"m:{handle}",
        moved_to=reference(target_root, source_root, handle),
        moved_on=today,
    )
    return copy


def undone_to(record: Memory) -> str | None:
    """The project path a copy forgotten by an undo points back to, else None: `moved_to` names the project its
    `moved_from` names, so the record reads as returned, not as moved again."""
    if (
        record.status == "forgotten"
        and record.moved_to
        and record.moved_from
        and moved_project(record.moved_to) == moved_project(record.moved_from)
    ):
        return moved_project(record.moved_to)
    return None


def _is_source(record: Memory) -> bool:
    """True for the source of a move; the copy, forgotten by an undo, also carries `moved_to`."""
    return record.moved_to is not None and not (
        record.moved_from is not None and record.status == "forgotten"
    )


def _lexical_root(here_root: Path, reference_text: str) -> Path:
    """The project a `moved_to` / `moved_from` value names, built without following symlinks."""
    return Path(os.path.normpath(here_root / moved_project(reference_text)))


def _refuse_symlinked_route(here_root: Path, other_root: Path, shown: str) -> None:
    """ValueError when a segment between the two projects (the common folder included) is a symlink."""
    base = Path(os.path.commonpath([here_root, other_root]))
    try:
        safe_io.refuse_symlink_chain(base, other_root)
    except safe_io.UnsafePathError:
        raise ValueError(f"the path to {shown} goes through a symlink: nothing changed") from None


def _other_side(args: argparse.Namespace, record: Memory, here_root: Path) -> tuple[Memory, Path]:
    """The record on the other side of the move `record` belongs to, and its project root. ValueError, naming the
    side project-relative, when that side is no registered parent or child, is reached through a symlink, has no
    plain memory folder, or does not name `record` back."""
    here_is_source = _is_source(record)
    other_root = _lexical_root(here_root, record.moved_to or record.moved_from or "")
    shown = relative_path(other_root, here_root)
    _refuse_symlinked_route(here_root, other_root, shown)
    reachable = other_root in find_parents(here_root, os.environ).paths or any(
        c.path == other_root and c.folder is not None for c in find_children(here_root, os.environ)
    )
    if not reachable:
        raise ValueError(
            f"{shown} is not the parent or a registered child project: nothing changed"
        )
    try:
        folder = side_folder(args, other_root)
        path = folder / f"{record.handle}.md"
        other = _parse(path, "project")
        if other.error is not None:
            raise ValueError(other.error)
    except (ValueError, OSError):
        raise ValueError(f"the other side, {shown}, is unreachable: nothing changed") from None
    if not here_is_source and other.moved_to is None:
        raise ValueError(f"m:{record.handle} was already restored: nothing to undo")
    back = reference(here_root, other_root, record.handle)
    named_back = other.moved_from if here_is_source else other.moved_to
    if named_back != back:
        raise ValueError(
            f"m:{record.handle} in {shown} does not belong to this move: nothing changed"
        )
    return other, other_root


def _require_last_hop(copy: Memory, copy_root: Path, source_root: Path, here_root: Path) -> None:
    """ValueError, naming where the memory went, unless the copy is still the live end of the move: active, or
    forgotten by an earlier undo that points back at the source."""
    handle = copy.handle
    if copy.status == "active" and copy.moved_to is None:
        return
    back = reference(source_root, copy_root, handle)
    if copy.status == "forgotten" and copy.superseded_by == f"m:{handle}" and copy.moved_to == back:
        return
    if copy.moved_to is not None:
        went = _lexical_root(copy_root, copy.moved_to)
        where = reference(went, here_root, handle)
    elif copy.superseded_by is not None:
        where = f"{relative_path(copy_root, here_root)}/{copy.superseded_by}"
    else:
        where = f"{relative_path(copy_root, here_root)}/m:{handle} (status {copy.status})"
    raise ValueError(
        f"m:{handle} was changed after the move and now lives at {where}: "
        "undo that later change first, nothing changed"
    )


def unmove(
    record: Memory, here_root: Path, today: datetime.date, args: argparse.Namespace
) -> tuple[Memory, Memory]:
    """Undo the last hop of a move from either side, driven by frontmatter only: the source returns to active
    without its `moved_*` and `superseded_by` keys; the copy stays as a forgotten record that points back. Returns
    (source, copy). A copy forgotten by an earlier undo whose source was not yet restored (a crash) only restores
    the source. ValueError, writing nothing, when the other side is unreachable, the move was already undone, or
    the copy was changed since (reworded or moved on). Both sides log the action `unmove`, which the plain
    restore refuses to replay."""
    handle = record.handle
    other, other_root = _other_side(args, record, here_root)
    source, copy = (record, other) if _is_source(record) else (other, record)
    source_root, copy_root = (
        (here_root, other_root) if source is record else (other_root, here_root)
    )
    _require_last_hop(copy, copy_root, source_root, here_root)
    try:
        if copy.status != "forgotten":
            journal.log_before(copy, "unmove")
            copy = update(
                copy,
                today,
                status="forgotten",
                superseded_by=f"m:{handle}",
                moved_to=reference(source_root, copy_root, handle),
            )
        journal.log_before(source, "unmove")
        source = update(
            source, today, status="active", superseded_by=None, moved_to=None, moved_on=None
        )
    except OSError as exc:
        raise ValueError(scrub(str(exc), here_root, other_root, start=here_root)) from None
    return source, copy
