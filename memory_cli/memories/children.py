"""Children of a project: other registered projects whose folder lies strictly inside this project's root and
that have a memory folder (`.memory/` or linked in the store). Found through the machine registry, never by
walking the filesystem; nothing is loaded here except in `load_child_memories`."""

from __future__ import annotations

import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core import config
from memory_cli.memories.locations import (
    LinkUnreachableError,
    flagged_slug,
    linked,
    memory_folder,
    read_registry,
)
from memory_cli.memories.parents import MAX_PARENT_FILES, marked_tracked
from memory_cli.memories.parse import load_memories_within

if TYPE_CHECKING:
    from collections.abc import Mapping

    from memory_cli.memories.model import Memory


@dataclass(frozen=True)
class Child:
    """A child project: its registry name, folder, memory folder (None when a link cannot be reached, with the
    reason in `problem`) and the slug of its link (None for a local `.memory/`)."""

    name: str
    path: Path
    folder: Path | None
    slug: str | None
    problem: str | None = None

    def relative(self, project: Path) -> str:
        return self.path.relative_to(project).as_posix()


def _child(name: str, path: Path, env: Mapping[str, str]) -> Child | None:
    """The child at `path`, None when it has no memory folder."""
    try:
        folder = memory_folder(path, env)
        link = linked(path, env)
    except LinkUnreachableError as exc:
        return Child(name, path, None, flagged_slug(path, env), str(exc))
    slug = link.slug if link is not None else None
    if folder.is_dir():
        return Child(name, path, folder, slug)
    if link is not None:
        return Child(name, path, None, slug, f"the linked folder {folder} is missing")
    return None


def find_children(project: Path, env: Mapping[str, str]) -> list[Child]:
    """The children of `project`, by path. Nothing without a data folder, in a sandbox or when the registry cannot
    be read."""
    if env.get("MEM_SANDBOX") == "1":
        return []
    try:
        registry = read_registry(config.data_dir(env))
    except ValueError:
        return []
    root = project.resolve()
    found = []
    for name, entry in registry.items():
        path = Path(entry["path"])
        if root not in path.parents or not path.is_dir():
            continue
        child = _child(name, path, env)
        if child is not None:
            found.append(child)
    return sorted(found, key=lambda c: c.path)


def load_child_memories(children: list[Child]) -> list[tuple[str, list[Memory]]]:
    """(`child: <name>`, memories) for each child whose folder can be reached, with the repository marks. A child
    that cannot be reached, or holds more than MAX_PARENT_FILES files, is skipped with one line on stderr."""
    loaded = []
    for child in children:
        memories = (
            load_memories_within(child.folder, "project", MAX_PARENT_FILES, lambda: False)
            if child.folder is not None
            else None
        )
        if memories is None:
            why = child.problem or f"over {MAX_PARENT_FILES} files"
            print(f"mem: the child {child.name} is skipped: {why}", file=sys.stderr)
            continue
        loaded.append((f"child: {child.name}", marked_tracked(child.path, memories)))
    return loaded


def live_file_count(folder: Path) -> int:
    """The `*.md` files of a memory folder, counted by name only: the session start text stays fast."""
    try:
        with os.scandir(folder) as entries:
            return sum(1 for e in entries if e.name.endswith(".md") and not e.name.startswith("."))
    except OSError:
        return 0
