"""The session start lines about the parents and the children of the project: named with their memory counts, never
loaded into the text (ADR 0047). Counts come from file names, so the session start stays fast."""

from __future__ import annotations

from typing import TYPE_CHECKING

from memory_cli.memories import children, locations, parents

if TYPE_CHECKING:
    from collections.abc import Mapping
    from pathlib import Path

CHILDREN_LISTED = 5  # more children than this are summarized in one count


def parents_line(cwd: Path, env: Mapping[str, str]) -> str | None:
    found = parents.find_parents(cwd, env).paths
    if not found:
        return None
    names = (label.removeprefix("parent: ") for label in parents.parent_labels(found))
    counts = (children.live_file_count(locations.memory_folder(p, env)) for p in found)
    listed = ", ".join(f"{n} ({c} memories)" for n, c in zip(names, counts, strict=True))
    return f"Parent projects: {listed}; mem search includes them."


def children_line(project: Path, env: Mapping[str, str]) -> str | None:
    reachable = [c for c in children.find_children(project, env) if c.folder is not None]
    if not reachable:
        return None
    counts = [children.live_file_count(c.folder) for c in reachable if c.folder is not None]
    if len(reachable) <= CHILDREN_LISTED:
        listed = ", ".join(
            f"{c.name} ({n} memories)" for c, n in zip(reachable, counts, strict=True)
        )
        return f"Child projects: {listed}; mem search --children <query> reads them."
    return (
        f"{len(reachable)} child projects with {sum(counts)} memories in all; "
        "mem projects children lists them."
    )
