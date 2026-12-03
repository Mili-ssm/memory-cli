"""`remember`: write a memory in the project or the global folder."""

from __future__ import annotations

import dataclasses
import datetime
import os
import re
import sys
import time
from pathlib import Path
from typing import TYPE_CHECKING, Any

from memory_cli.commands import common, parser_args, projects
from memory_cli.commands.memory.shared import (
    _approval,
    _check_short_claim,
    _check_short_topic,
    _end_choice,
    register_project,
)
from memory_cli.core import write_lock
from memory_cli.memories import locations, records
from memory_cli.settle import state as settle_state

if TYPE_CHECKING:
    import argparse
    from collections.abc import Sequence

    from memory_cli.commands.memory.shared import (
        _End,
    )


def parser_add_remember(sub: Any) -> None:
    remember_parser = sub.add_parser(
        "remember", help="write a memory in the project or, with --global, in the global folder"
    )
    remember_parser.add_argument("--kind", required=True, choices=records.KINDS)
    remember_parser.add_argument("--claim", required=True)
    remember_parser.add_argument(
        "--body-file", metavar="PATH", help="text (or - for standard input); may be empty"
    )
    remember_parser.add_argument("--context")
    remember_parser.add_argument(
        "--short",
        metavar="TEXT",
        help="the claim as one line of at most 120 characters, loaded at session start",
    )
    remember_parser.add_argument("--user-read", action="store_true", help=parser_args.USER_READ)
    remember_parser.add_argument(
        "--topic", metavar="TEXT", help="one or two lowercase words that group rules"
    )
    remember_parser.add_argument(
        "--valid-until", type=parser_args.date_arg, default=None, metavar="YYYY-MM-DD"
    )
    remember_parser.add_argument(
        "--until",
        type=parser_args.date_arg,
        default=None,
        metavar="YYYY-MM-DD",
        help="the same as --valid-until",
    )
    remember_parser.add_argument(
        "--for",
        dest="for_days",
        type=parser_args.for_arg,
        metavar="Nd|none|default",
        help=parser_args.FOR_HELP,
    )
    remember_parser.add_argument("--source", action="append", default=[], metavar="URL_OR_PATH")
    remember_parser.add_argument(
        "--origin",
        choices=records.ORIGINS,
        help="where the claim came from when not a session: web (a finding), pipeline (a pipeline's write) "
        "or transcript (a lesson captured from a session transcript)",
    )
    remember_parser.add_argument(
        "--reach", choices=records.REACHES, help="how far the lesson reaches"
    )
    remember_parser.add_argument(
        "--weight",
        choices=records.WEIGHTS,
        help="how much it weighs: light needs 1 session to be established, medium 2, strong 3",
    )
    remember_parser.add_argument(
        "--outcome",
        choices=records.OUTCOMES,
        help="what the session showed about the lesson; recorded as a case of its log",
    )
    remember_parser.add_argument(
        "--seen-on",
        type=parser_args.date_arg,
        default=None,
        metavar="YYYY-MM-DD",
        help="the day of the session, when it is not today",
    )
    remember_parser.add_argument("--global", dest="is_global", action="store_true")
    remember_parser.add_argument(
        "--force", action="store_true", help="write even when a memory has the same claim"
    )
    remember_parser.add_argument(
        "--owner-approved", action="store_true", help=parser_args.OWNER_APPROVED
    )
    remember_parser.set_defaults(func=cmd_remember)


def _same_claim(a: str, b: str) -> bool:
    """Exact duplicate by word sequence in any script; claims with no word characters compare as stripped text."""
    wa, wb = re.findall(r"\w+", a.casefold()), re.findall(r"\w+", b.casefold())
    return wa == wb if wa or wb else a.strip() == b.strip()


