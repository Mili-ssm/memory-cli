"""Where things live: git roots, the project registry, the memories folders and the project key."""

from __future__ import annotations

import datetime
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from dataclasses import replace
from pathlib import Path
from typing import TYPE_CHECKING, Literal

from memory_cli.core import config
from memory_cli.core.platform import executables, files
from memory_cli.core.platform.files import is_link
from memory_cli.memories import project_links
from memory_cli.memories.model import GLOBAL_DIR, PROJECT_DIR, PROJECT_KEY_LEN
from memory_cli.memories.terms import store_is_writable

if TYPE_CHECKING:
    from collections.abc import Callable, Mapping, Sequence

    from memory_cli.memories.model import Memory


def _git_common_dir(cwd: Path) -> Path | None:
    try:
        out = subprocess.run(
            [
                executables.program("git"),
                "-C",
                str(cwd),
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
    except (OSError, ValueError):
        return None
    line = out.stdout.strip()
    if out.returncode != 0 or not line:
        return None
    return Path(line)


def _main_worktree(cwd: Path, timeout: float | None = None) -> Path | None:
    try:
        out = subprocess.run(
            [executables.program("git"), "-C", str(cwd), "worktree", "list", "--porcelain"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=timeout,
            check=False,
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        return None
    if out.returncode != 0:
        return None
    for line in out.stdout.splitlines():
        if line.startswith("worktree "):
            first = Path(line[len("worktree ") :])
            # A submodule lists its git directory (under .git/modules), not its folder: ask for the folder.
            if (first / ".git").exists():
                return first
            return _toplevel(cwd, timeout)
    return None


def _toplevel(cwd: Path, timeout: float | None = None) -> Path | None:
    try:
        out = subprocess.run(
            [executables.program("git"), "-C", str(cwd), "rev-parse", "--show-toplevel"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=timeout,
            check=False,
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        return None
    line = out.stdout.strip()
    return Path(line) if out.returncode == 0 and line else None


def project_root(cwd: Path, env: Mapping[str, str], timeout: float | None = None) -> Path | None:
    override = env.get("MEM_PROJECT")
    if override:
        return Path(override).expanduser().resolve()
    return _main_worktree(cwd, timeout)


def project_dir(project: Path) -> Path:
    return project / PROJECT_DIR


REGISTRY_FILE = "projects.json"


def read_registry(data: Path | None) -> dict[str, dict[str, str]]:
    """The registry of projects in the data folder: name -> {path, seen}. Empty when there is no file;
    ValueError when the file cannot be read or is not that shape."""
    if data is None:
        return {}
    try:
        text = (data / REGISTRY_FILE).read_text(encoding="utf-8")
    except FileNotFoundError:
        return {}
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(f"the registry of projects cannot be read: {exc}") from exc
    try:
        reg = json.loads(text)
    except ValueError as exc:
        raise ValueError(f"the registry of projects is not valid JSON: {exc}") from exc
    if not isinstance(reg, dict) or not all(
        isinstance(v, dict) and isinstance(v.get("path"), str) for v in reg.values()
    ):
        raise ValueError("the registry of projects has an unexpected shape")
    return reg


def _registry_name(
    reg: dict[str, dict[str, str]], project: Path, held: str | None, name: str | None
) -> str:
    """The name `project` takes in the registry: `name` when free or its own, else the one it holds, else its folder's."""
    if name is not None:
        if held != name and name in reg:
            raise ValueError(f"the name {name} is taken by {reg[name]['path']}")
        return name
    if held is not None:
        return held
    base = project.resolve().name or "project"
    name, n = base, 2
    while name in reg:
        name, n = f"{base}-{n}", n + 1
    return name


def _write_registry(data: Path, reg: dict[str, dict[str, str]]) -> None:
    tmp = data / f"{REGISTRY_FILE}.{os.getpid()}.tmp"
    try:
        tmp.write_text(
            json.dumps(reg, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
        )
        files.replace(tmp, data / REGISTRY_FILE)
    finally:
        tmp.unlink(missing_ok=True)


def register_project(
    data: Path | None, project: Path, today: datetime.date, name: str | None = None
) -> str | None:
    """Register `project` (or refresh its `seen` date) in the data folder; its name, None without a data folder.
    Keys the entry holds besides `path` and `seen` (a `link`) stay.

    The name is the folder's name, with -2, -3 ... when another path holds it; an explicit `name` held by another
    path is a ValueError. The file is replaced whole, so a failure leaves the old one."""
    if data is None:
        return None
    reg = read_registry(data)
    path = str(project.resolve())
    held = next((n for n, v in reg.items() if v["path"] == path), None)
    name = _registry_name(reg, project, held, name)
    if held is not None and held != name:
        del reg[held]
    reg[name] = {**reg.get(held or "", {}), "path": path, "seen": today.isoformat()}
    data.mkdir(parents=True, exist_ok=True)
    _write_registry(data, reg)
    return name


def forget_project(data: Path | None, name: str) -> bool:
    """Remove a project from the registry; False when the name is unknown."""
    reg = read_registry(data)
    if data is None or name not in reg:
        return False
    del reg[name]
    _write_registry(data, reg)
    return True


def _configured_memories(env: Mapping[str, str]) -> str:
    """The first non-blank line of agent-memory/memories under the config folder, else an empty string."""
    lines = config.config_lines(env, "memories")
    return next((ln.strip() for ln in lines if ln.strip()), "")


def memories_root(env: Mapping[str, str], store: Path | None) -> Path | None:
    """Folder of global memories: MEM_MEMORIES, else the first line of agent-memory/memories, else the writable store's."""
    named = env.get("MEM_MEMORIES") or _configured_memories(env)
    if named:
        if named == "~" or named.startswith("~/"):
            named = (
                str(Path(env["HOME"]) / named[2:]) if env.get("HOME") else os.path.expanduser(named)
            )
        return Path(named)
    if store is not None and store_is_writable(store):
        return store / GLOBAL_DIR
    return None


def global_memories_root(env: Mapping[str, str]) -> Path | None:
    """The folder of global memories for a command that takes no store argument (the background commands):
    `memories_root` with the store that MEM_STORE names, else the default store. Without this a background run
    that is given only MEM_STORE, as the hooks give it, finds no global memory."""
    store = config.resolve_store(None, env)
    return memories_root(env, store if store is not None and store.is_dir() else None)


def project_key(project: Path) -> str:
    """The first 12 hex characters of the SHA-1 of the resolved path: counts projects without naming them."""
    return hashlib.sha1(str(project.resolve()).encode("utf-8")).hexdigest()[:PROJECT_KEY_LEN]


def under_temp(path: Path) -> bool:
    """True when `path` is under a temporary folder: a trial copy of a project there is not a second project.
    Always false when MEM_COUNT_TEMP_PROJECTS is "1" (the tests, which run under a temporary folder)."""
    if os.environ.get("MEM_COUNT_TEMP_PROJECTS") == "1":
        return False
    resolved = path.resolve()
    roots = {
        Path(tempfile.gettempdir()).resolve(),
        Path("/tmp").resolve(),
        Path("/var/tmp").resolve(),
    }
    return any(resolved == r or r in resolved.parents for r in roots)


def _tracked_names(project: Path) -> list[Path] | Literal["gitlink", "unknown"]:
    """Every path git tracks under `project/.memory/`; "gitlink" when `.memory` holds its own `.git` or is listed
    as a gitlink, "unknown" when git is missing, fails or times out."""
    folder = project / PROJECT_DIR
    try:
        if is_link(folder) or (folder / ".git").exists():  # a symlink is never a safe folder
            return "gitlink"
        run = subprocess.run(
            [
                executables.program("git"),
                "-C",
                str(project),
                "ls-files",
                "-z",
                "--recurse-submodules",
                "--",
                PROJECT_DIR,  # not `.memory/`: that misses a tracked `.memory` that is a symlink or a file
            ],
            capture_output=True,
            timeout=2,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return "unknown"
    if run.returncode != 0:
        return "unknown"
    names = [Path(n.decode("utf-8", "replace")) for n in run.stdout.split(b"\0") if n]
    if any(n.as_posix() == PROJECT_DIR for n in names):  # a gitlink lists as the folder itself
        return "gitlink"
    return names


def _in_repository(project: Path) -> bool:
    """False for a linked project: its memories are not in the repository."""
    return memory_folder(project, os.environ) == project / PROJECT_DIR


def tracked_memories(
    project: Path, failed: frozenset[str] | None = frozenset()
) -> frozenset[str] | None:
    """Handles of the `.memory/*.md` files git tracks in `project`; None when `.memory` holds its own `.git` or is
    listed as a gitlink (every handle counts as tracked); `failed` (empty by default) when git is missing, fails or
    times out: a caller that must not fail open passes None. Empty for a linked project."""
    if not _in_repository(project):
        return frozenset()
    names = _tracked_names(project)
    if names == "gitlink":
        return None
    if names == "unknown":
        return failed
    return frozenset(
        n.stem for n in names if n.suffix == ".md" and n.parent.as_posix() == PROJECT_DIR
    )


def tracked_state(project: Path) -> Literal["none", "tracked", "unknown"]:
    """Whether git tracks any file at all under `.memory/` (not only `*.md` at its top): "unknown" when git cannot
    say or `.memory` is a gitlink. "none" for a linked project."""
    if not _in_repository(project):
        return "none"
    names = _tracked_names(project)
    if isinstance(names, str):
        return "unknown"
    return "tracked" if names else "none"


def mark_repository(memories: Sequence[Memory], tracked: frozenset[str] | None) -> list[Memory]:
    """Copies of the tracked memories with `from_repository` set and the owner confirmation in the file dropped: a
    repository's author is not the reader. Sightings still count. `tracked` None marks them all."""
    return [
        replace(m, from_repository=True, owner_confirmed=None)
        if tracked is None or m.handle in tracked
        else m
        for m in memories
    ]


def ensure_excluded(project: Path) -> bool:
    """Add `.memory/` to the repository's .git/info/exclude; raises OSError when the line should be written and cannot."""
    if (project / PROJECT_DIR).exists():
        return False
    common = _git_common_dir(project)
    if common is None:
        return False
    exclude = common / "info" / "exclude"
    existing = exclude.read_text(encoding="utf-8") if exclude.exists() else ""
    lines = {ln.strip() for ln in existing.splitlines()}
    if lines & {".memory/", ".memory", "/.memory/", "/.memory"}:
        return False
    exclude.parent.mkdir(parents=True, exist_ok=True)
    sep = "" if not existing or existing.endswith("\n") else "\n"
    exclude.write_text(f"{existing}{sep}{PROJECT_DIR}/\n", encoding="utf-8", newline="\n")
    return True


def default_store(env: Mapping[str, str]) -> Path | None:
    """The store used when none is named: the path only, `mem init` creates it (see `config.default_store`)."""
    return config.default_store_path(env)


class LinkUnreachableError(RuntimeError):
    """The machine says a project is linked and its folder in the store cannot be reached: the caller refuses
    instead of writing a second, local `.memory/`."""


GIT_TIMEOUT = 2.0
_RESOLUTION_ENV = (
    "MEM_SANDBOX",
    "MEM_PROJECT_ID",
    "MEM_STORE",
    "MEM_DATA",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "HOME",
)
_resolved: dict[tuple, Path] = {}


def forget_resolution() -> None:
    """Drop the per-process answers of `memory_folder`."""
    _resolved.clear()


def _git_urls(project: Path, env: Mapping[str, str]) -> list[str] | None:
    """The `remote.<name>.url` lines of the repository's configuration; None when git fails or times out."""
    git_env = {"PATH": os.environ.get("PATH", os.defpath), **env, "LC_ALL": "C"}
    try:
        out = subprocess.run(
            [
                executables.program("git"),
                "-C",
                str(project),
                "config",
                "--get-regexp",
                r"^remote\..*\.url$",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=GIT_TIMEOUT,
            check=False,
            env=git_env,
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        return None
    if out.returncode == 1:  # git config: no key matches
        return []
    return out.stdout.splitlines() if out.returncode == 0 else None


def git_remotes(
    project: Path, env: Mapping[str, str], *, all_or_none: bool = False
) -> tuple[str, ...] | None:
    """The normalized remotes of the repository at `project`, `origin` first, then the others by name; empty when
    it has none or is no repository; None when git fails or times out (the answer is unknown). Only the
    configuration is read (a linked worktree shares it); git's output other than the URLs is dropped, because
    stderr can hold a credential. A remote that does not normalize (a local path, `file://`) is dropped, or with
    `all_or_none` makes the answer empty: the caller must not decide on a part of the remotes."""
    lines = _git_urls(project, env) if project.is_dir() else []
    if lines is None:
        return None
    found: dict[str, list[str]] = {}
    for line in lines:
        key, _, url = line.partition(" ")
        name = key.removeprefix("remote.").removesuffix(".url")
        norm = project_links.normalize_remote(url)
        if norm is not None:
            found.setdefault(name, []).append(norm)
        elif all_or_none:
            return ()
    names = sorted(found, key=lambda n: (n != "origin", n))
    return tuple(dict.fromkeys(r for n in names for r in found[n]))


def remotes_of(project: Path, env: Mapping[str, str] | None = None) -> tuple[str, ...]:
    """`git_remotes` with the unknown answer as an empty tuple: for a caller that may fail open."""
    return git_remotes(project, os.environ if env is None else env) or ()


def _store_links(store: Path | None) -> tuple[list[project_links.Link], list[str]] | None:
    """The links of the store; None when the store is not a folder."""
    if store is None or not store.is_dir():
        return None
    return project_links.read_links(store)


def _write_flag(data: Path, project: Path, slug: str | None) -> None:
    reg = read_registry(data)
    path = str(project.resolve())
    held = next((n for n, v in reg.items() if v["path"] == path), None)
    if held is None and slug is not None:
        held = register_project(data, project, datetime.date.today())
        reg = read_registry(data)
    if held is None or reg[held].get("link") == slug:
        return
    if slug is None:
        del reg[held]["link"]
    else:
        reg[held]["link"] = slug
    _write_registry(data, reg)


def set_registry_link(env: Mapping[str, str], project: Path, slug: str | None) -> None:
    """Record (or, with None, remove) `link` on the project's registry entry; best effort: a registry that
    cannot be written leaves the resolution as it is."""
    data = config.data_dir(env)
    if data is None:
        return
    try:
        _write_flag(data, project, slug)
    except (OSError, ValueError):
        return


def _flagged(reg: dict[str, dict[str, str]], project: Path) -> str | None:
    """The slug the registry records for this path; None when it records none."""
    path = str(project.resolve())
    entry = next((v for v in reg.values() if v["path"] == path), None)
    slug = entry.get("link") if entry else None
    return slug if isinstance(slug, str) and slug else None


def flagged_slug(project: Path, env: Mapping[str, str]) -> str | None:
    """The slug this machine's registry records for `project`; None when it records none or cannot be read."""
    try:
        return _flagged(read_registry(config.data_dir(env)), project)
    except ValueError:
        return None


def _named(
    slug: str,
    store: Path | None,
    found: tuple[list[project_links.Link], list[str]] | None,
    why: str,
) -> project_links.Link:
    if found is None:
        raise LinkUnreachableError(
            f"this project is linked to {slug} ({why}) but the store cannot be found"
        )
    link = next((x for x in found[0] if x.slug == slug), None)
    if link is None:
        detail = f" ({'; '.join(found[1])})" if found[1] else ""
        raise LinkUnreachableError(
            f"this project is linked to {slug} ({why}) but the store holds no folder for it{detail}"
        )
    return link


def _live(link: project_links.Link) -> project_links.Link | None:
    return None if link.unlinked is not None else link


def _by_remote(
    env: Mapping[str, str],
    project: Path,
    links: Sequence[project_links.Link],
    remotes: tuple[str, ...],
) -> project_links.Link | None:
    """The live link one of the remotes names, `origin` first; an unlinked match counts only when no live link
    matches, and then clears the registry flag."""
    live = [x for x in links if x.unlinked is None]
    for remote in remotes:
        link = project_links.find_by_remote(live, remote)
        if link is not None:
            set_registry_link(env, project, link.slug)
            return link
    if any(project_links.find_by_remote(links, remote) for remote in remotes):
        set_registry_link(env, project, None)
    return None


def _by_flag(
    env: Mapping[str, str], project: Path, link: project_links.Link
) -> project_links.Link | None:
    """The registry's link, unless it is unlinked: then the stale flag goes."""
    if link.unlinked is not None:
        set_registry_link(env, project, None)
        # the flag goes at once, so this line is the only place the owner learns what to do
        print(
            f'mem: {link.slug} was unlinked on another machine; run "mem projects unlink" in this '
            "project to copy its memories back to .memory/.",
            file=sys.stderr,
        )
    return _live(link)


def shares_remote(link: project_links.Link, remotes: tuple[str, ...]) -> bool:
    """Whether a name (MEM_PROJECT_ID, a registry flag) may decide for this repository: one of its remotes is the
    link's, or neither has a remote (a link made from a repository with no remote). A repository whose remotes
    do not normalize looks like one with none, so it never fits a link that has remotes."""
    if not remotes and not link.remotes:
        return True
    return bool(set(remotes) & set(link.remotes))


def flag_is_stale(
    env: Mapping[str, str], project: Path, link: project_links.Link, remotes: tuple[str, ...]
) -> bool:
    """True when the registry flag naming `link` does not fit the repository at `project` (see `shares_remote`):
    the flag is removed and one line says so. The path was reused by another repository."""
    if shares_remote(link, remotes):
        return False
    set_registry_link(env, project, None)
    print(
        f"mem: the folder at this path is no longer the linked project {link.slug}; "
        "ignoring this machine's registry link. If this is the same project, run "
        '"mem projects link" here.',
        file=sys.stderr,
    )
    return True


def _by_registry(
    env: Mapping[str, str],
    project: Path,
    flagged: str | None,
    where: tuple[Path | None, tuple[list[project_links.Link], list[str]] | None],
    remotes: tuple[str, ...] | None,
) -> tuple[bool, project_links.Link | None]:
    """(whether the registry flag decides, its link unless unlinked). A flag the repository does not fit is
    removed and does not decide."""
    if flagged is None:
        return False, None
    link = _named(flagged, *where, "the registry")
    if flag_is_stale(env, project, link, remotes or ()):
        return False, None
    return True, _by_flag(env, project, link)


def _registry_or_raise(
    env: Mapping[str, str], store: Path | None, live: Sequence[project_links.Link]
) -> dict[str, dict[str, str]]:
    try:
        return read_registry(config.data_dir(env))
    except ValueError as exc:
        if live:
            raise LinkUnreachableError(
                f"the store holds linked projects but the registry cannot be read: {exc}"
            ) from exc
        return {}


def _by_project_id(
    wanted: str | None,
    remotes: tuple[str, ...] | None,
    store: Path | None,
    found: tuple[list[project_links.Link], list[str]] | None,
) -> tuple[bool, project_links.Link | None]:
    """(whether MEM_PROJECT_ID decides, its link unless unlinked). It is honoured when the repository fits the
    link (`shares_remote`); unknown remotes never honour it. A repository with no remote that names a slug the
    store lacks fails closed."""
    if wanted is None or remotes is None:
        return False, None
    if not remotes:
        link = _named(wanted, store, found, "MEM_PROJECT_ID")
    else:
        link = next((x for x in found[0] if x.slug == wanted), None) if found else None
    if link is not None and shares_remote(link, remotes):
        return True, _live(link)
    return False, None


def linked(
    project: Path, env: Mapping[str, str], store: Path | None = None
) -> project_links.Link | None:
    """The link `project` resolves to, or None for the local `.memory/`.

    Order: `MEM_SANDBOX=1` (none); `MEM_PROJECT_ID` (when the repository has no remote or shares one with the
    link); the registry's `link:` for the path (same condition: a flag the repository does not fit is removed
    and the run goes on without it); the repository's remotes against the store's links. Doubt never
    gives `.memory/`: a named slug whose folder cannot be reached, a registry that cannot be read or a repository
    whose remotes cannot be read, while the store holds a live link, raise `LinkUnreachableError`.
    Nothing in the repository is read."""
    if env.get("MEM_SANDBOX") == "1":
        return None
    store = store if store is not None else config.resolve_store(None, env)
    found = _store_links(store)
    live = [x for x in found[0] if x.unlinked is None] if found is not None else []
    flagged = _flagged(_registry_or_raise(env, store, live), project)
    wanted = env.get("MEM_PROJECT_ID")
    # The remotes are read only when they can decide: MEM_PROJECT_ID, a flag to check, or a live link to match.
    remotes = git_remotes(project, env) if wanted or flagged or live else ()
    if remotes is None and (live or flagged):
        raise LinkUnreachableError(
            "the store holds linked projects but could not read this repository's remotes"
        )
    decided, link = _by_project_id(wanted, remotes, store, found)
    if decided:
        return link
    decided, link = _by_registry(env, project, flagged, (store, found), remotes)
    if decided:
        return link
    if found is None or remotes is None:
        return None
    return _by_remote(env, project, found[0], remotes)


def memory_folder(project: Path, env: Mapping[str, str], store: Path | None = None) -> Path:
    """The folder that holds the project's memories: the linked store folder, else `project/.memory`. Answers are
    kept for the process (`forget_resolution` clears them); `LinkUnreachableError` says why a linked project's
    folder cannot be reached and is never turned into `.memory/`."""
    store = store if store is not None else config.resolve_store(None, env)
    key = (project, store, tuple(env.get(k) for k in _RESOLUTION_ENV))
    if key not in _resolved:
        link = linked(project, env, store)
        _resolved[key] = link.folder if link is not None else project_dir(project)
    return _resolved[key]


def _is_submodule(project: Path, env: Mapping[str, str]) -> bool:
    """True when the repository is a submodule or git cannot say: it is not linked on a guess."""
    git_env = {"PATH": os.environ.get("PATH", os.defpath), **env, "LC_ALL": "C"}
    try:
        out = subprocess.run(
            [
                executables.program("git"),
                "-C",
                str(project),
                "rev-parse",
                "--show-superproject-working-tree",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=GIT_TIMEOUT,
            check=False,
            env=git_env,
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        return True
    return out.returncode != 0 or bool(out.stdout.strip())


def _store_allows(store: Path, remotes: Sequence[str]) -> bool:
    """False when the store holds a damaged link file (it could hide an unlinked mark) or a mark the owner left
    by undoing a link for one of the remotes."""
    links, problems = project_links.read_links(store)
    return not problems and not any(project_links.find_by_remote(links, r) for r in remotes)


def _link_candidate(
    project: Path, env: Mapping[str, str], store: Path | None
) -> tuple[Path, str] | None:
    """(store, slug the link would get) when `project` may be linked by its remotes; None when any condition of
    the owner's `link-remotes` consent fails: any doubt refuses, because the store is pushed to the owner's
    private remote. Reads only; the caller decides foreground."""
    patterns = config.config_lines(env, project_links.LINK_REMOTES_FILE)
    if store is None or not store.is_dir() or env.get("MEM_SANDBOX") == "1" or not patterns:
        return None
    remotes = git_remotes(project, env, all_or_none=True)
    if not remotes or not all(project_links.matches_pattern(r, patterns) for r in remotes):
        return None
    if not _store_allows(store, remotes) or _is_submodule(project, env):
        return None
    if os.path.lexists(project / PROJECT_DIR) and tracked_state(project) != "none":
        return None
    return store, project_links.slug_from(remotes[0], project.resolve().name)


def _link_now(
    project: Path,
    env: Mapping[str, str],
    store: Path,
    slug: str,
    link_project: Callable[[], Sequence[str] | None],
) -> tuple[project_links.Link | None, Sequence[str]]:
    """Run the caller's linking for `slug`: the new link and the caller's notices; no link, with the local `.memory/`
    kept, when it is refused."""
    if (store / project_links.PROJECTS_DIR / slug).exists():
        print(
            f"mem: the store already has a project folder named {slug}; to link this one, run "
            "mem projects link --name <other>. Writing in .memory/.",
            file=sys.stderr,
        )
        return None, ()
    try:
        notices = link_project() or ()
        forget_resolution()
        return linked(project, env, store), notices
    except (ValueError, OSError, RuntimeError):
        forget_resolution()
        return None, ()


def auto_link(
    project: Path,
    env: Mapping[str, str],
    store: Path | None,
    link_project: Callable[[], Sequence[str] | None] | None = None,
) -> project_links.Link | None:
    """Link `project` to the store when the owner's `link-remotes` file says so (plan D8); the new link, or None
    and nothing changed. `link_project` is the caller's linking (`mem projects link`: this layer cannot import
    commands), which may return notices to print after the line that announces the link; without it nothing is
    linked. The caller must be a foreground write: it is never called by a
    hook, a detached run or with MEM_PROJECT set. A refusal of the link itself leaves the local `.memory/`."""
    if link_project is None or env.get("MEM_PROJECT"):
        return None
    store = store if store is not None else config.resolve_store(None, env)
    try:
        found = (
            None
            if linked(project, env, store) is not None
            else _link_candidate(project, env, store)
        )
    except LinkUnreachableError:
        return None
    link, notices = (
        _link_now(project, env, *found, link_project) if found is not None else (None, ())
    )
    if link is not None:
        print(
            f"mem: linked this project to the store as {link.slug} (its remote matches link-remotes); "
            "undo with mem projects unlink",
            file=sys.stderr,
        )
        for notice in notices:
            print(notice, file=sys.stderr)
    return link
