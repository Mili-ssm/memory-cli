"""Parents of a project: the folders above it that hold a `.memory/`, nearest first.

Resolution only, nothing is loaded here (workspaces design, § Resolution rules 3, 5 and 6; ADR 0047)."""

from __future__ import annotations

import os
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.memories.locations import (
    _main_worktree,
    project_key,
    project_root,
    read_registry,
)
from memory_cli.memories.model import PROJECT_DIR
from memory_cli.memories.sightings import edge_entry, sighting

if TYPE_CHECKING:
    from collections.abc import Iterable, Mapping

WORKSPACE_FILE = "workspace.toml"
NESTED_MIN_KEYS = 2  # an edge joins two project keys
GIT_TIMEOUT = 2.0  # seconds, per git call: the session start text has a hard limit


@dataclass(frozen=True)
class Parents:
    """The parent folders, nearest first, and the lines to tell the owner (a broken `workspace.toml`)."""

    paths: tuple[Path, ...]
    messages: tuple[str, ...]


NO_PARENTS = Parents((), ())


def _walks_up(folder: Path) -> tuple[bool, str | None]:
    """Whether the walk goes on above `folder`, from its `.memory/workspace.toml`; the message when that file is
    broken, which fails closed. A missing file or a missing `parents` key lets the walk go on."""
    file = folder / PROJECT_DIR / WORKSPACE_FILE
    try:
        data = tomllib.loads(file.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return True, None
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        return False, f"{file} cannot be read, so its parents are not loaded: {exc}"
    flag = data.get("parents", True)
    if isinstance(flag, bool):
        return flag, None
    return False, f"{file}: `parents` must be true or false, so its parents are not loaded"


def _usable_memory(folder: Path) -> bool:
    """A `.memory/` that is a real folder owned by the current user."""
    mem = folder / PROJECT_DIR
    try:
        info = mem.lstat()
    except OSError:
        return False
    return mem.is_dir() and not mem.is_symlink() and info.st_uid == os.getuid()


def _through_main_worktree(folder: Path) -> Path:
    """`folder` itself, or the main worktree when it is the top of a linked one (its `.git` is a file)."""
    if (folder / ".git").is_file():
        main = _main_worktree(folder, GIT_TIMEOUT)
        if main is not None:
            return main.resolve()
    return folder


def _project_below_home(cwd: Path, env: Mapping[str, str], home: Path) -> Path | None:
    root = project_root(cwd, env, GIT_TIMEOUT)
    if root is None:
        return None
    project = root.resolve()
    return project if home in project.parents else None


def find_parents(cwd: Path, env: Mapping[str, str]) -> Parents:
    """The parents of the project found from `cwd`; none without a project, in a sandbox, outside home,
    or when `parents = false` says so."""
    home = Path(env.get("HOME") or Path.home()).resolve()
    project = None if env.get("MEM_SANDBOX") == "1" else _project_below_home(cwd, env, home)
    if project is None:
        return NO_PARENTS
    goes_on, message = _walks_up(project)
    found: list[Path] = []
    messages = [message] if message else []
    for folder in project.parents if goes_on else ():
        if folder == home:
            break
        mapped = _through_main_worktree(folder)
        # a linked worktree can map to the project itself, or to a main worktree outside home
        if mapped in {project, *found} or home not in mapped.parents or not _usable_memory(mapped):
            continue
        found.append(mapped)
        goes_on, message = _walks_up(mapped)
        messages.extend([message] if message else [])
        if not goes_on:
            break
    return Parents(tuple(found), tuple(messages))


def _data_dir(env: Mapping[str, str]) -> Path | None:
    """The folder that holds the registry: the same rule as `commands.common.data_dir`, which this layer cannot import."""
    if env.get("MEM_DATA"):
        return Path(env["MEM_DATA"])
    if env.get("XDG_STATE_HOME"):
        return Path(env["XDG_STATE_HOME"]) / "agent-memory"
    return Path(env["HOME"]) / ".local" / "state" / "agent-memory" if env.get("HOME") else None


def _known_projects(env: Mapping[str, str]) -> dict[str, Path]:
    """project key -> folder, for the registered projects and the current one."""
    try:
        paths = [Path(v["path"]) for v in read_registry(_data_dir(env)).values()]
    except ValueError:
        paths = []
    current = project_root(Path.cwd(), env, GIT_TIMEOUT)
    return {project_key(p): p for p in [*paths, *([current] if current else [])]}


def edge_entries(sources: Iterable[str], env: Mapping[str, str]) -> list[str]:
    """The edge entries `sources` lack: for each project key the sightings name, the parents of its folder (found
    through the registry and the current project) that are also named. Position and `parents = false` decide, never
    a file cap or the time budget. Nothing in a sandbox or without a second key."""
    held = list(sources)
    keys = list(dict.fromkeys(f[1] for f in map(sighting, held) if f and f[1]))
    if len(keys) < NESTED_MIN_KEYS or env.get("MEM_SANDBOX") == "1":
        return []
    known = _known_projects(env)
    out: list[str] = []
    for key in keys:
        folder = known.get(key)
        if folder is None:
            continue
        for parent in find_parents(folder, {**env, "MEM_PROJECT": str(folder)}).paths:
            ancestor = project_key(parent)
            entry = edge_entry(key, ancestor)
            if ancestor in keys and ancestor != key and entry not in held and entry not in out:
                out.append(entry)
    return out