def _add_sightings(
    same: Sequence[records.Memory],
    args: argparse.Namespace,
    today: datetime.date,
    folder: Path,
    project: Path | None,
) -> bool:
    """An identical claim from another session: when both the existing record and this call come from a transcript,
    the session goes onto the existing record. True when the call was handled (the caller still exits 3)."""
    keys = [records.sighting_entry(*f) for f in map(records.sighting, args.source) if f]
    target = next((m for m in same if m.origin == "transcript"), None)
    if target is None or getattr(args, "origin", None) != "transcript" or not keys:
        return False
    added = cased = False
    for key in keys:
        if records.counted(target, key):
            print(f"mem: {key} is already counted for m:{target.handle}.", file=sys.stderr)
            explicit = getattr(args, "outcome", None)
            sid = records.session_key(key)
            if explicit and sid and not records.has_case(target, sid, explicit):
                records.log_before(target, "confirm")
                target, _ = records.add_case(
                    target, key, getattr(args, "seen_on", None) or today, explicit, today
                )
                cased = True
                print(f"mem: case {explicit} added to m:{target.handle}.", file=sys.stderr)
            continue
        records.log_before(target, "confirm")
        target, _ = records.add_sighting(
            target,
            key,
            today,
            outcome=getattr(args, "outcome", None) or "seen",
            on=getattr(args, "seen_on", None),
            lifetimes=common.lifetimes_for(args, target.scope, project),
        )
        added = True
        print(f"mem: {key} added to m:{target.handle}.", file=sys.stderr)
    print(f"m:{target.handle}\t{'sighting' if added else 'case' if cased else 'already counted'}")
    return True


class _RememberRefusalError(Exception):
    """`mem remember` refused the call, after a message on stderr; `code` is its exit code."""

    def __init__(self, code: int) -> None:
        super().__init__(code)
        self.code = code


@dataclasses.dataclass(frozen=True)
class _RememberTarget:
    """Where a memory is written: its scope, the folder, and the project root for a project memory."""

    scope: str
    folder: Path
    project: Path | None


def _refuse(code: int | None) -> None:
    """Stop `mem remember` with `code` when a check returned one."""
    if code:
        raise _RememberRefusalError(code)


def _remember_check_args(args: argparse.Namespace) -> None:
    args.claim = " ".join(args.claim.split())
    if args.context is not None:
        args.context = " ".join(args.context.split()) or None
    if not args.claim:
        print("mem: the claim is empty.", file=sys.stderr)
        raise _RememberRefusalError(2)
    if args.kind not in records.KINDS:
        print(f"mem: unknown kind {args.kind!r}.", file=sys.stderr)
        raise _RememberRefusalError(2)
    _refuse(_check_short_topic(args))
    _refuse(_check_short_claim(args, args.claim))


def _remember_global_target(store: Path | None) -> _RememberTarget:
    folder = records.memories_root(os.environ, store)
    if folder is None:
        print(
            'mem: no folder for global memories: set the plugin\'s "memories" option, '
            'or MEM_MEMORIES, or use a store made with "mem init".',
            file=sys.stderr,
        )
        raise _RememberRefusalError(2)
    if common._read_only_store(store, folder.resolve()):
        print(common._READ_ONLY_MEMORIES, file=sys.stderr)
        raise _RememberRefusalError(2)
    return _RememberTarget("global", folder, None)


def _remember_project_target(args: argparse.Namespace, store: Path | None) -> _RememberTarget:
    project = records.project_root(Path.cwd(), os.environ)
    if project is None:
        print(
            "mem: not inside a git repository: pass --global, or set MEM_PROJECT to the project folder.",
            file=sys.stderr,
        )
        raise _RememberRefusalError(2)
    folder = records.memory_folder(project, os.environ)
    if common._read_only_store(store, project) or common._read_only_store(store, folder.resolve()):
        print(common._READ_ONLY_PROJECT, file=sys.stderr)
        raise _RememberRefusalError(2)
    return _RememberTarget("project", folder, project)


def _remember_auto_link(
    args: argparse.Namespace, store: Path | None, target: _RememberTarget
) -> _RememberTarget:
    """Link the project to the store when the owner's `link-remotes` says so, and answer the target again. Runs
    after the options are validated: a refused command links nothing."""
    if (
        target.project is None
        or getattr(args, "origin", None)
        is not None  # a typed `mem remember`; pipelines and capture name one
        or locations.auto_link(
            target.project, os.environ, store, lambda: projects.link_here(args.root)
        )
        is None
    ):
        return target
    return _remember_project_target(args, store)


def _remember_target(args: argparse.Namespace, store: Path | None) -> _RememberTarget:
    return (
        _remember_global_target(store) if args.is_global else _remember_project_target(args, store)
    )


