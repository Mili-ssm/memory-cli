"""Move a project's files between its local `.memory/` and its folder in the store (plan D6, D6b).

Per file: copy under a temporary name, compare bytes, rename into place, then delete the source (`into_store`; `back`
keeps it). A source is never removed before its bytes are verified at the target, so an `OSError` part way leaves
every file in at least one place and a second run finishes. Equal files are skipped; a differing memory (a top-level
`*.md`) is stored under the next free name (`-2`, as the engine names clashing memories); any other differing file
keeps the target's version and the source stays, listed as left behind. `mem-project.yaml` is merged instead: the
target's keys win, a key only the source has is added when it is in `KNOWN_KEYS` (any other is dropped and listed),
and the repository's `link:` is never copied (a repository cannot name a link, D5); the report names what was kept, added and dropped, because the source file is then removed.
Only the files `_allowed` names move; any other file stays at the source and is listed (`ignored`). A
`mem-project.yaml` over 4 KiB, a symlink or invalid is left behind, never merged; `preflight` refuses a merge the
store could not hold before anything moves.
A move that fails part way raises `MoveInterruptedError` naming the file; a temporary file of a killed run is removed
when the next move starts."""

from __future__ import annotations

import dataclasses
import os
import shutil
import tempfile
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath

import yaml

from memory_cli.core import safe_io
from memory_cli.core.platform import files
from memory_cli.core.platform.files import is_link
from memory_cli.core.yaml_load import safe_load
from memory_cli.memories import project_links
from memory_cli.memories.locations import project_dir
from memory_cli.memories.project_file import MAX_BYTES, PROJECT_FILE, read_small_file

TEMP_SUFFIX = ".mem-move.tmp"
_LINK_KEY = "link"
KNOWN_KEYS = frozenset({
    "lifetimes"
})  # the only settings a repository's `mem-project.yaml` may bring
HEADROOM = (
    512  # the merged settings leave this much room under `MAX_BYTES` for the link's later growth
)
MAX_FILE_BYTES = 1024 * 1024  # a larger file is left behind, never read whole
MAX_NAME_BYTES = 200
DIFFERS = "differs from the store's, which was kept"


class MoveInterruptedError(OSError):
    """A move stopped at one file; `rel` is its name in the project, and running the move again finishes it."""

    def __init__(self, rel: str, cause: OSError) -> None:
        self.reason = cause.strerror or str(cause)
        super().__init__(f"{rel}: {self.reason}")
        self.rel = rel


@dataclass
class SettingsMerge:
    """What merging a `mem-project.yaml` into one that already existed did."""

    rel: str
    kept: list[str] = field(default_factory=list)  # keys the target had (its values stay)
    added: list[str] = field(default_factory=list)  # keys only the source had
    dropped: dict[str, tuple[object, object]] = field(
        default_factory=dict
    )  # key -> (source value lost, target value kept)


@dataclass
class MoveReport:
    """What a move did, as folder-relative paths."""

    moved: list[str] = field(default_factory=list)
    skipped: list[str] = field(default_factory=list)  # equal bytes at the target
    renamed: list[tuple[str, str]] = field(default_factory=list)
    left: list[str] = field(
        default_factory=list
    )  # differing, kept at the target, still at the source
    merged: list[SettingsMerge] = field(default_factory=list)
    ignored: list[str] = field(
        default_factory=list
    )  # not a file the store takes (see `_allowed`): never copied, still at the source
    why: dict[str, str] = field(
        default_factory=dict
    )  # why a `left` file was left, when not `DIFFERS`
    unknown_keys: dict[str, list[str]] = field(
        default_factory=dict
    )  # a repository's settings keys that are not `KNOWN_KEYS`, dropped


def local_folder(project: Path) -> Path:
    """The project's own `.memory/`, whether or not it exists."""
    return project_dir(project)


def _entries(folder: Path) -> list[tuple[Path, bool]]:
    """(path, is a folder) of what `folder` holds; a symlink or a special file is refused, temporary files skipped."""
    out = []
    with os.scandir(folder) as scan:
        for entry in scan:
            path = Path(entry.path)
            if is_link(path):
                raise safe_io.UnsafePathError(f"{path} is a symlink")
            is_dir = entry.is_dir(follow_symlinks=False)
            if not is_dir and not entry.is_file(follow_symlinks=False):
                raise safe_io.UnsafePathError(f"{path} is not a regular file")
            if is_dir or not entry.name.endswith(TEMP_SUFFIX):
                out.append((path, is_dir))
    return out


def _files(root: Path) -> list[Path]:
    """The regular files under `root`, relative and sorted; a symlink or a special file anywhere is refused."""
    found: list[Path] = []
    stack = [root]
    while stack:
        for path, is_dir in _entries(stack.pop()):
            if is_dir:
                stack.append(path)
            else:
                found.append(path.relative_to(root))
    return sorted(found)


