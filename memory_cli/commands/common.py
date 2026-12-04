"""Helpers shared by the `mem` command handlers and the dispatch (A5, ADR 0028): store resolution, the usage and hook logs, note resolution, the secret and term checks, read-only guards, field and file swaps, history commit points and the project-synthesis context."""

from __future__ import annotations

import contextlib
import datetime
import errno
import hashlib
import json
import logging
import os
import re
import sys
import uuid
from pathlib import Path
from typing import TYPE_CHECKING, Any

import yaml

from memory_cli.core import config, frontmatter, jobs, resources, safe_io
from memory_cli.core.store_history import commit as history_commit
from memory_cli.core.store_history import git_run
from memory_cli.core.store_history import sync as history_sync
from memory_cli.digest import lessons as digest_lessons
from memory_cli.memories import lifetimes as lifetimes_settings
from memory_cli.memories import project_file, project_links, records, stages, visible
from memory_cli.memories.parents import mark_if_parent
from memory_cli.notes import check as check_rules
from memory_cli.notes import note as note_files
from memory_cli.syntheses import document
from memory_cli.syntheses import project as project_syntheses

if TYPE_CHECKING:
    import argparse
    from collections.abc import Callable, Mapping, Sequence


logger = logging.getLogger(__name__)


class UsageError(Exception):
    """The options of a command contradict each other: the dispatch prints the message as the parser's error (exit 2)."""


NO_STORE = (
    'mem: no store is set. Run "mem init" to create the default store, or set the plugin\'s "store" option, '
    "or pass --root <folder>, or set MEM_STORE."
)


def no_store_message(env: Mapping[str, str]) -> str:
    """NO_STORE, plus a line when the default folder exists without its marker (it is not used, and why)."""
    folder = config.default_store_path(env)
    if folder is None or not folder.is_dir() or (folder / config.STORE_MARKER).is_file():
        return NO_STORE
    return (
        f"{NO_STORE}\nmem: {folder} has no {config.STORE_MARKER}, so it is not used; "
        "add the file by hand only if you own that folder and mean to write to it."
    )


def resolve_root(cli_root: str | None, env: Mapping[str, str]) -> Path | None:
    """The store folder by precedence --root, MEM_STORE, config file, default store; not checked for existence."""
    return config.resolve_store(cli_root, env)


def data_dir(env: Mapping[str, str]) -> Path | None:
    """Folder for the usage log and other state, outside the store; None when no variable locates it."""
    return config.data_dir(env)


def resolve_note(root: Path, arg: str, *, prefix: bool = True) -> Path | list[str] | None:
    """The `.md` file `arg` names inside the hub, as a resolved absolute Path.

    `arg` is a path (hub-relative or absolute), else a handle (`_handle`, with or without `.md`), else (when
    `prefix`, and `arg` does not end in `.md`) a unique prefix of a handle or of a hub-relative path; an exact
    handle or path wins over prefixes. Several matches return their hub-relative paths, sorted; no match
    returns None. Handles come from file names alone: no note is parsed."""
    root = root.resolve()
    path = Path(arg)
    path = (path if path.is_absolute() else root / path).resolve()
    if path.suffix == ".md" and path.is_file() and path.is_relative_to(root):
        return path
    name = arg.removesuffix(".md")
    if not name:
        return None
    rels = sorted(p.relative_to(root).as_posix() for _, p in note_files._note_files(root))
    for found in (
        [r for r in rels if note_files._handle(r) == name or r.removesuffix(".md") == name],
        [r for r in rels if note_files._handle(r).startswith(name) or r.startswith(name)]
        if prefix and name == arg
        else [],
    ):
        if found:
            return root / found[0] if len(found) == 1 else found
    return None


def _ambiguous(arg: str, found: list[str]) -> None:
    print(f"ambiguous: {arg} matches {len(found)} notes:", *found[:10], sep="\n", file=sys.stderr)