def _remember_check_options(args: argparse.Namespace, today: datetime.date) -> None:
    if not args.source and (getattr(args, "outcome", None) or getattr(args, "seen_on", None)):
        print("mem: --outcome and --seen-on need --source.", file=sys.stderr)
        raise _RememberRefusalError(2)
    if getattr(args, "seen_on", None) is not None and args.seen_on > today:
        print("mem: --seen-on cannot be later than today.", file=sys.stderr)
        raise _RememberRefusalError(2)
    if args.kind in {"finding", "document"} and not args.source:
        print(f"mem: a {args.kind} needs at least one --source.", file=sys.stderr)
        raise _RememberRefusalError(2)


def _remember_body(args: argparse.Namespace) -> str:
    try:
        return common._memory_body(args.body_file)
    except (OSError, UnicodeDecodeError) as exc:
        print(f"mem: cannot read the body: {exc}", file=sys.stderr)
        raise _RememberRefusalError(2) from exc


def _remember_check_text(args: argparse.Namespace, body: str) -> None:
    """Refuse a text that looks like a secret (4), and for the global scope one with a forbidden term."""
    if common._refuse_secret([
        args.claim,
        args.context or "",
        body,
        *args.source,
        args.short or "",
    ]):
        raise _RememberRefusalError(4)
    if args.is_global:
        _refuse(
            common._check_terms(
                [
                    args.claim,
                    args.context or "",
                    body,
                    *args.source,
                    records.slug_of(args.claim),
                    args.short or "",
                ],
                args.kind,
                args.owner_approved,
            )
        )


def _remember_check_sessions(args: argparse.Namespace) -> None:
    """A source of a transcript record that starts like a session entry must be one."""
    if getattr(args, "origin", None) != "transcript":
        return
    for source in args.source:
        if (
            " ".join(source.split()).lower().startswith(records.SESSION_PREFIX)
            and records.sighting(source) is None
        ):
            print(
                f"mem: --source {source!r} is not a session entry: write 'session <id>' or "
                f"'session <id> project <{records.PROJECT_KEY_LEN} hex characters>'.",
                file=sys.stderr,
            )
            raise _RememberRefusalError(2)


def _remember_check_end(
    args: argparse.Namespace, target: _RememberTarget, today: datetime.date
) -> _End:
    """The end date of `remember`; refused (exit 2) with both flags, or for a record from a transcript that no
    session has established."""
    lifetimes = common.lifetimes_for(args, target.scope, target.project)
    try:
        end = _end_choice(args, args.kind, today, lifetimes)
    except ValueError as exc:
        print(f"mem: {exc}", file=sys.stderr)
        raise _RememberRefusalError(2) from exc
    if getattr(args, "origin", None) != "transcript" or not end.chosen:
        return end
    draft = records.Memory(
        target.scope,
        target.folder,
        "",
        args.kind,
        args.claim,
        today,
        1,
        "active",
        None,
        None,
        records.normalized_sources(args.source),
        "",
        None,
        origin="transcript",
        weight=getattr(args, "weight", None),
    )
    if records.standing(draft) != "established":
        print(
            f"mem: an end date (--until, --valid-until, --for) is refused: the life of a record from a "
            f"transcript is {lifetimes.of('unconfirmed')} days from the last session that showed it.",
            file=sys.stderr,
        )
        raise _RememberRefusalError(2)
    return end


def _remember_same_claim(
    args: argparse.Namespace, existing: list[records.Memory], live: list[records.Memory]
) -> list[records.Memory]:
    """The live memories with the claim, and, for a call from a session, the lapsed ones from a transcript."""
    from_session = getattr(args, "origin", None) == "transcript" and any(
        map(records.session_key, args.source)
    )
    lapsed = [
        m
        for m in existing
        if from_session
        and m.error is None
        and m.status == "active"
        and m.origin == "transcript"
        and m not in live
    ]
    return [m for m in live + lapsed if _same_claim(m.claim, args.claim)]


def _remember_check_duplicates(
    args: argparse.Namespace,
    target: _RememberTarget,
    today: datetime.date,
    existing: list[records.Memory],
    live: list[records.Memory],
) -> None:
    """Exit 3 when the claim exists, unless `--force`."""
    if args.force:
        return
    same = _remember_same_claim(args, existing, live)
    if not same:
        return
    if _add_sightings(same, args, today, target.folder, target.project):
        raise _RememberRefusalError(3)
    for m in same:
        print(f"m:{m.handle}\t{m.claim}", file=sys.stderr)
    print(
        f'mem: a memory with the same claim exists; run "mem observe m:{same[0].handle}" if it is the same, '
        "or repeat with --force to write a new one.",
        file=sys.stderr,
    )
    raise _RememberRefusalError(3)


