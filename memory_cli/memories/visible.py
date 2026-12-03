"""The memories visible from a working folder, in one order: the project, its parents nearest first, the global
folder; the children only for a writer that must name a holder.

The read lists (`read_lists`) and the writers' scopes (`scopes`) share `own_folders`; the handlers in `commands`
keep the messages and refusals."""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.memories.children import find_children, load_child_memories
from memory_cli.memories.locations import memories_root, memory_folder, project_root
from memory_cli.memories.parents import find_parents, load_parent_memories
from memory_cli.memories.parse import load_memories

if TYPE_CHECKING:
    from collections.abc import Mapping

    from memory_cli.memories.children import Child
    from memory_cli.memories.model import Memory
    from memory_cli.memories.parents import ParentMemories


def working_folder() -> Path | None:
    """The working folder, None when it cannot be read: the callers then see no project and no parents."""
    try:
        return Path.cwd()
    except OSError:
        return None


def current_project(cwd: Path | None, env: Mapping[str, str]) -> Path | None:
    """The project root at `cwd`; None outside a project or when the working folder cannot be read."""
    if cwd is None:
        return None
    try:
        return project_root(cwd, env)
    except OSError:
        return None


def own_folders(
    cwd: Path | None, env: Mapping[str, str], store: Path | None
) -> tuple[Path | None, Path | None]:
    """The memory folders of the project at `cwd` (None outside a project) and of the global scope."""
    project = current_project(cwd, env)
    return (memory_folder(project, env) if project else None), memories_root(env, store)


def parent_lists(
    cwd: Path | None, env: Mapping[str, str]
) -> tuple[list[ParentMemories], tuple[str, ...]]:
    """The parents' memories nearest first, labelled `parent: <folder>`, and the resolver's messages for the
    caller to print; none when the folders cannot be read."""
    if cwd is None:
        return [], ()
    try:
        return load_parent_memories(cwd, env)
    except OSError:
        return [], ()


def read_lists(
    cwd: Path, env: Mapping[str, str], store: Path | None
) -> tuple[list[tuple[str, list[Memory]]], tuple[str, ...]]:
    """(label, memories) of the project, each parent nearest first, then global; with the parents' messages."""
    project, global_ = own_folders(cwd, env, store)
    own = load_memories(project, "project")
    parents, messages = parent_lists(cwd, env)
    lists = [
        ("project", own),
        *((p.label, p.memories) for p in parents),
        ("global", load_memories(global_, "global")),
    ]
    return lists, messages


def search_lists(
    cwd: Path | None,
    env: Mapping[str, str],
    store: Path | None,
    *,
    children: bool,
    exclude: set[Path],
) -> tuple[list[tuple[str, list[Memory]]], tuple[str, ...]]:
    """(label, memories) in the order `mem search` prints them: the project, each parent nearest first, the
    children when asked (`child: <name>`), then global; with the parents' messages. The parents' and children's
    records at the resolved paths in `exclude` are left out: a project asked for by name prints once, as that one."""

    def kept(found: list[Memory]) -> list[Memory]:
        return [m for m in found if m.path.resolve() not in exclude]

    project, global_ = own_folders(cwd, env, store)
    parents, messages = parent_lists(cwd, env)
    root = current_project(cwd, env) if children else None
    kids = load_child_memories(find_children(root, env)) if root is not None else []
    lists = [
        ("project", load_memories(project, "project")),
        *((p.label, kept(p.memories)) for p in parents),
        *((label, kept(found)) for label, found in kids),
        ("global", load_memories(global_, "global")),
    ]
    return lists, messages


def scopes(cwd: Path, env: Mapping[str, str], store: Path | None) -> dict[str, dict[str, Memory]]:
    """The memories of the project and the global scope by handle."""
    project, global_ = own_folders(cwd, env, store)
    return {
        "project": {m.handle: m for m in load_memories(project, "project")},
        "global": {m.handle: m for m in load_memories(global_, "global")},
    }


def parent_holders(cwd: Path, env: Mapping[str, str]) -> dict[str, Path]:
    """The nearest parent folder whose memories hold each handle; every parent is read whole (no size limit),
    because a writer must name the holder."""
    holders: dict[str, Path] = {}
    for parent in find_parents(cwd, env).paths:
        for m in load_memories(memory_folder(parent, env), "project"):
            holders.setdefault(m.handle, parent)
    return holders


def child_holders(cwd: Path, env: Mapping[str, str]) -> dict[str, Child]:
    """The child project whose memories hold each handle; none outside a project."""
    project = current_project(cwd, env)
    if project is None:
        return {}
    found = find_children(project, env)
    by_label = {f"child: {c.name}": c for c in found}
    holders: dict[str, Child] = {}
    for label, memories in load_child_memories(found):
        for m in memories:
            holders.setdefault(m.handle, by_label[label])
    return holders
