"""The `terms`, `projects`, `init` and `history` handlers (A5, ADR 0028): store and project administration."""

from __future__ import annotations

import argparse
import contextlib
import dataclasses
import datetime
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import TYPE_CHECKING, cast

from memory_cli.capture import state as capture_state
from memory_cli.commands import common
from memory_cli.core import auto_state, jobs, safe_io
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import git_run
from memory_cli.core.store_history import sync as history_sync
from memory_cli.memories import locations, merge3, project_links, project_move, records
from memory_cli.syntheses import document

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence


_INIT_ALLOWED = {
    "mem-store.yaml",
    "topics.yaml",
    "literature",
    "knowledge",
    "research",
    "memories",
    "templates",
    "syntheses",
    ".git",
    ".gitignore",
    "README.md",
}


def cmd_init(args: argparse.Namespace) -> int:
    if args.folder is None:
        default = records.default_store(os.environ)
        if default is None:
            print(
                "mem: no folder given and neither XDG_DATA_HOME nor HOME is set.", file=sys.stderr
            )
            return 2
        args.folder = str(default)
    code = _init_store(Path(args.folder).expanduser())
    if code == 0:
        # the list is made again by the first global write
        with contextlib.suppress(OSError):
            records.ensure_terms_file(os.environ)
    return code


def _history_store(args: argparse.Namespace) -> Path | None:
    root = common.resolve_root(args.root, os.environ)
    if root is None or not root.is_dir():
        print(
            common.no_store_message(os.environ)
            if root is None
            else f"mem: the store folder does not exist: {root}",
            file=sys.stderr,
        )
        return None
    return root


def _history_init_folder(args: argparse.Namespace) -> Path | None:
    """The store folder `mem history init` turns into a repository; None after a message on stderr."""
    folder = (
        Path(args.folder).expanduser()
        if args.folder
        else common.resolve_root(args.root, os.environ)
    )
    if folder is None:
        print(common.no_store_message(os.environ), file=sys.stderr)
        return None
    if not folder.is_dir():
        print(f"mem: the store folder does not exist: {folder}", file=sys.stderr)
        return None
    if not records.store_is_writable(folder):
        print(
            f'mem: {folder} is read-only: it has no mem-store.yaml (create a store with "mem init").',
            file=sys.stderr,
        )
        return None
    if git_run.is_repo(folder):
        print(f"mem: {folder} is a git repository already", file=sys.stderr)
        return None
    return folder


def _history_init(args: argparse.Namespace) -> int:
    folder = _history_init_folder(args)
    if folder is None:
        return 2
    try:
        print(history_commit.init(folder) or "nothing to commit")
    except git_run.GitError as exc:
        print(f"mem: history: {exc}", file=sys.stderr)
        return 1
    return 0


def _history_repo(args: argparse.Namespace, hook: bool) -> Path | None:
    """The store when it is a git repository; None otherwise, with a message unless `hook`."""
    store = _history_store(args) if not hook else common.resolve_root(args.root, os.environ)
    if store is None or not store.is_dir():
        return None
    if not git_run.is_repo(store):
        if not hook:
            print(f'mem: {store} is not a git repository (run "mem history init")', file=sys.stderr)
        return None
    return store


def _history_message(args: argparse.Namespace, hook: bool) -> str | Callable[[int], str]:
    """The commit message: `-m`, or a line stamped with the time of the call."""
    if args.message:
        return args.message
    now = datetime.datetime.now()
    label = f"session {args.point}" if hook else "manual commit"
    return lambda n: f"{label} {now:%Y-%m-%d %H:%M}: {n} files"


def _print_commit_notes(held: list[str], pushed: list[str], failed: bool) -> None:
    if pushed:
        print("mem: history: pushed", file=sys.stderr)
    for path in [] if failed else held:
        print(f"held back: {path}", file=sys.stderr)