def _remember_exclude_failed(target: _RememberTarget) -> bool:
    """Keep `.memory/` out of git status for a project; True when that failed. A linked folder is not in the repository."""
    project = target.project
    if project is None or target.folder.parent != project:
        return False
    try:
        records.ensure_excluded(project)
    except OSError:
        return True
    return False


def _remember_write(
    args: argparse.Namespace,
    target: _RememberTarget,
    body: str,
    today: datetime.date,
    end: _End,
) -> records.Memory:
    try:
        return records.write_memory(
            target.folder,
            target.scope,
            kind=args.kind,
            claim=args.claim,
            body=body,
            today=today,
            context=args.context,
            valid_until=end.date,
            valid_until_set=end.mark,
            lifetimes=common.lifetimes_for(args, target.scope, target.project),
            sources=args.source,
            origin=getattr(args, "origin", None),
            reach=getattr(args, "reach", None),
            weight=getattr(args, "weight", None),
            short=args.short or None,
            topic=args.topic or None,
            short_by="model" if args.short and not getattr(args, "user_read", False) else None,
            outcome=getattr(args, "outcome", None),
            on=getattr(args, "seen_on", None),
        )
    except (ValueError, OSError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        raise _RememberRefusalError(2) from exc


def _remember_report(
    m: records.Memory,
    target: _RememberTarget,
    exclude_failed: bool,
    related: Sequence[records.Memory],
) -> None:
    """The handle and path on stdout; the warning and the related memories on stderr."""
    register_project(target.project)
    if target.project is None:
        rel = m.path.relative_to(target.folder)
    elif target.folder.parent == target.project:
        rel = m.path.relative_to(target.project)
    else:  # a linked folder: the path inside the store, never the owner's home
        rel = m.path.relative_to(target.folder.parent.parent)
    print(f"m:{m.handle}\t{rel.as_posix()}")
    if exclude_failed:
        print(
            "mem: could not add .memory/ to .git/info/exclude; the folder may appear in git status.",
            file=sys.stderr,
        )
    if related:
        print(
            'related memories (if one is the same, run "mem observe m:<handle>"; if one says the opposite, keep both):',
            file=sys.stderr,
        )
        for r in related:
            print(
                f"m:{r.handle}\t[{r.kind}, observed {r.observed}, {r.created.isoformat() if r.created else '?'}]\t{r.claim}",
                file=sys.stderr,
            )


def _remember_log(
    args: argparse.Namespace,
    store: Path | None,
    target: _RememberTarget,
    m: records.Memory,
    today: datetime.date,
) -> None:
    common.log_usage(store, {"cmd": "remember", "scope": target.scope, **_approval(args)})
    if (
        target.scope == "global"
        and getattr(args, "origin", None) != "pipeline"
        and not records.quarantined(m)
    ):
        settle_state.maybe_start(target.folder, store, os.environ, time.time(), today)


def _remember(args: argparse.Namespace) -> None:
    """The steps of `mem remember`; a refusal raises `_RememberRefusalError`."""
    today = datetime.date.today()
    store = common._optional_store(args)
    _remember_check_args(args)
    target = _remember_target(args, store)
    _remember_check_options(args, today)
    body = _remember_body(args)
    _remember_check_text(args, body)
    _remember_check_sessions(args)
    target = _remember_auto_link(args, store, target)  # runs `git`: before the write lock
    end = _remember_check_end(args, target, today)
    with (
        write_lock.held()
    ):  # load, duplicate check and write; the report and the log start `git` and wait
        existing = records.load_memories(target.folder, target.scope)
        live = [m for m in existing if records.is_live(m, today)]
        _remember_check_duplicates(args, target, today, existing, live)
        related = records.match_memories(
            common._readable(live, today),
            records.tokenize(args.claim),
            today,
            tokenize=records.tokenize,
        )
        exclude_failed = _remember_exclude_failed(target)
        m = _remember_write(args, target, body, today, end)
    _remember_report(m, target, exclude_failed, related)
    _remember_log(args, store, target, m, today)


@write_lock.exits_busy
def cmd_remember(args: argparse.Namespace) -> int:
    try:
        _remember(args)
    except _RememberRefusalError as refusal:
        return refusal.code
    return 0