def _set_field(text: str, key: str, value: Any) -> str:
    """`text` with the frontmatter field `key` set (in place when present, else last) or, for None, removed;
    every other byte stays (the BOM, the line endings and the closing fence included)."""
    parts = frontmatter.split(text)
    if parts is None:
        raise ValueError("the note has no frontmatter")
    lines = parts.lines
    start = next((i for i, ln in enumerate(lines) if re.match(rf"{re.escape(key)}:", ln)), None)
    end = start
    if start is not None:
        end = start + 1
        while end < len(lines) and re.match(r"(\s|- )", lines[end]):
            end += 1
    rendered = (
        ""
        if value is None
        else yaml.safe_dump(
            value, allow_unicode=True, default_flow_style=True, width=float("inf")
        ).split("\n")[0]
    )
    new = [] if value is None else [f"{key}: {rendered}"]
    new_lines = lines[:start] + new + lines[end:] if start is not None else lines + new
    return frontmatter.join(new_lines, parts.body, parts)


def _usage_log(env: Mapping[str, str]) -> Path | None:
    data = data_dir(env)
    return None if data is None else data / "usage" / "log.jsonl"


def _is_outside(root: Path, cwd: Path | None) -> bool:
    try:
        here = (cwd if cwd is not None else Path.cwd()).resolve()
        return not here.is_relative_to(root.resolve())
    except OSError:
        return True


def _append_usage(
    root: Path | None, entry: dict[str, Any], env: Mapping[str, str], cwd: Path | None
) -> None:
    """Write one usage entry as a line of the log file, unless the log would sit inside the store."""
    log_path = _usage_log(env)
    if root is not None:
        entry["outside"] = _is_outside(root, cwd)
        # the store is never written by the log
        if log_path is not None and log_path.resolve().is_relative_to(root.resolve()):
            return
    if log_path is None:
        return
    # ASCII escapes keep one entry on one line and survive argv that is not valid UTF-8
    line = (json.dumps(entry) + "\n").encode("ascii")
    log_path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(log_path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o644)
    try:
        os.write(fd, line)  # one write: parallel processes cannot interleave lines
    finally:
        os.close(fd)