def _history_commit(args: argparse.Namespace, store: Path, hook: bool, started: float) -> int:
    detached = hook and args.detached
    name = f"session-{args.point}" if hook else ""
    if detached:
        common._log_hook({"hook": name, "phase": "started"})
    if hook and auto_state.run_lock_held(common.data_dir(os.environ), store):
        if detached:
            common._log_hook({
                "hook": name,
                "phase": "done",
                "ms": int((time.monotonic() - started) * 1000),
                "committed": False,
                "failed": False,
            })
        return 0  # an automatic run holds the store: it commits its own work
    message = _history_message(args, hook)
    held: list[str] = []
    pushed: list[str] = []
    commit, failed = common._commit_points(
        store, message, quiet=hook, held=held, pushed=pushed
    )  # the hook is silent; a failure is in the usage log
    if hook:
        common._log_hook({
            "hook": name,
            **({"phase": "done"} if detached else {}),
            "ms": int((time.monotonic() - started) * 1000),
            "committed": commit is not None,
            "failed": failed,
        })
        return 0
    print(commit or "nothing to commit")
    _print_commit_notes(held, pushed, failed)
    return 1 if failed else 0


def _history_log(args: argparse.Namespace, store: Path) -> int:
    try:
        print("\n".join(history_commit.log(store, args.n)))
    except git_run.GitError as exc:
        print(f"mem: history: {exc}", file=sys.stderr)
        return 1
    return 0


