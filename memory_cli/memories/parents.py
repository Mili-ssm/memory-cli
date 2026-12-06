"""Parents of a project: the folders above it that hold a memory folder (`.memory/` or linked), nearest first.

Resolution only, nothing is loaded here (workspaces design, § Resolution rules 3, 5 and 6; ADR 0047)."""

from __future__ import annotations

import sys
import time
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core import config
from memory_cli.core.platform import modes
from memory_cli.core.platform.files import is_link
from memory_cli.memories.locations import (
    LinkUnreachableError,
    _main_worktree,
    mark_repository,
    memory_folder,
    project_key,
    project_root,
    read_registry,
    tracked_memories,
)
from memory_cli.memories.parse import load_memories_within
from memory_cli.memories.project_file import read_small_file
from memory_cli.memories.sightings import edge_entry, sighting

if TYPE_CHECKING:
    from collections.abc import Iterable, Mapping

    from memory_cli.memories.model import Memory

WORKSPACE_FILE = "workspace.toml"
NESTED_MIN_KEYS = 2  # an edge joins two project keys
GIT_TIMEOUT = 2.0  # seconds, per git call: the session start text has a hard limit
MAX_PARENT_FILES = (
    2000  # `*.md` files per parent, counted before any is parsed (about 0.07 ms a file)
)
# Shared by all parents, checked between files; a parent that does not fit is dropped with one stderr line. One parent of
# 2,000 records loads in p50 77 ms, p95 84-124 ms on Linux; a slow Windows runner once dropped parents at 0.25 s (#44).
PARENT_BUDGET_SECONDS = 0.25
BUDGET_TEST_VARIABLE = (
    "MEM_TEST_PARENT_BUDGET_MS"  # milliseconds; honored only with MEM_TEST_CLOCK=1, like MEM_TODAY
)


@dataclass(frozen=True)
class Parents:
    """The parent folders, nearest first, and the lines to tell the owner (a broken `workspace.toml`)."""

    paths: tuple[Path, ...]
    messages: tuple[str, ...]


NO_PARENTS = Parents((), ())


def _walks_up(folder: Path, env: Mapping[str, str]) -> tuple[bool, str | None]:
    """Whether the walk goes on above `folder`, from the `workspace.toml` in its memory folder (linked or local);
    the message when that file is broken, which fails closed. A missing file or a missing `parents` key lets the
    walk go on."""
    try:
        file = memory_folder(folder, env) / WORKSPACE_FILE
    except LinkUnreachableError as exc:  # fails closed: the walk stops and the owner is told
        return False, f"its parents are not loaded: {exc}"
    text, problem = read_small_file(file)  # the file may come from a cloned repository
    if problem is not None:
        return False, f"{file} cannot be read, so its parents are not loaded: {problem}"
    if text is None:
        return True, None
    try:
        data = tomllib.loads(text)
    except tomllib.TOMLDecodeError as exc:
        return False, f"{file} cannot be read, so its parents are not loaded: {exc}"
    flag = data.get("parents", True)
    if isinstance(flag, bool):
        return flag, None
    return False, f"{file}: `parents` must be true or false, so its parents are not loaded"


def _usable_memory(folder: Path, env: Mapping[str, str]) -> bool:
    """A memory folder (linked or local) that is a real folder owned by the current user. A linked folder that
    cannot be reached is not usable: the walk goes on above it."""
    try:
        mem = memory_folder(folder, env)
        info = mem.lstat()
    except (OSError, LinkUnreachableError):
        return False
    return mem.is_dir() and not is_link(mem) and modes.owned_by_me(info)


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
    goes_on, message = _walks_up(project, env)
    found: list[Path] = []
    messages = [message] if message else []
    for folder in project.parents if goes_on else ():
        if folder == home:
            break
        mapped = _through_main_worktree(folder)
        # a linked worktree can map to the project itself, or to a main worktree outside home
        if (
            mapped in {project, *found}
            or home not in mapped.parents
            or not _usable_memory(mapped, env)
        ):
            continue
        found.append(mapped)
        goes_on, message = _walks_up(mapped, env)
        messages.extend([message] if message else [])
        if not goes_on:
            break
    return Parents(tuple(found), tuple(messages))


def _known_projects(env: Mapping[str, str]) -> dict[str, Path]:
    """project key -> folder, for the registered projects and the current one."""
    try:
        paths = [Path(v["path"]) for v in read_registry(config.data_dir(env)).values()]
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


@dataclass(frozen=True)
class ParentMemories:
    """The memories of one parent, loaded with scope "project", under the label that names it in output."""

    label: str
    memories: list[Memory]


def parent_labels(paths: Iterable[Path]) -> list[str]:
    """`parent: <folder name>` for each path; two paths with the same name get the shortest path tail that tells
    them apart (`parent: a/ws`)."""
    folders = list(paths)
    depth = [1] * len(folders)
    for i, folder in enumerate(folders):
        for n in range(1, len(folder.parts) + 1):
            tails = {
                f.parts[-n:] for j, f in enumerate(folders) if j != i and f.name == folder.name
            }
            depth[i] = n
            if folder.parts[-n:] not in tails:
                break
    return [f"parent: {'/'.join(f.parts[-n:])}" for f, n in zip(folders, depth, strict=True)]


def _git_above(folder: Path) -> bool:
    return any((p / ".git").exists() for p in (folder, *folder.parents))


def marked_tracked(folder: Path, memories: list[Memory]) -> list[Memory]:
    """The records git tracks in `folder` marked `from repository`. No `.git` above: nothing is tracked. `.git`
    present and git failing or timing out: everything counts as tracked."""
    if not _git_above(folder):
        return memories
    return mark_repository(memories, tracked_memories(folder, failed=None))


def mark_if_parent(
    memories: list[Memory], project: Path, cwd: Path, env: Mapping[str, str]
) -> list[Memory]:
    """The records of `project`, named by the caller, marked as in a parent list when it is a parent of the project
    at `cwd`, loaded there or dropped over a limit: a tracked parent record shows its mark however it is asked for."""
    folder = project.resolve()
    return marked_tracked(folder, memories) if folder in find_parents(cwd, env).paths else memories


def parent_budget(env: Mapping[str, str]) -> float:
    """PARENT_BUDGET_SECONDS, or the test-only override a gated environment names."""
    value = env.get(BUDGET_TEST_VARIABLE, "")
    if env.get("MEM_TEST_CLOCK") == "1" and value.isascii() and value.isdigit():
        return int(value) / 1000
    return PARENT_BUDGET_SECONDS


def load_parent_memories(
    cwd: Path, env: Mapping[str, str]
) -> tuple[list[ParentMemories], tuple[str, ...]]:
    """The memories of the parents of the project at `cwd`, nearest first, and the resolver's messages. A parent
    with more than MAX_PARENT_FILES files, or one that does not load within PARENT_BUDGET_SECONDS (shared by all),
    is dropped whole with one line on stderr naming its folder."""
    found = find_parents(cwd, env)
    started = time.monotonic()
    budget = parent_budget(env)

    def out_of_time() -> bool:
        return time.monotonic() - started > budget

    loaded: list[ParentMemories] = []
    for folder, label in zip(found.paths, parent_labels(found.paths), strict=True):
        memories = load_memories_within(
            memory_folder(folder, env), "project", MAX_PARENT_FILES, out_of_time
        )
        if memories is None:
            print(
                f"mem: the parent {folder} is not loaded: over {MAX_PARENT_FILES} files or {budget * 1000:.0f} ms",
                file=sys.stderr,
            )
            continue
        loaded.append(ParentMemories(label, marked_tracked(folder, memories)))
    return loaded, found.messages