def log_usage(
    root: Path | None,
    entry: dict[str, Any],
    *,
    env: Mapping[str, str] | None = None,
    cwd: Path | None = None,
) -> None:
    """Append one JSON line to the usage log in the data folder; never raises, never changes output."""
    env = os.environ if env is None else env
    if env.get("MEM_USAGE_LOG") == "0":
        return
    entry = {"t": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"), **entry}
    with contextlib.suppress(OSError, ValueError, TypeError):
        _append_usage(root, entry, env, cwd)


def _project_synthesis_context() -> tuple[Path, Path, Path] | None:
    """(memory folder, working tree, project root) of the project the session is in; None after saying so."""
    root = records.project_root(Path.cwd(), os.environ)
    if root is None:
        print("mem: not inside a project", file=sys.stderr)
        return None
    return (
        records.memory_folder(root, os.environ),
        project_syntheses.worktree(Path.cwd(), root, os.environ),
        root,
    )


def _split_part_ref(ref: str) -> tuple[str, str | None]:
    name, sep, handle = ref.removeprefix("p:").partition("#")
    if sep and not handle:
        raise project_syntheses.ProjectSynthesisError(f"{ref!r} has an empty part handle after `#`")
    return name, handle or None


def _existing_parts(found: dict[str, list[project_syntheses.Part]]) -> str:
    return "; ".join(f"p:{n}#{p.handle}" for n, parts in found.items() for p in parts) or "none yet"


def _part_line(name: str, part: project_syntheses.Part, tree: Path) -> str:
    return (
        f"p:{name}#{part.handle}\t{project_syntheses.freshness(tree, part.stamp)}\t{part.heading}"
    )


def _load_project_syntheses(
    memory_dir: Path, name: str | None = None
) -> dict[str, list[project_syntheses.Part]]:
    """The files that load; a broken one does not hide the others, but asking for it by name raises its error."""
    found, broken = project_syntheses.load_each(memory_dir)
    for path, error in broken:
        if name is not None and path == f"{project_syntheses.folder(Path()).as_posix()}/{name}.md":
            raise project_syntheses.Unavailable(f"{path} cannot be read: {error}")
    return found


def _optional_store(args: argparse.Namespace) -> Path | None:
    return args.root if isinstance(args.root, Path) and args.root.is_dir() else None


def _print_new_problems(args: argparse.Namespace, problems: Sequence[str]) -> None:
    printed: set = args.__dict__.setdefault("_lifetimes_printed", set())
    for problem in problems:
        if problem not in printed:
            printed.add(problem)
            print(f"mem: {problem}", file=sys.stderr)


def counted(n: int, noun: str) -> str:
    """`1 file`, `2 files`: a count with its noun in the right number."""
    return f"{n} {noun}" if n == 1 else f"{n} {noun}s"


def closed_pipe_status(exc: OSError) -> int:
    """The exit status for `exc` when a reader closed the pipe (`BrokenPipeError`, on Windows also `EINVAL`); any
    other `OSError` is raised again."""
    if isinstance(exc, BrokenPipeError) or (sys.platform == "win32" and exc.errno == errno.EINVAL):
        return broken_pipe_status()
    raise exc


def broken_pipe_status() -> int:
    """A reader closed the pipe (`mem ... | head`): quiet the flush at exit and return the conventional 128 + SIGPIPE."""
    with contextlib.suppress(OSError, ValueError):
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
    return 141


def refusal_code(exc: Exception) -> int:
    """Say why a command stopped, on one stderr line, and its exit code: a symlink where a command refuses one (2), a
    linked project whose store folder cannot be reached (1); nothing was written."""
    if isinstance(exc, records.LinkUnreachableError):
        print(f"mem: {exc}", file=sys.stderr)
        return 1
    print(f"mem: refused: {exc}", file=sys.stderr)
    return 2


def lifetimes_for(
    args: argparse.Namespace,
    scope: str,
    project: Path | None = None,
    *,
    quiet: bool = False,
    folder: Path | None = None,
) -> lifetimes_settings.Lifetimes:
    """The lifetimes in force for a memory of `scope` ("project" or "global"), for a command that writes a date.
    `project` is the project folder when it is not the current one, `folder` the memory folder of a memory whose
    project is not known. Loaded once per command, scope and project;
    each problem is printed once on stderr unless `quiet` (a read command never prints them)."""
    if scope == "project" and project is None and folder is None:
        try:
            project = records.project_root(Path.cwd(), os.environ)
        except OSError:
            project = None
    cache: dict = args.__dict__.setdefault("_lifetimes", {})
    key = (scope, project if scope == "project" else None, folder if scope == "project" else None)
    if key not in cache:
        if scope == "project" and folder is None and project is not None:
            folder = records.memory_folder(project, os.environ)
        cache[key] = lifetimes_settings.load(os.environ, _optional_store(args), folder, scope)
    if not quiet:
        _print_new_problems(args, cache[key].problems)
    return cache[key]


_READ_ONLY_PROJECT = (
    "mem: this project is the store, which is read-only: it has no mem-store.yaml; "
    "a memory cannot be written here."
)


_READ_ONLY_MEMORIES = (
    "mem: the memories folder is inside the store, which is read-only: it has no mem-store.yaml."
)


def _read_only_store(store: Path | None, path: Path) -> bool:
    return (
        store is not None and not records.store_is_writable(store) and records.inside(path, store)
    )


def _append_hook_log(entry: dict[str, Any]) -> None:
    folder = data_dir(os.environ)
    if folder is None:
        return
    log_path = folder / "hooks" / "log.jsonl"
    log_path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(log_path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o644)
    try:
        os.write(fd, (json.dumps(entry) + "\n").encode("ascii"))
    finally:
        os.close(fd)


def _log_hook(entry: dict[str, Any]) -> None:
    """Append one line to the hook log in the data folder; never raises. Holds no text and no path."""
    entry = {"t": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"), **entry}
    with contextlib.suppress(OSError, ValueError, TypeError):
        _append_hook_log(entry)


def _check_terms(texts: Sequence[str], kind: str, approved: bool) -> int:
    """0 when a write to the global scope may go on, else its exit code after a message on stderr: 4 for a hard
    term, 5 for a soft one the owner has not approved, 2 when the list cannot be read, created or located (no HOME and
    no XDG_CONFIG_HOME). A missing list is created, so it never blocks."""
    if records.forbidden_file(os.environ) is None:
        print(
            "mem: the forbidden-terms list has no place: neither XDG_CONFIG_HOME nor HOME is set; nothing was written.",
            file=sys.stderr,
        )
        return 2
    try:
        records.ensure_terms_file(os.environ)
        hits = records.term_hits(texts, os.environ, kind)
    except records.ForbiddenListError as exc:
        print(
            f"mem: the forbidden-terms list cannot be read ({exc}); nothing was written.",
            file=sys.stderr,
        )
        return 2
    except OSError as exc:
        print(
            f"mem: the forbidden-terms list cannot be created ({exc}); nothing was written.",
            file=sys.stderr,
        )
        return 2
    hard = next((t for t in hits if not t.soft), None)
    if hard is not None:
        print(
            f"mem: the text contains a forbidden term (line {hard.line} of the forbidden-terms list); "
            "nothing was written.",
            file=sys.stderr,
        )
        return 4
    soft = next((t for t in hits), None)
    if soft is not None and not approved:
        print(
            f'mem: the text mentions "{soft.text}" (a soft term): ask the owner whether this may be written to the '
            "global scope; if they agree, repeat with --owner-approved.",
            file=sys.stderr,
        )
        return 5
    return 0


def _refuse_secret(texts: Sequence[str]) -> bool:
    """Say so on stderr and return True when a text looks like it holds a secret."""
    name = records.secret_in(texts)
    if name is None:
        return False
    print(
        f"mem: the text looks like it contains a secret ({name}); nothing was written.",
        file=sys.stderr,
    )
    return True


_TEMPLATES = resources.TEMPLATES


def _push_after(
    store: Path,
    pushed: list[str] | None,
    warn: Callable[[str], None],
    start: float | None = None,
) -> None:
    """Sync a listed store (fetch, merge, push when ahead); a failure is one word through `warn`, never a git failure.

    `start` is the clock reading at the start of the commit point, from which the sync's budget runs."""
    outcome = history_sync.sync(store, start=start)
    if outcome == history_sync.PUSHED:
        if pushed is not None:
            pushed.append(outcome)
    elif outcome is not None:
        warn(f"push {outcome}")
        held = history_commit.held_back(store) if outcome == "busy" else []
        if held:  # a held-back file may be what blocked the merge
            warn(f"held back: {', '.join(held)}")


def _record_commit_result(store: Path, failed: list[str], quiet: bool) -> None:
    """A silent (hook) failure is kept for the next session start; any good commit drops it."""
    # a stopped merge has its own session-start line: not a second one as a failure
    real = [reason for reason in failed if reason != history_commit.IN_PROGRESS_TEXT]
    if not real:
        history_commit.record_commit_result(store, None)
    elif quiet:
        history_commit.record_commit_result(store, real[0])


def _commit_points(
    store: Path,
    message: str | Callable[[int], str],
    *,
    quiet: bool = False,
    held: list[str] | None = None,
    pushed: list[str] | None = None,
) -> tuple[str | None, bool]:
    """Commit the store; (commit id or None, whether git failed). The failure is reported and logged.

    `held` receives the paths this run held back, so a caller never reads an older run's list. A store listed in
    the `push` config file is then pushed when its branch is ahead (also when there was nothing to commit): a
    push that failed is one fixed word on stderr and in the usage log, never a failure of the commit; `pushed`
    receives `pushed` after a push."""
    failed: list[str] = []
    start = git_run._clock()

    def report(reason: str) -> None:
        failed.append(reason)
        if not quiet:
            print(f"mem: history: {reason}", file=sys.stderr)
        log_usage(store, {"cmd": "history", "error": reason})

    def warn(
        reason: str,
    ) -> None:  # not a git failure: it must not make `mem history commit` exit 1
        if not quiet:
            print(f"mem: history: {reason}", file=sys.stderr)
        log_usage(store, {"cmd": "history", "warning": reason})

    commit = history_commit.commit_if_changed(
        store,
        message,
        report=report,
        warn=warn,
        validate=check_rules.invalid_changed(store),
        on_held=lambda paths: held.extend(paths) if held is not None else None,
    )
    if (
        history_commit.IN_PROGRESS_TEXT not in failed
    ):  # a stopped merge is not a push failure: one line only
        _push_after(store, pushed, warn, start)
    _record_commit_result(store, failed, quiet)
    return commit, bool(failed)


def _swap_file(path: Path, data: bytes) -> None:
    safe_io.replace_file(path, data)


SOURCES_DIR = ".sources"


def _memory_folders(args: argparse.Namespace) -> list[tuple[str, Path | None]]:
    project, global_ = visible.own_folders(
        visible.working_folder(), os.environ, _optional_store(args)
    )
    return [("project", project), ("global", global_)]


def _stored_link(name: str) -> project_links.Link | None:
    """The live link of the store whose slug or alias is `name`: a project reached without a folder on this machine."""
    store = config.resolve_store(None, os.environ)
    if store is None or not store.is_dir():
        return None
    links = [x for x in project_links.read_links(store)[0] if x.unlinked is None]
    return project_links.find_by_name(links, name)


def _named_folder(name: str) -> Path | None:
    """The memory folder of a project named by its registry name, else its link's slug or alias; None when the
    name is unknown or the registry unreadable."""
    try:
        entry = records.read_registry(data_dir(os.environ)).get(name)
    except ValueError:
        entry = None
    if entry:
        return records.memory_folder(Path(entry["path"]), os.environ)
    link = _stored_link(name)
    return link.folder if link is not None else None


def _other_projects(names: Sequence[str], every: bool) -> list[tuple[str, Path]] | None:
    """The folders of the projects asked for, without the current one; None after a message on stderr."""
    try:
        reg = records.read_registry(data_dir(os.environ))
    except ValueError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return None
    stored = {n: _stored_link(n) for n in names if n not in reg}
    for name, link in stored.items():
        if link is None:
            print(f"mem: no project named {name} (see mem projects list)", file=sys.stderr)
            return None
    try:
        current = records.project_root(Path.cwd(), os.environ)
        current = current.resolve() if current else None
    except OSError:
        current = None
    chosen = list(dict.fromkeys([*(reg if every else ()), *names]))
    return [
        (
            n,
            link.folder
            if (link := stored.get(n))
            else records.memory_folder(Path(reg[n]["path"]), os.environ),
        )
        for n in chosen
        if current is None or n in stored or Path(reg[n]["path"]) != current
    ]


def _memory_status(
    m: records.Memory,
    today: datetime.date,
    lifetimes: lifetimes_settings.Lifetimes | None = None,
    *,
    named: bool = False,
) -> str | None:
    """The label of a record that is not live. With `lifetimes`, a cold record is `cold, ended <date>`; a record
    whose date is past longer than `forget_after` is `expired`, or `forgotten` when `named`."""
    if m.status != "active":
        return m.status
    if m.valid_until is None or m.valid_until >= today:
        return None
    if lifetimes is not None and stages.stage(m, today, lifetimes) == "cold":
        return f"cold, ended {m.valid_until.isoformat()}"
    return "forgotten" if named and lifetimes is not None else "expired"


def in_linked_folder(args: argparse.Namespace, folder: Path) -> bool:
    """Whether `folder` is `<store>/projects/<slug>`."""
    store = _optional_store(args)
    return store is not None and folder.parent == store / project_links.PROJECTS_DIR


def shown_path(path: Path) -> str:
    """A path for a message a model reads: relative to the project root, `projects/<slug>/<file>` for a file in a
    linked folder of the store, `~/...` under the home, else the path itself; the owner's home is never spelled out."""
    resolved = path.resolve()
    try:
        project = records.project_root(Path.cwd(), os.environ)
    except OSError:
        project = None
    store = config.resolve_store(None, os.environ)
    for base, prefix in ((project, ""), (store, ""), (Path.home(), "~/")):
        if base is not None and resolved.is_relative_to(base.resolve()):
            relative = resolved.relative_to(base.resolve()).as_posix()
            if base is store and relative.split("/")[0] != project_links.PROJECTS_DIR:
                continue
            return prefix + relative
    return str(path)


def memory_lifetimes(args: argparse.Namespace, m: records.Memory) -> lifetimes_settings.Lifetimes:
    """The lifetimes that rule `m`: the user and store ones for a global memory, those of its own project for a
    project memory (the built-in table when its project folder is not known). For read commands: it never prints
    the problems of a settings file."""
    if m.scope == "global":
        return lifetimes_for(args, "global", quiet=True)
    folder = m.path.parent
    # a project folder is `.memory/`, a linked folder in the store (it may hold no mem-project.yaml yet) or a
    # folder that holds mem-project.yaml
    if (
        folder.name != records.PROJECT_DIR
        and not (folder / project_file.PROJECT_FILE).is_file()
        and not in_linked_folder(args, folder)
    ):
        return lifetimes_settings.Lifetimes.builtin()
    return lifetimes_for(args, "project", quiet=True, folder=folder)


def _unconfirmed(m: records.Memory) -> str:
    """A web finding is unchecked until a second source confirms it; a transcript memory until another session shows it."""
    if m.origin == "transcript":
        return (
            ", from transcript, unconfirmed"
            if records.standing(m) == "unconfirmed"
            else ", from transcript"
        )
    return ", web, unconfirmed" if m.origin == "web" else ""


def _tally_line(tally: records.Tally, until: datetime.date) -> str:
    """The `mem show` line of one version; `until` is the date of the next version, or today for the last."""
    days = (until - tally.since).days
    return (
        f"version {tally.number} since {tally.since.isoformat()} ({days} day{'' if days == 1 else 's'}): "
        f"worked {tally.worked}, failed {tally.failed}: {tally.text}"
    )


_LISTS_CACHE = "_memory_lists_cache"


def _print_parent_messages(messages: Sequence[str]) -> None:
    for message in messages:
        print(f"mem: {message}", file=sys.stderr)


def _memory_lists(args: argparse.Namespace) -> list[tuple[str, list[records.Memory]]]:
    """Own project, parents (nearest first, labelled `parent: <folder>`), global: each loaded once per call."""
    cached = getattr(args, _LISTS_CACHE, None)
    if cached is None:
        cached, messages = visible.read_lists(Path.cwd(), os.environ, _optional_store(args))
        _print_parent_messages(messages)
        setattr(args, _LISTS_CACHE, cached)
    return cached


def _named_memories(folder: Path | None) -> list[records.Memory]:
    """The records of a project named by the caller; those of a parent keep the parent's marks (ADR 0047)."""
    loaded = records.load_memories(folder, "project")
    return (
        mark_if_parent(loaded, folder.parent, Path.cwd(), os.environ)
        if folder is not None and loaded
        else loaded
    )


def _memory_pools(args: argparse.Namespace) -> list[tuple[str, list[records.Memory]]]:
    """The lists a handle is looked up in, in the order they win: `--project` looks at that project only."""
    named = getattr(args, "project", None)
    if named:  # an explicit, read-only look at another project
        return [("project", _named_memories(_named_folder(named)))]
    return _memory_lists(args)


def _locate_memory(args: argparse.Namespace, handle: str) -> tuple[str, records.Memory] | None:
    """An exact handle and the list it was found in (`project`, `parent: <folder>` or `global`): the project
    scope wins, then the parents nearest first, then the global one."""
    return next(
        (
            (label, m)
            for label, memories in _memory_pools(args)
            for m in memories
            if m.handle == handle
        ),
        None,
    )


def _memory_handles_by_prefix(args: argparse.Namespace, prefix: str) -> list[str]:
    """The sorted handles that start with `prefix`, each once, over the lists `_locate_memory` reads."""
    return sorted({
        m.handle
        for _, memories in _memory_pools(args)
        for m in memories
        if m.handle.startswith(prefix)
    })


def _find_memory(args: argparse.Namespace, handle: str) -> records.Memory | None:
    located = _locate_memory(args, handle)
    return located[1] if located else None


class NewNoteError(Exception):
    pass


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _log_group(
    root: Path,
    originals: Mapping[Path, bytes],
    action: str,
    moved: Mapping[Path, Path] | None = None,
    group: str | None = None,
) -> None:
    """One `.curation-log` entry per changed file, sharing a `group` id and holding the file's text before the action
    and a digest of its text after it, so `mem restore` can undo them together and refuse when one changed since.
    `moved` names, for a file that was renamed, the path it had before (`from`, hub-relative)."""
    changes = {path: (before, _sha(path.read_bytes())) for path, before in originals.items()}
    safe_io.append_text(
        root / records.CURATION_LOG, _group_entries(root, changes, action, moved, group)
    )


def _group_entries(
    root: Path,
    changes: Mapping[Path, tuple[bytes, str]],
    action: str,
    moved: Mapping[Path, Path] | None = None,
    group: str | None = None,
) -> str:
    """Serialize a group from original bytes and replacement digests."""
    group = group or uuid.uuid4().hex
    stamp = datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    out = []
    for path, (before, after) in changes.items():
        entry = {
            "t": stamp,
            "action": action,
            "handle": path.relative_to(root).as_posix(),
            "group": group,
            "before": before.decode("utf-8"),
            "after": after,
        }
        if moved and path in moved:
            entry["from"] = moved[path].relative_to(root).as_posix()
        out.append(json.dumps(entry, ensure_ascii=False) + "\n")
    return "".join(out)


def _read_body_text(source: str) -> str:
    """The text of the file, or of standard input for `-`, before any check of its content."""
    if source == "-":
        if sys.stdin.isatty():
            raise NewNoteError("--body-file - needs the body on standard input, not a terminal")
        return sys.stdin.read().removeprefix("\ufeff").replace("\r\n", "\n")
    return note_files._read_text(Path(source))


def _read_body(source: str) -> str:
    """The text of a `--body-file` (`-` is standard input); NewNoteError when it cannot be a body."""
    try:
        body = _read_body_text(source)
    except (OSError, UnicodeDecodeError, note_files.FrontmatterError) as exc:
        raise NewNoteError(f"cannot read the body: {exc}") from exc
    if not body.strip():
        raise NewNoteError("the body is empty")
    if body.split("\n", 1)[0].strip() == "---":
        raise NewNoteError(
            "the body starts with a frontmatter fence: pass the text after the frontmatter"
        )
    return body if body.endswith("\n") else body + "\n"


def _section_ref(root: Path, ref: str) -> tuple[document.Synthesis, document.Section]:
    """`s:<h>#<section>` as the synthesis and section it names; ValueError when either is missing."""
    handle, section = document.split_ref(ref)
    path = document.path_of(root / document.SYNTHESES_DIR, handle)
    if section is None or path is None or not path.is_file():
        raise ValueError(
            f"{ref} must name an existing synthesis section: s:<handle>#<section handle>"
        )
    syn = document.load_one(path)
    if syn.error:
        raise ValueError(f"{path.name}: {syn.error}")
    found = next((x for x in syn.sections if x.handle == section), None)
    if found is None:
        raise ValueError(f"no section {section} in s:{handle}")
    return syn, found


def _note_target(rel: str) -> str:
    """How a synthesis part refers to the note stored at `rel` (a store-relative path)."""
    return "../" + rel


def _memory_body(source: str | None) -> str:
    """The text of `--body-file` (`-` is standard input); absent or empty gives an empty body."""
    if not source:
        return ""
    if source == "-":
        if sys.stdin.isatty():
            raise OSError("--body-file - needs the body on standard input, not a terminal")
        return sys.stdin.read().removeprefix("\ufeff").replace("\r\n", "\n")
    return Path(source).read_text(encoding="utf-8").replace("\r\n", "\n")


def _readable(memories: Sequence[records.Memory], today: datetime.date) -> list[records.Memory]:
    """What a reader may be shown: live, and not a global lesson still in quarantine. The tools that corroborate or
    look a record up (the identical-claim check, handles, curate, the capture list) load unfiltered. `cmd_search`,
    `cmd_memories` and `cmd_signal` filter `records.quarantined` directly: the first two because `--all-memories` and
    `--dead` still show dead records, the third because it reads the folders itself and shows no liveness."""
    return [m for m in memories if records.is_live(m, today) and not records.quarantined(m)]


def _rules_layout(arg: str | None = None) -> str:
    """`--layout` wins, then MEM_RULES_LAYOUT (set by the hooks from the option rules_layout); only `grouped` and `digest` switch."""
    env = os.environ.get("MEM_RULES_LAYOUT")
    return arg or (env if env in {"grouped", "digest"} else "flat")


def _rules_digest(
    global_lessons: list[records.Memory], today: datetime.date
) -> tuple[dict | None, dict | None]:
    """The digest file and the topics it may speak for, (None, None) when either cannot be read: callers then print without it."""
    try:
        data = digest_lessons.read(data_dir(os.environ))
        return (
            (data, digest_lessons.topics_of(global_lessons, today))
            if data["topics"]
            else (None, None)
        )
    except Exception:
        logger.debug("reading the rules digest failed", exc_info=True)
        return None, None


def _rules_off() -> bool:
    return os.environ.get("MEM_LOADED_RULES") == "off"


def _fill_attempts(env: Mapping[str, str]) -> dict:
    """The automatic short-form fill's attempts (`fill_key` -> entry), read defensively: a missing, unreadable or
    malformed state reads as no attempts, so curation never fails on it."""
    data = data_dir(env)
    lessons = (
        jobs.read_json(data / "corroborate" / "fill-attempts.json").get("lessons") if data else None
    )
    return lessons if isinstance(lessons, dict) else {}


def shown_error(error: str) -> str:
    """The message of a `Memory.error` (`ClassName: message`) without the class name."""
    head, sep, rest = error.partition(": ")
    return rest if sep and head.isidentifier() else error
