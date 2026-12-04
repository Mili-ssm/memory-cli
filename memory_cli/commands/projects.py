"""The `mem projects` commands: the registry of projects, and linking a project's memories to the store."""

from __future__ import annotations

import contextlib
import dataclasses
import datetime
import json
import os
import re
import shutil
import sys
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

from memory_cli.capture import state as capture_state
from memory_cli.commands import common
from memory_cli.core import auto_state, jobs, write_lock
from memory_cli.core.store_history import git_run
from memory_cli.core.store_history import sync as history_sync
from memory_cli.memories import children, locations, project_links, project_move, records, stages

if TYPE_CHECKING:
    import argparse
    from collections.abc import Callable, Sequence


def parser_add(sub: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    projects_parser = sub.add_parser(
        "projects", help="the local registry of projects whose memories can be searched"
    )
    projects_sub = projects_parser.add_subparsers(dest="projects_command", required=True)
    projects_sub.add_parser(
        "list", help="one line per project: name, live memories, path, link and remotes"
    )
    projects_sub.add_parser(
        "children",
        help="the registered projects inside this one that have memories: path, stages, link, newest file",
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
        status = children.memories_label(len(live))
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


STAGES = ("live", "cold", "forgotten")


def _child_row(
    args: argparse.Namespace, project: Path, child: children.Child, today: datetime.date
) -> tuple[list[str], dict[str, int]]:
    """The tab-separated cells of one child and its stage counts. The date is the newest file's modification time."""
    cells = [child.name, child.relative(project)]
    link = f"linked {child.slug}" if child.slug else "local"
    if child.folder is None:
        return [*cells, f"unreachable: {child.problem}", link, "-"], {}
    memories = records.load_memories(child.folder, "project")
    lifetimes = common.lifetimes_for(args, "project", quiet=True, folder=child.folder)
    counts: dict[str, int] = dict.fromkeys(STAGES, 0)
    for m in memories:
        found = stages.stage(m, today, lifetimes)
        if found is not None:
            counts[found] += 1
    newest = max((m.path.stat().st_mtime for m in memories), default=None)
    modified = (
        f"modified {datetime.datetime.fromtimestamp(newest, datetime.UTC).date()}"
        if newest is not None
        else "modified -"
    )
    return [*cells, _stage_cell(counts), link, modified], counts


def _stage_cell(counts: dict[str, int]) -> str:
    return ", ".join(f"{stage} {counts[stage]}" for stage in STAGES)


def _child_count_label(count: int) -> str:
    return f"{count} child" if count == 1 else f"{count} children"


def _projects_children(args: argparse.Namespace, _data: Path) -> int:
    project = _current_project().resolve()
    found = children.find_children(project, os.environ)
    if not found:
        print("no child projects")
        return 0
    today = datetime.date.today()
    totals: dict[str, int] = dict.fromkeys(STAGES, 0)
    for child in found:
        cells, counts = _child_row(args, project, child, today)
        print("\t".join(cells))
        for stage, n in counts.items():
            totals[stage] += n
    memories = children.memories_label(sum(n for _, n in children.reachable_counts(found)))
    print(f"total\t{_child_count_label(len(found))}\t{memories} ({_stage_cell(totals)})")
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


def _store_for_projects(root: str | None) -> Path:
    """The writable store a linking command works on; `_RefusedError` under the sandbox or without one."""
    if os.environ.get("MEM_SANDBOX") == "1":
        raise _RefusedError(
            "MEM_SANDBOX=1: a sandboxed session neither links nor unlinks a project."
        )
    store = common.resolve_root(root, os.environ)
    if store is None or not store.is_dir():
        raise _RefusedError(
            "no store is set; run mem init."
            if store is None
            else "the store does not exist; run mem init."
        )
    if not records.store_is_writable(store):
        raise _RefusedError("the store is not writable: it has no mem-store.yaml.")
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
            raise _RefusedError(f"the store is not writable: {exc.strerror}.") from exc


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
    found = locations.git_remotes(project, os.environ)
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
            "the merge attributes of the store do not cover projects/; "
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


def _new_slug(name: str | None, project: Path, remotes: Sequence[str], store: Path) -> str:
    if name:
        base = project_links.slug_from(None, re.sub(r"[\s_]+", "-", name.strip()))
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


class _Wanted(NamedTuple):
    """What the owner asked of a link besides its defaults."""

    name: str | None
    aliases: Sequence[str]
    extra_remotes: Sequence[str]


def _linked_record(
    project: Path, store: Path, remotes: Sequence[str], wanted: _Wanted
) -> tuple[project_links.Link, bool]:
    """The link to write (a new one, or the current one with the new aliases, name and remotes) and whether the
    project was already linked."""
    links = _store_links(store)
    current = locations.linked(project, os.environ, store)
    base = current or _link_named_by_remotes(links, remotes)
    extra = _extra_remotes(wanted.extra_remotes)
    if base is None:
        slug = _new_slug(wanted.name, project, remotes, store)
        folder = store / project_links.PROJECTS_DIR / slug
        base = project_links.Link(slug, folder, (), (), None)
    link = dataclasses.replace(
        base,
        remotes=_joined(base.remotes, [*remotes, *extra]),
        aliases=_joined(base.aliases, wanted.aliases, fold=True),
        name=wanted.name if wanted.name is not None else base.name,
        unlinked=None,
    )
    return link, current is not None


def _move_notices(report: project_move.MoveReport) -> list[str]:
    """The lines a move owes on standard error: files left behind with their reason, settings keys and values dropped."""
    notices = []
    for rel in report.left:
        why = report.why.get(rel, project_move.DIFFERS)
        notices.append(f"mem: left behind: {rel} {why}; yours stays in .memory/.")
    notices.extend(
        f"mem: left behind: {rel} is not a file a project folder holds; yours stays in .memory/."
        for rel in report.ignored
    )
    for rel, keys in report.unknown_keys.items():
        notices.append(
            f"mem: {rel}: only {', '.join(sorted(project_move.KNOWN_KEYS))} is read from a repository's "
            f"settings; dropped: {', '.join(keys)}."
        )
    for merge in report.merged:
        for key, (lost, kept) in merge.dropped.items():
            notices.append(
                f"mem: {merge.rel}: your value of {key} was dropped: {json.dumps(lost, default=str)} "
                f"(the store's {json.dumps(kept, default=str)} was kept)."
            )
    return notices


def _print_move(report: project_move.MoveReport, verb: str = "moved") -> None:
    print(
        f"{verb} {len(report.moved)}, identical {len(report.skipped)}, "
        f"renamed {len(report.renamed)}, left behind {len(report.left) + len(report.ignored)}"
    )
    for before, after in report.renamed:
        print(f"renamed\t{before}\t{after}")
    for merge in report.merged:
        print(
            f"merged\t{merge.rel}\tkept from the store: {', '.join(merge.kept) or '-'}; "
            f"added from yours: {', '.join(merge.added) or '-'}"
        )
    for notice in _move_notices(report):
        print(notice, file=sys.stderr)


def link_current(
    store: Path,
    project: Path,
    *,
    name: str | None = None,
    aliases: Sequence[str] = (),
    extra_remotes: Sequence[str] = (),
) -> tuple[project_links.Link, bool, project_move.MoveReport]:
    """Move `project`'s `.memory/` into `store` and link it there; the link, whether it was already linked, and
    what the move did. Any refusal raises `_RefusedError` (or ValueError, OSError); nothing is printed."""
    data = common.data_dir(os.environ)
    if data is None:
        raise _RefusedError("no data folder is set, so there is no registry.")
    _runs_idle(data, store)
    local = project_move.local_folder(project)
    project_move.refuse_unsafe(local)
    _tracked_guard(project, local)
    _merge_driver_ready(store)
    link, was_linked = _linked_record(
        project, store, _repository_remotes(project), _Wanted(name, aliases, extra_remotes)
    )
    project_move.refuse_unsafe(link.folder)
    project_move.preflight(local, link.folder, link)
    link.folder.mkdir(parents=True, exist_ok=True)
    try:
        with write_lock.held():  # a `mem confirm` must not write into the folder being emptied
            report = project_move.into_store(local, link.folder)
    except project_move.MoveInterruptedError as exc:
        raise _RefusedError(
            f"could not move {exc.rel} into the store ({exc.reason}); "
            "run mem projects link again to finish the move."
        ) from exc
    # The claim comes last: a failed move leaves the project unlinked, and a second run finishes it.
    project_links.write_link(link.folder, link)
    locations.set_registry_link(os.environ, project, link.slug)
    locations.forget_resolution()
    if locations.flagged_slug(project, os.environ) != link.slug:
        raise _RefusedError(
            "this machine's registry of projects cannot be written, so the link is not kept."
        )
    return link, was_linked, report


def _projects_link(args: argparse.Namespace, _data: Path) -> int:
    store = _store_for_projects(args.root)
    link, was_linked, report = link_current(
        store,
        _current_project(),
        name=args.name,
        aliases=args.alias,
        extra_remotes=args.add_remote,
    )
    print(f"{'updated' if was_linked else 'linked'} {link.slug}\t{link.folder}")
    _print_move(report)
    return 0


def link_here(root: str | None) -> list[str]:
    """`mem projects link` for the current project with its defaults and no output: the automatic link of a
    first write. Returns the notices of the move (files left behind, settings dropped) for the caller to print on
    standard error. Any refusal raises ValueError or OSError; nothing is changed then."""
    return _move_notices(link_current(_store_for_projects(root), _current_project())[2])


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
    store = _store_for_projects(args.root)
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
    store = _store_for_projects(args.root)
    project = _current_project()
    _runs_idle(data, store)
    link = _link_to_leave(project, store)
    local = project_move.local_folder(project)
    project_move.refuse_unsafe(local, link.folder)
    unlinked = dataclasses.replace(link, unlinked=datetime.date.today())
    if link.unlinked is None:
        project_links.check_link_fits(link.folder, unlinked)  # before anything is copied back
    locations.ensure_excluded(
        project
    )  # before `.memory/` exists: it only adds the line while it is missing
    with write_lock.held():  # a `mem confirm` must not update the store copy after it was copied
        report = project_move.back(link.folder, local)
    if link.unlinked is None:
        project_links.write_link(link.folder, unlinked)
    locations.set_registry_link(os.environ, project, None)
    locations.forget_resolution()
    print(f"unlinked {link.slug}\t{local}")
    _print_move(report, "copied back")  # the store keeps its files
    return 0


_PROJECTS_HANDLERS: dict[str, Callable[[argparse.Namespace, Path], int]] = {
    "list": _projects_list,
    "children": _projects_children,
    "add": _projects_add,
    "link": _projects_link,
    "unlink": _projects_unlink,
}  # any other subcommand is `remove`


@write_lock.exits_busy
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