def parser_add_registry(sub: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    terms_parser = sub.add_parser(
        "terms", help="manage the terms that must not reach the global scope"
    )
    terms_sub = terms_parser.add_subparsers(dest="terms_command", required=True)
    terms_sub.add_parser("list", help="print hard<TAB>term and soft<TAB>term lines")
    terms_add = terms_sub.add_parser("add", help="add a term to the list")
    terms_add.add_argument("term")
    terms_add.add_argument(
        "--soft",
        action="store_true",
        help="a soft term: the owner must approve a write that holds it",
    )
    terms_add.add_argument(
        "--kind",
        choices=records.TERM_KINDS,
        help="with --soft: only for this kind of memory, or note or synthesis",
    )
    terms_remove = terms_sub.add_parser(
        "remove", help="remove every line that holds exactly this term"
    )
    terms_remove.add_argument("term")
    terms_parser.set_defaults(func=cmd_terms)
    projects_parser = sub.add_parser(
        "projects", help="the local registry of projects whose memories can be searched"
    )
    projects_sub = projects_parser.add_subparsers(dest="projects_command", required=True)
    projects_sub.add_parser(
        "list", help="one line per project: name, live memories, path, link and remotes"
    )
    projects_add = projects_sub.add_parser("add", help="register a project by hand")
    projects_add.add_argument("path")
    projects_add.add_argument("--name")
    projects_remove = projects_sub.add_parser(
        "remove", help="forget a project; its files are not touched"
    )
    projects_remove.add_argument("name")
    projects_link = projects_sub.add_parser(
        "link", help="move this project's .memory/ into the store and link it there by its remotes"
    )
    projects_link.add_argument("--name", help="the slug of the store folder, else from the remote")
    projects_link.add_argument(
        "--alias", action="append", default=[], help="a name `--project` accepts (repeatable)"
    )
    projects_link.add_argument(
        "--add-remote", action="append", default=[], help="a git remote to link besides this one's"
    )
    projects_unlink = projects_sub.add_parser(
        "unlink",
        help="copy a linked project's memories back to .memory/ and mark the link unlinked",
    )
    projects_unlink.add_argument(
        "--drop", metavar="SLUG", help="delete the store folder of a link marked unlinked"
    )
    projects_parser.set_defaults(func=cmd_projects)
    init_parser = sub.add_parser(
        "init", help="make a folder a writable store (default: the default store)"
    )
    init_parser.add_argument("folder", metavar="FOLDER", nargs="?")
    init_parser.set_defaults(func=cmd_init)


def parser_add_history(sub: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    history_parser = sub.add_parser("history", help="the store's git history: list, init, commit")
    history_parser.add_argument(
        "-n", type=int, default=10, metavar="N", help="how many commits to list"
    )
    history_sub = history_parser.add_subparsers(dest="history_command", metavar="{init,commit}")
    history_init = history_sub.add_parser("init", help="make a writable store a git repository")
    history_init.add_argument("folder", metavar="STORE", nargs="?")
    history_commit = history_sub.add_parser("commit", help="commit what changed in the store")
    history_commit.add_argument("-m", dest="message", metavar="TEXT", help="the commit message")
    history_commit.add_argument(
        "--hook",
        action="store_true",
        help="a session hook (SessionStart or SessionEnd, see --point): a `session <point>` message, silent, always exit 0, log the call",
    )
    history_commit.add_argument(
        "--point",
        choices=("start", "end"),
        default="end",
        help="with --hook: the session point that runs it (`start` or `end`), for the message and the log; ignored without --hook",
    )
    history_commit.add_argument(
        "--detached",
        action="store_true",
        help="with --hook: also log a `started` record before and a `done` one after, so a killed run shows",
    )
    merge_file = history_sub.add_parser(
        "merge-file"
    )  # git's merge driver; no `help=`, so it is not listed
    for name in ("base", "ours", "theirs"):
        merge_file.add_argument(name)
    merge_file.add_argument(
        "path", nargs="?"
    )  # git's %P; a clone set up by an older version passes none
    history_parser.set_defaults(func=cmd_history)


GIT_MERGE_FILE_MAX_CONFLICTS = (
    127  # `git merge-file` exits with the conflict count, capped here; more is a failure
)


def _is_project_path(path: str | None) -> bool:
    return path is not None and path.replace("\\", "/").startswith("projects/")


def _merge_file(args: argparse.Namespace) -> int:
    """Git's merge driver for a memory file: the result goes over `ours`; otherwise `ours` holds both sides between
    conflict markers and the exit is 1, whatever went wrong (a half-resolved file must never look merged)."""
    ours = Path(args.ours)
    cause: str | None = None
    try:
        base_text = Path(args.base).read_bytes().decode("utf-8")
        merged = merge3.merge_texts(
            base_text or None,  # both sides added the file: git passes an empty base
            ours.read_bytes().decode("utf-8"),
            Path(args.theirs).read_bytes().decode("utf-8"),
            datetime.date.today(),
            "project" if _is_project_path(getattr(args, "path", None)) else "global",
        )
        if merged is not None:
            ours.write_bytes(merged.encode("utf-8"))
            return 0
    except Exception as exc:  # ruff: ignore[blind-except] - RecursionError and the like must fall back too
        cause = f"{type(exc).__name__}: {exc}"
    try:
        done = subprocess.run(
            ["git", "merge-file", args.ours, args.base, args.theirs],
            check=False,
            capture_output=True,
            timeout=git_run.TIMEOUT,
            env=git_run._env(),
        )
        if (
            done.returncode < 0 or done.returncode > GIT_MERGE_FILE_MAX_CONFLICTS
        ):  # 1..127 counts conflicts; more is git's own failure
            cause = (
                cause or done.stderr.decode("utf-8", "replace").strip() or "git merge-file failed"
            )
    except (OSError, subprocess.SubprocessError) as exc:
        cause = cause or f"git merge-file: {exc}"
    if cause:
        print(f"mem history merge-file: {' '.join(cause.split())[:300]}", file=sys.stderr)
    return 1


def cmd_history(args: argparse.Namespace) -> int:
    if args.history_command == "merge-file":
        return _merge_file(args)
    started = time.monotonic()
    hook = args.history_command == "commit" and args.hook
    if args.history_command == "init":
        return _history_init(args)
    store = _history_repo(args, hook)
    if store is None:
        return 0 if hook else 2
    if args.history_command == "commit":
        return _history_commit(args, store, hook, started)
    return _history_log(args, store)


def _init_store_check(folder: Path) -> int | None:
    """The exit code when `folder` cannot become a store, or already is one; None when it can be created."""
    if folder.exists() and not folder.is_dir():
        print(f"mem: {folder} is not a folder", file=sys.stderr)
        return 2
    if folder.is_dir() and any(p.name not in _INIT_ALLOWED for p in folder.iterdir()):
        print(f"mem: {folder} is not empty and is not a store", file=sys.stderr)
        return 2
    if (folder / records.STORE_MARKER).is_file():
        print(folder)
        return 0
    if any((folder / n).exists() for n in ("literature", "knowledge", "research", "topics.yaml")):
        print(
            f"mem: {folder} already holds a store without mem-store.yaml; it stays read-only "
            "(add the file by hand only if you own it and mean to write to it).",
            file=sys.stderr,
        )
        return 2
    return None


def _init_store_create(folder: Path) -> None:
    """Make the folders, the templates and the two files of a new store; what exists stays."""
    folder.mkdir(parents=True, exist_ok=True)
    for name in (
        "literature",
        "knowledge",
        "research",
        records.GLOBAL_DIR,
        document.SYNTHESES_DIR,
    ):
        (folder / name).mkdir(exist_ok=True)
    if not (folder / "templates").exists():
        shutil.copytree(common._TEMPLATES, folder / "templates")
    for name, text in (
        (records.STORE_MARKER, "format: 1\n"),
        ("topics.yaml", "notes: {description: General notes}\n"),
    ):
        if not (folder / name).exists():
            safe_io.replace_file(folder / name, text.encode("utf-8"))


def _init_store(folder: Path) -> int:
    code = _init_store_check(folder)
    if code is not None:
        return code
    try:
        _init_store_create(folder)
    except OSError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    print(folder)
    return 0


def _term_class(term: records.Term) -> str:
    return "hard" if not term.soft else f"soft[{term.kind}]" if term.kind else "soft"


def _entry_link(
    entry: dict, path: Path, links: Sequence[project_links.Link]
) -> project_links.Link | None:
    """The link a registered project belongs to: its registry flag, else its remotes against the store's links
    (a live link first); nothing is read when the store holds no link."""
    slug = entry.get("link")
    if isinstance(slug, str):
        return next((x for x in links if x.slug == slug), None)
    if not links or not path.is_dir():
        return None
    remotes = locations.remotes_of(path)
    live = [x for x in links if x.unlinked is None]
    return next(
        (x for pool in (live, links) if (x := _link_named_by_remotes(pool, remotes)) is not None),
        None,
    )


def _link_cells(link: project_links.Link | None, *, named: bool) -> list[str]:
    if link is None:
        return []
    state = f"unlinked {link.unlinked}" if link.unlinked else f"linked {link.slug}"
    if named and link.unlinked:
        state += f" {link.slug}"
    return [state, ",".join(link.remotes)]


def _registered_row(
    name: str, entry: dict, link: project_links.Link | None, today: datetime.date
) -> list[str]:
    path = Path(entry["path"])
    if not path.is_dir():
        return [name, "missing", str(path), *_link_cells(link, named=True)]
    try:
        live = [
            m
            for m in records.load_memories(records.memory_folder(path, os.environ), "project")
            if records.is_live(m, today)
        ]
        status = f"{len(live)} memories"
    except records.LinkUnreachableError:
        status = "unreachable"
    row = [name, status, str(path), *_link_cells(link, named=True)]
    left = project_move.leftovers(path) if link is not None and link.unlinked is None else 0
    return [*row, f"leftovers: {left} files in .memory/"] if left else row


def _print_clashes(links: Sequence[project_links.Link]) -> None:
    """A remote two live links claim: the first by slug wins in the resolver, the owner settles it."""
    claims: dict[str, list[str]] = {}
    for link in (x for x in links if x.unlinked is None):
        for remote in link.remotes:
            claims.setdefault(remote, []).append(link.slug)
    for remote, slugs in sorted(claims.items()):
        if len(slugs) > 1:
            print(f"clash\t{remote}\t{','.join(slugs)}")


def _projects_list(args: argparse.Namespace, data: Path) -> int:
    today = datetime.date.today()
    store = common.resolve_root(args.root, os.environ)
    links = project_links.read_links(store)[0] if store is not None and store.is_dir() else []
    shown: set[str] = set()
    for name, entry in sorted(records.read_registry(data).items()):
        link = _entry_link(entry, Path(entry["path"]), links)
        shown.add(link.slug if link else "")
        print("\t".join(_registered_row(name, entry, link, today)))
    for link in links:
        if link.slug not in shown:
            cells = _link_cells(link, named=False)
            print("\t".join([link.slug, "no folder on this machine", "-", *cells]))
    _print_clashes(links)
    return 0


def _projects_add(args: argparse.Namespace, data: Path) -> int:
    path = Path(args.path).expanduser().resolve()
    if not path.is_dir():
        print(f"mem: {path} is not a folder.", file=sys.stderr)
        return 2
    name = records.register_project(data, path, datetime.date.today(), args.name)
    print(f"{name}\t{path}")
    return 0


def _projects_remove(args: argparse.Namespace, data: Path) -> int:
    if not records.forget_project(data, args.name):
        print(f"mem: no project named {args.name} (see mem projects list)", file=sys.stderr)
        return 2
    return 0


class _RefusedError(ValueError):
    """A project command that stops before it changes anything: the message is its one stderr line."""


def _store_for_projects(args: argparse.Namespace) -> Path:
    """The writable store a linking command works on; `_RefusedError` under the sandbox or without one."""
    if os.environ.get("MEM_SANDBOX") == "1":
        raise _RefusedError(
            "MEM_SANDBOX=1: a sandboxed session neither links nor unlinks a project."
        )
    store = common.resolve_root(args.root, os.environ)
    if store is None or not store.is_dir():
        raise _RefusedError(f"the store {store or '(none set)'} does not exist; run mem init.")
    if not records.store_is_writable(store):
        raise _RefusedError(f"the store {store} is not writable: it has no mem-store.yaml.")
    _prove_writable(store)
    return store


def _prove_writable(store: Path) -> None:
    """Create and remove a temporary file in the store and in `projects/`: the marker file proves nothing."""
    for folder in (store, store / project_links.PROJECTS_DIR):
        if not folder.is_dir():
            continue
        try:
            with tempfile.TemporaryFile(dir=folder):
                pass
        except OSError as exc:
            raise _RefusedError(f"the store {store} is not writable: {exc.strerror}.") from exc


def _current_project() -> Path:
    project = records.project_root(Path.cwd(), os.environ)
    if project is None:
        raise _RefusedError(
            "not inside a project: no git repository here and MEM_PROJECT is not set."
        )
    return project


def _runs_idle(data: Path, store: Path) -> None:
    if auto_state.run_lock_held(data, store) or jobs.lock_held(capture_state.capture_dir(data)):
        raise _RefusedError(
            "a capture or curation run is running for this store; try again when it ends."
        )


def _repository_remotes(project: Path) -> tuple[str, ...]:
    found = locations._remotes(project, os.environ)
    if found is None:
        raise _RefusedError("git could not report this repository's remotes; try again.")
    return found


def _store_links(store: Path) -> list[project_links.Link]:
    links, problems = project_links.read_links(store)
    if problems:  # a file that cannot be read may hold the link this project belongs to
        raise _RefusedError(
            f"the store's projects cannot be read, so nothing is changed: {problems[0]}"
        )
    return links


def _tracked_guard(project: Path, local: Path) -> None:
    if not local.exists():
        return
    tracked = locations.tracked_state(project)
    if tracked == "unknown":
        raise _RefusedError(
            ".memory/ holds files the repository may track, or git could not say whether it does "
            "(tracked files are not moved); nothing was moved."
        )
    if tracked == "tracked":
        raise _RefusedError(".memory/ holds files tracked by the repository; untrack them first.")


def _merge_driver_ready(store: Path) -> None:
    """The store's clone must route `projects/*/*.md` to the merge driver before a project lands in it."""
    if not git_run.is_repo(store) or history_sync.covers_projects(store):
        return
    with contextlib.suppress(git_run.GitError, OSError):
        history_sync.ensure_merge_driver(store)
    if not history_sync.covers_projects(store):
        raise _RefusedError(
            f"the merge attributes of the store {store} do not cover projects/; "
            "run mem history sync, then try again."
        )


def _extra_remotes(urls: Sequence[str]) -> list[str]:
    out = []
    for url in urls:
        norm = project_links.normalize_remote(url)
        if norm is None:  # the value may hold a credential: never echoed
            raise _RefusedError(
                "--add-remote needs a git remote URL such as https://host/owner/repo."
            )
        out.append(norm)
    return out


def _taken(folder: Path) -> bool:
    """A folder with a project file is another project's; a folder without one is what an interrupted move left
    behind, and the next run finishes into it."""
    return (folder / project_links.PROJECT_FILE).exists()


def _new_slug(args: argparse.Namespace, project: Path, remotes: Sequence[str], store: Path) -> str:
    if args.name:
        base = project_links.slug_from(None, re.sub(r"[\s_]+", "-", args.name.strip()))
    else:
        base = project_links.slug_from(remotes[0] if remotes else None, project.resolve().name)
    slug, n = base, 2
    while _taken(store / project_links.PROJECTS_DIR / slug):
        slug, n = f"{base}-{n}", n + 1
    return slug


def _link_named_by_remotes(links: Sequence[project_links.Link], remotes: Sequence[str]):
    """The first link (live or marked unlinked) that one of `remotes` names: relinking reuses its folder."""
    return next(
        (x for r in remotes if (x := project_links.find_by_remote(links, r)) is not None), None
    )


def _joined(old: Sequence[str], new: Sequence[str], *, fold: bool = False) -> tuple[str, ...]:
    seen: dict[str, str] = {}
    for item in [*old, *new]:
        seen.setdefault(item.lower() if fold else item, item)
    return tuple(seen.values())


def _linked_record(
    args: argparse.Namespace,
    project: Path,
    store: Path,
    remotes: Sequence[str],
) -> tuple[project_links.Link, bool]:
    """The link to write (a new one, or the current one with the new aliases, name and remotes) and whether the
    project was already linked."""
    links = _store_links(store)
    current = locations.linked(project, os.environ, store)
    base = current or _link_named_by_remotes(links, remotes)
    extra = _extra_remotes(args.add_remote)
    if base is None:
        slug = _new_slug(args, project, remotes, store)
        folder = store / project_links.PROJECTS_DIR / slug
        base = project_links.Link(slug, folder, (), (), None)
    link = dataclasses.replace(
        base,
        remotes=_joined(base.remotes, [*remotes, *extra]),
        aliases=_joined(base.aliases, args.alias, fold=True),
        name=args.name if args.name is not None else base.name,
        unlinked=None,
    )
    return link, current is not None


def _print_move(report: project_move.MoveReport, verb: str = "moved") -> None:
    print(
        f"{verb} {len(report.moved)}, identical {len(report.skipped)}, "
        f"renamed {len(report.renamed)}, left behind {len(report.left) + len(report.ignored)}"
    )
    for before, after in report.renamed:
        print(f"renamed\t{before}\t{after}")
    for rel in report.left:
        print(
            f"mem: left behind: {rel} differs from the store's, which was kept; yours stays in .memory/.",
            file=sys.stderr,
        )
    for rel in report.ignored:
        print(
            f"mem: left behind: {rel} is not a file a project folder holds; yours stays in .memory/.",
            file=sys.stderr,
        )
    for merge in report.merged:
        print(
            f"merged\t{merge.rel}\tkept from the store: {', '.join(merge.kept) or '-'}; "
            f"added from yours: {', '.join(merge.added) or '-'}"
        )
        for key, (lost, kept) in merge.dropped.items():
            print(
                f"mem: {merge.rel}: your value of {key} was dropped: {json.dumps(lost, default=str)} "
                f"(the store's {json.dumps(kept, default=str)} was kept).",
                file=sys.stderr,
            )


def _projects_link(args: argparse.Namespace, data: Path) -> int:
    store = _store_for_projects(args)
    project = _current_project()
    _runs_idle(data, store)
    local = project_move.local_folder(project)
    project_move.refuse_unsafe(local)
    _tracked_guard(project, local)
    _merge_driver_ready(store)
    link, was_linked = _linked_record(args, project, store, _repository_remotes(project))
    project_move.refuse_unsafe(link.folder)
    project_move.preflight(local, link.folder, link)
    link.folder.mkdir(parents=True, exist_ok=True)
    try:
        report = project_move.into_store(local, link.folder)
    except project_move.MoveInterruptedError as exc:
        raise _RefusedError(
            f"could not move {exc.rel} into the store ({exc.reason}); "
            "run mem projects link again to finish the move."
        ) from exc
    # The claim comes last: a failed move leaves the project unlinked, and a second run finishes it.
    project_links.write_link(link.folder, link)
    locations._set_registry_link(os.environ, project, link.slug)
    locations.forget_resolution()
    if locations.flagged_slug(project, os.environ) != link.slug:
        raise _RefusedError(
            "this machine's registry of projects cannot be written, so the link is not kept."
        )
    print(f"{'updated' if was_linked else 'linked'} {link.slug}\t{link.folder}")
    _print_move(report)
    return 0


def link_here(root: str | None) -> None:
    """`mem projects link` for the current project with its defaults and no output on stdout: the automatic
    link of a first write. Any refusal raises ValueError or OSError; nothing is changed then."""
    data = common.data_dir(os.environ)
    if data is None:
        raise _RefusedError("no data folder is set, so there is no registry.")
    args = argparse.Namespace(root=root, name=None, alias=[], add_remote=[])
    with contextlib.redirect_stdout(io.StringIO()):
        _projects_link(args, data)


def _link_to_leave(project: Path, store: Path) -> project_links.Link:
    """The link of `project` for `unlink`: the registry's flag, else its remotes (a live link first, then one
    already marked unlinked, whose flag the resolver cleared)."""
    links = _store_links(store)
    slug = locations.flagged_slug(project, os.environ)
    remotes = _repository_remotes(project)
    if slug is not None:
        found = next((x for x in links if x.slug == slug), None)
        if found is None:
            raise _RefusedError(
                f"this project is linked to {slug} but the store holds no folder for it."
            )
        if not locations.flag_is_stale(os.environ, project, found, remotes):
            return found
    live = [x for x in links if x.unlinked is None]
    for pool in (live, links):
        found = _link_named_by_remotes(pool, remotes)
        if found is not None:
            return found
    raise _RefusedError("this project is not linked.")


def _drop(args: argparse.Namespace, data: Path) -> int:
    store = _store_for_projects(args)
    _runs_idle(data, store)
    link = next((x for x in _store_links(store) if x.slug == args.drop), None)
    if link is None:
        raise _RefusedError(f"the store holds no linked project {args.drop}.")
    if link.unlinked is None:
        raise _RefusedError(
            f"{link.slug} is not marked unlinked; run mem projects unlink in its project first."
        )
    shutil.rmtree(link.folder)
    print(f"dropped {link.slug}")
    return 0


def _projects_unlink(args: argparse.Namespace, data: Path) -> int:
    if args.drop is not None:
        return _drop(args, data)
    store = _store_for_projects(args)
    project = _current_project()
    _runs_idle(data, store)
    link = _link_to_leave(project, store)
    local = project_move.local_folder(project)
    project_move.refuse_unsafe(local, link.folder)
    locations.ensure_excluded(
        project
    )  # before `.memory/` exists: it only adds the line while it is missing
    report = project_move.back(link.folder, local)
    if link.unlinked is None:
        project_links.write_link(
            link.folder, dataclasses.replace(link, unlinked=datetime.date.today())
        )
    locations._set_registry_link(os.environ, project, None)
    locations.forget_resolution()
    print(f"unlinked {link.slug}\t{local}")
    _print_move(report, "copied back")  # the store keeps its files
    return 0


_PROJECTS_HANDLERS: dict[str, Callable[[argparse.Namespace, Path], int]] = {
    "list": _projects_list,
    "add": _projects_add,
    "link": _projects_link,
    "unlink": _projects_unlink,
}  # any other subcommand is `remove`


def cmd_projects(args: argparse.Namespace) -> int:
    data = common.data_dir(os.environ)
    if data is None:
        print(
            "mem: no data folder is set (MEM_DATA, XDG_STATE_HOME or HOME), so there is no registry.",
            file=sys.stderr,
        )
        return 2
    try:
        return _PROJECTS_HANDLERS.get(args.projects_command, _projects_remove)(args, data)
    except records.LinkUnreachableError as exc:
        return common.refusal_code(exc)
    except (ValueError, OSError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2


def _terms_list(_args: argparse.Namespace, _path: Path, terms: Sequence[records.Term]) -> int:
    for t in terms:
        print(f"{_term_class(t)}\t{t.text}")
    return 0


def _terms_add(args: argparse.Namespace, path: Path, terms: Sequence[records.Term]) -> int:
    text = " ".join(args.term.split())
    if args.kind and not args.soft:
        raise common.UsageError("--kind needs --soft")
    if (
        not text
        or text.startswith("#")
        or cast("records.Term", records.parse_term(text)).soft  # not blank, not a comment
    ):
        print("mem: a term cannot be empty, start with # or start with soft:", file=sys.stderr)
        return 2
    line = (
        f"soft[{args.kind}]: {text}"
        if args.soft and args.kind
        else f"soft: {text}"
        if args.soft
        else text
    )
    new = cast("records.Term", records.parse_term(line))  # `line` is neither blank nor a comment
    if any((t.text, t.soft, t.kind) == (new.text, new.soft, new.kind) for t in terms):
        print("already listed")
        return 0
    records.ensure_terms_file(os.environ)
    existing = path.read_text(encoding="utf-8")
    with path.open("a", encoding="utf-8") as f:
        f.write(("" if not existing or existing.endswith("\n") else "\n") + line + "\n")
    print(f"{_term_class(new)}\t{text}")
    return 0


def _terms_remove(args: argparse.Namespace, path: Path, _terms: Sequence[records.Term]) -> int:
    text = " ".join(args.term.split())
    lines = path.read_text(encoding="utf-8-sig").splitlines() if path.exists() else []
    kept = [ln for ln in lines if (t := records.parse_term(ln)) is None or t.text != text]
    if len(kept) == len(lines):
        print(f"mem: no term {text!r} in the list.", file=sys.stderr)
        return 2
    path.write_text("".join(ln + "\n" for ln in kept), encoding="utf-8")
    print(f"removed {len(lines) - len(kept)}")
    return 0


_TERMS_HANDLERS: dict[str, Callable[[argparse.Namespace, Path, Sequence[records.Term]], int]] = {
    "list": _terms_list,
    "add": _terms_add,
}  # any other subcommand is `remove`


def cmd_terms(args: argparse.Namespace) -> int:
    path = records.forbidden_file(os.environ)
    if path is None:
        print(
            "mem: neither XDG_CONFIG_HOME nor HOME is set: the term list has no place.",
            file=sys.stderr,
        )
        return 2
    try:
        terms = records.read_terms(os.environ)
        return _TERMS_HANDLERS.get(args.terms_command, _terms_remove)(args, path, terms)
    except (records.ForbiddenListError, OSError) as exc:
        print(f"mem: the forbidden-terms list cannot be used ({exc}).", file=sys.stderr)
        return 2