def refuse_unsafe(*folders: Path) -> None:
    """Raise `UnsafePathError` for a folder that is a symlink or holds one; a missing folder is fine."""
    for folder in folders:
        if is_link(folder):
            raise safe_io.UnsafePathError(f"{folder} is a symlink")
        if folder.is_dir():
            _files(folder)


def _is_memory(rel: Path) -> bool:
    return len(rel.parts) == 1 and rel.suffix == ".md" and not rel.name.startswith(".")


def _copy_verified(source: Path, target: Path) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    descriptor, name = tempfile.mkstemp(
        dir=target.parent, prefix=f".{target.name}.", suffix=TEMP_SUFFIX
    )
    os.close(descriptor)
    temp = Path(name)
    try:
        shutil.copyfile(source, temp)
        shutil.copymode(source, temp)
        if temp.read_bytes() != source.read_bytes():
            raise OSError(f"{target}: the copy differs from {source}")
        files.replace(temp, target)
    finally:
        temp.unlink(missing_ok=True)


def _allowed(rel: Path) -> bool:
    """The files a project folder holds: top-level memories, the settings, the workspace file, the syntheses and
    the per-machine curation log. Anything else from a repository (a `.gitignore`, a `.gitattributes`) would
    change how git treats the store folder."""
    parts = rel.parts
    if len(parts) == 1:
        return rel.suffix == ".md" or rel.name in {PROJECT_FILE, "workspace.toml", ".curation-log"}
    return parts[0] == "syntheses" and rel.suffix == ".md"


def _mapping(path: Path) -> dict | None:
    """The YAML mapping of `path`; None when it is missing, unreadable, oversized, a symlink or not a mapping."""
    try:
        text, problem = read_small_file(path)
        doc = safe_load(text) if text is not None and problem is None else None
    except Exception:  # ruff: ignore[blind-except] - any parser or read failure means "not usable", never a crash
        return None
    return doc if isinstance(doc, dict) else None


def _merge_project_file(source: Path, target: Path, report: MoveReport, rel: str) -> bool:
    """Merge the repository's `mem-project.yaml` into the store's: the store's keys stay, the source adds those
    the store lacks, never `link:`. False when a file cannot be read as a mapping: both stay and the source is
    reported as left behind."""
    new = _mapping(source)
    old = _mapping(target) if target.exists() else {}
    if new is None or old is None:
        report.left.append(rel)
        report.why[rel] = "cannot be read as settings"
        return False
    unknown = [k for k in new if k not in KNOWN_KEYS and k != _LINK_KEY]
    if unknown:
        report.unknown_keys[rel] = unknown
    new = {k: v for k, v in new.items() if k in KNOWN_KEYS}
    merged = {**old, **{k: v for k, v in new.items() if k not in old}}
    if target.exists():
        report.merged.append(
            SettingsMerge(
                rel,
                kept=[k for k in old if k != _LINK_KEY],
                added=[k for k in new if k not in old],
                dropped={k: (v, old[k]) for k, v in new.items() if k in old and old[k] != v},
            )
        )
    if merged == old:
        report.skipped.append(rel)
        return True
    text = yaml.safe_dump(merged, sort_keys=False, allow_unicode=True, width=10**6)
    safe_io.replace_file(target, text.encode("utf-8"))
    report.moved.append(rel)
    return True


def _next_names(rel: Path):
    n = 2
    while True:
        yield rel.with_name(f"{rel.stem}-{n}{rel.suffix}")
        n += 1


def _clash(source: Path, target_root: Path, rel: Path, report: MoveReport) -> bool:
    """Settle a file whose name exists at the target; True when the source may go (its bytes are held there)."""
    key = PurePosixPath(rel).as_posix()
    data = source.read_bytes()
    if (target_root / rel).read_bytes() == data:
        report.skipped.append(key)
        return True
    if not _is_memory(rel):
        report.left.append(key)
        return False
    for name in _next_names(rel):
        candidate = target_root / name
        if not candidate.exists():
            _copy_verified(source, candidate)
            report.renamed.append((key, name.as_posix()))
            return True
        if candidate.read_bytes() == data:  # a run that stopped after the copy
            report.skipped.append(key)
            return True
    return False  # unreachable: the generator has no end


def _place(source_root: Path, target_root: Path, rel: Path, report: MoveReport) -> bool:
    """Put one file at the target; True when the source may go."""
    source, key = source_root / rel, PurePosixPath(rel).as_posix()
    if not _allowed(rel):
        report.ignored.append(key)
        return False
    if rel.name != PROJECT_FILE and source.stat().st_size > MAX_FILE_BYTES:
        report.left.append(key)
        report.why[key] = f"is larger than {MAX_FILE_BYTES // 1024} KiB"
        return False
    if rel.as_posix() == PROJECT_FILE:
        return _merge_project_file(source, target_root / rel, report, key)
    if (target_root / rel).exists():
        return _clash(source, target_root, rel, report)
    _copy_verified(source, target_root / rel)
    report.moved.append(key)
    return True


def _remove_empty(root: Path) -> None:
    for folder in sorted((p for p in root.rglob("*") if p.is_dir()), reverse=True):
        try:
            folder.rmdir()
        except OSError:
            continue
    try:
        root.rmdir()
    except OSError:
        return


def remove_temporaries(root: Path) -> None:
    """Delete the `*.mem-move.tmp` files a killed move left under `root`."""
    if root.is_dir():
        for path in root.rglob(f"*{TEMP_SUFFIX}"):
            if path.is_file() and not is_link(path):
                path.unlink(missing_ok=True)


def into_store(local: Path, folder: Path) -> MoveReport:
    """Move the content of `local` (a project's `.memory/`) into `folder`, created when missing. Empty source
    folders go, and `local` itself only when nothing is left in it. `MoveInterruptedError` names the file that failed."""
    report = MoveReport()
    refuse_unsafe(local, folder)
    if not local.is_dir():
        return report
    folder.mkdir(parents=True, exist_ok=True)
    remove_temporaries(folder)
    for rel in _files(local):
        try:
            if _place(local, folder, rel, report):
                (local / rel).unlink()
        except OSError as exc:
            raise MoveInterruptedError(PurePosixPath(rel).as_posix(), exc) from exc
    _remove_empty(local)
    return report


def _restore_project_file(folder: Path, local: Path, report: MoveReport) -> None:
    """Copy the store's settings (not its `link:`) into a missing local `mem-project.yaml`."""
    stored = _mapping(folder / PROJECT_FILE)
    if stored is None or (local / PROJECT_FILE).exists():
        return
    kept = {k: v for k, v in stored.items() if k != _LINK_KEY}
    if kept:
        text = yaml.safe_dump(kept, sort_keys=False, allow_unicode=True, width=10**6)
        local.mkdir(parents=True, exist_ok=True)
        safe_io.replace_file(local / PROJECT_FILE, text.encode("utf-8"))
        report.moved.append(PROJECT_FILE)


def back(folder: Path, local: Path) -> MoveReport:
    """Copy the content of `folder` into `local` with the same per-file rules; `folder` keeps every file."""
    report = MoveReport()
    refuse_unsafe(local, folder)
    if not folder.is_dir():
        return report
    local.mkdir(parents=True, exist_ok=True)
    for rel in _files(folder):
        if rel.as_posix() != PROJECT_FILE:
            _place(folder, local, rel, report)
    _restore_project_file(folder, local, report)
    report.moved.sort()
    return report


def leftovers(project: Path) -> int:
    """How many files the project's `.memory/` holds (symlinks and special files do not count)."""
    local = local_folder(project)
    if not local.is_dir():
        return 0
    return sum(
        1
        for p in local.rglob("*")
        if p.is_file() and not is_link(p) and not p.name.endswith(TEMP_SUFFIX)
    )


def _check_settings_size(settings: dict, link: project_links.Link) -> None:
    """Raise `ValueError` naming the real cause when the settings with the link serialize to too much: the settings
    themselves, or the remotes and aliases of the link."""
    limit = MAX_BYTES - HEADROOM
    if len(project_links.link_text(settings, link).encode("utf-8")) <= limit:
        return
    room = f"{MAX_BYTES // 1024} KiB minus {HEADROOM} bytes of room to grow"
    bare = project_links.link_text(settings, dataclasses.replace(link, remotes=(), aliases=()))
    if len(bare.encode("utf-8")) > limit:
        raise ValueError(
            f"the settings of the project would be larger than {room}, so nothing was moved; "
            "shorten its mem-project.yaml."
        )
    raise ValueError(
        f"the link of this project is too large for its settings file ({room}): it has "
        f"{len(link.remotes)} remotes and {len(link.aliases)} aliases, so nothing was moved; "
        "link with --name <slug> and fewer remotes (remove the remotes of the repository that are not needed)."
    )


def preflight(local: Path, folder: Path, link: project_links.Link) -> None:
    """Raise `ValueError` (one line) when moving `local` into `folder` would leave a `mem-project.yaml` the store
    cannot hold: the merged settings with `link` must serialize to at most 4 KiB and the file in the store must
    be readable. Nothing is changed. A local file that cannot be merged is left behind by the move, not here."""
    old = _mapping(folder / PROJECT_FILE) if (folder / PROJECT_FILE).exists() else {}
    if old is None:
        raise ValueError(f"{folder / PROJECT_FILE} cannot be read, so nothing was moved.")
    new = _mapping(local / PROJECT_FILE) if (local / PROJECT_FILE).exists() else None
    added = {k: v for k, v in (new or {}).items() if k in KNOWN_KEYS and k not in old}
    _check_settings_size({**old, **added}, link)
    if local.is_dir():
        for rel in _files(local):
            if any(len(part.encode("utf-8")) > MAX_NAME_BYTES for part in rel.parts):
                raise ValueError(
                    f"{rel} has a name longer than {MAX_NAME_BYTES} bytes, so nothing was moved."
                )
