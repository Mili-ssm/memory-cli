"""`confirm` (and `observe`), `refute` and `forget`: the marks that change a memory's observations or its end."""

from __future__ import annotations

import dataclasses
from typing import TYPE_CHECKING, Any

from memory_cli.commands import common, parser_args
from memory_cli.commands.memory.shared import _act, _End, _end_choice, _text_change
from memory_cli.core import write_lock
from memory_cli.memories import model, records

if TYPE_CHECKING:
    import argparse
    import datetime

    from memory_cli.memories.lifetimes import Lifetimes


def parser_add_memory_marks(sub: Any) -> None:
    for name, text in (
        ("confirm", "count one more observation of a memory"),
        ("observe", "alias of confirm"),
    ):
        confirm_parser = parser_args.memory_command(sub, name, text, "handle")
        confirm_parser.add_argument(
            "--until",
            metavar="YYYY-MM-DD",
            help="also set valid_until to this date, marked as chosen by hand",
        )
        confirm_parser.add_argument(
            "--for",
            dest="for_days",
            type=parser_args.for_arg,
            metavar="Nd|none|default",
            help=parser_args.FOR_HELP,
        )
        confirm_parser.add_argument(
            "--source",
            metavar="'session ID'",
            help="another session shows it: add it as a source (exit 3 when already one)",
        )
        confirm_parser.add_argument(
            "--note", metavar="TEXT", help="with --source: a line added to the body"
        )
        confirm_parser.add_argument(
            "--outcome",
            choices=records.OUTCOMES,
            help="with --source: what that session showed about the lesson (default seen)",
        )
        confirm_parser.add_argument(
            "--seen-on",
            type=parser_args.date_arg,
            default=None,
            metavar="YYYY-MM-DD",
            help="with --source: the day of that session (default today)",
        )
        confirm_parser.add_argument(
            "--by-owner",
            action="store_true",
            help="the owner vouches for a transcript lesson: it is established (exit 3 when already)",
        )
        confirm_parser.set_defaults(func=cmd_confirm)
    parser_args.memory_command(
        sub, "refute", "mark a memory refuted", "handle", because=True
    ).set_defaults(func=cmd_refute)
    parser_args.memory_command(
        sub, "forget", "mark a memory forgotten", "handle", because=True
    ).set_defaults(func=cmd_forget)


def _end_changes(end: _End) -> dict:
    """The `update` keys of a chosen end: None removes the date or the mark."""
    return {"valid_until": end.date, "valid_until_set": end.mark}


def _end_text(end: _End) -> str:
    return "no end date" if end.date is None else f"valid until {end.date.isoformat()}"


def _add_plain_source(
    memory: records.Memory, source: str, today: datetime.date, note: str | None
) -> records.Memory:
    """A source (URL, path or session) appended once to a memory that is not from a transcript, with the note."""
    changes: dict = {}
    if source not in memory.sources:
        changes["sources"] = [*memory.sources, source]
    if note and note.strip():
        head = memory.body if memory.body.endswith("\n") or not memory.body else memory.body + "\n"
        changes["body"] = f"{head}{' '.join(note.split())}\n"
    return records.update(memory, today, **changes) if changes else memory


@dataclasses.dataclass(frozen=True)
class _ConfirmOptions:
    """The validated flags of `mem confirm`; `outcome` is None when none was given."""

    end: _End
    source: str | None
    note: str | None
    outcome: str | None
    seen_on: datetime.date | None
    lifetimes: Lifetimes


def _confirm_options(
    args: argparse.Namespace, today: datetime.date, m: records.Memory
) -> _ConfirmOptions:
    lifetimes = common.lifetimes_for(args, m.scope)
    end = _end_choice(args, m.kind, today, lifetimes)
    if m.origin == "transcript" and getattr(args, "for_days", None) == "default":
        # a transcript record's standing rule, not the lifetime of its kind, gives the end that `default` means
        standing = records.standing_changes(
            m, dataclasses.replace(m, valid_until_set=None), today, lifetimes
        )
        end = _End(True, standing["valid_until"], None)
    source = getattr(args, "source", None)
    if source is None and getattr(args, "note", None):
        raise ValueError("--note needs --source")
    if source is None and (getattr(args, "outcome", None) or getattr(args, "seen_on", None)):
        raise ValueError("--outcome and --seen-on need --source")
    if getattr(args, "seen_on", None) is not None and args.seen_on > today:
        raise ValueError("--seen-on cannot be later than today")
    return _ConfirmOptions(
        end,
        source,
        getattr(args, "note", None),
        getattr(args, "outcome", None),
        getattr(args, "seen_on", None),
        lifetimes,
    )


def _confirm_by_owner(
    options: _ConfirmOptions, m: records.Memory, today: datetime.date
) -> tuple[list[str], bool]:
    """The owner confirms a lesson captured from a transcript; True in the second place when it already was."""
    if options.source is not None or options.end.chosen:
        raise ValueError("--by-owner stands alone: it takes no --source, --until or --for")
    if m.origin != "transcript":
        raise ValueError(
            f"m:{m.handle} is not from a transcript: the owner's confirmation applies to a "
            "lesson captured from one"
        )
    if m.status != "active":
        raise ValueError(f"m:{m.handle} is {m.status}: the owner confirms only an active memory")
    if m.owner_confirmed:
        return [f"m:{m.handle}\talready confirmed by the owner: nothing changed"], True
    records.log_before(m, "confirm")
    after = dataclasses.replace(m, owner_confirmed=today)
    records.update(
        m,
        today,
        owner_confirmed=today,
        **records.standing_changes(m, after, today, options.lifetimes),
    )
    return [f"m:{m.handle}\tconfirmed by the owner", *_manual_end_note(options, m, today)], False


def _confirm_check_source(options: _ConfirmOptions, m: records.Memory) -> None:
    source = options.source
    if source is not None and not source.strip():
        raise ValueError("--source is empty")
    if source is not None and m.origin == "transcript" and records.session_key(source) is None:
        raise ValueError(f"--source takes a session ('session <id>'), not {source!r}")
    if options.end.chosen and records.standing(m) == "unconfirmed":
        raise ValueError(
            "a record from a transcript is confirmed only by another session showing it: "
            "use --source 'session <id>', not --until or --for"
        )
    if source is not None and m.status != "active":
        raise ValueError(f"m:{m.handle} is {m.status}: a source is added only to an active memory")


def _confirm_is_counted(options: _ConfirmOptions, m: records.Memory) -> bool:
    """Whether the source is already one of the memory's sources (a session already counted)."""
    source = options.source
    if source is None:
        return False
    if m.origin == "transcript":
        return records.counted(m, source)
    seen = {records.session_key(s) or s.strip() for s in m.sources}
    return (records.session_key(source) or source.strip()) in seen


def _manual_end_note(
    options: _ConfirmOptions, m: records.Memory, today: datetime.date
) -> list[str]:
    """One line saying why a memory stays hidden: its past end date is manual, so no renewal moves it (D11)."""
    end = m.valid_until
    if m.valid_until_set != model.MANUAL or options.end.chosen or end is None or end >= today:
        return []
    note = (
        f"m:{m.handle}\tits end date {end.isoformat()} is manual, so it stays past: "
        "set a new one with --for or --until"
    )
    return [note]


def _confirm_add_case(
    options: _ConfirmOptions, source: str, found: list[records.Memory], today: datetime.date
) -> list[str]:
    """A counted session gets a case only on request: `--outcome` that the memory does not have yet."""
    outcome = options.outcome or "seen"
    records.log_before(found[0], "confirm")
    found[0], _ = records.add_case(found[0], source, options.seen_on or today, outcome, today)
    if not options.end.chosen:
        return [
            f"m:{found[0].handle}\tcase {outcome} added",
            *_manual_end_note(options, found[0], today),
        ]
    records.update(found[0], today, **_end_changes(options.end))
    return [f"m:{found[0].handle}\tcase {outcome} added; {_end_text(options.end)}"]


def _confirm_counted(
    options: _ConfirmOptions, found: list[records.Memory], today: datetime.date
) -> tuple[list[str], bool]:
    """The source is already counted: a case when asked for, else nothing but `--until`; True in the second place
    when the call changed nothing."""
    source = options.source
    m = found[0]
    key = records.session_key(source) if source is not None else None
    if (
        m.origin == "transcript"
        and key
        and source is not None  # a session key comes only from a source
        and options.outcome
        and not records.has_case(m, key, options.outcome)
    ):
        return _confirm_add_case(options, source, found, today), False
    if not options.end.chosen:
        return [
            f"m:{m.handle}\t{source} is already a source: nothing changed",
            *_manual_end_note(options, m, today),
        ], True
    records.log_before(m, "confirm")  # the source is not counted again; the date is still set
    records.update(m, today, **_end_changes(options.end))
    return [f"m:{m.handle}\t{source} is already a source; {_end_text(options.end)}"], True


def _confirm_observe(
    options: _ConfirmOptions, m: records.Memory, today: datetime.date
) -> list[str]:
    """Count one more observation, with the source and the note when given, and `--until`."""
    source = options.source
    records.log_before(m, "confirm")
    if source is not None and m.origin == "transcript":
        updated, _ = records.add_sighting(
            m,
            source,
            today,
            options.note,
            outcome=options.outcome or "seen",
            on=options.seen_on,
            lifetimes=options.lifetimes,
        )
    else:
        updated = records.observe(m, today, options.lifetimes)
        if source is not None:
            updated = _add_plain_source(updated, source.strip(), today, options.note)
    if options.end.chosen:
        updated = records.update(updated, today, **_end_changes(options.end))
    renewed_to = updated.valid_until
    revived = (
        m.valid_until is not None
        and m.valid_until < today
        and renewed_to is not None
        and renewed_to >= today
    )
    tail = f"; valid until {renewed_to.isoformat()}" if revived and renewed_to else ""
    return [
        f"m:{updated.handle}\tobserved {updated.observed}{tail}",
        *_manual_end_note(options, m, today),
    ]


def _confirm_apply(
    args: argparse.Namespace, found: list[records.Memory], today: datetime.date
) -> tuple[list[str], bool]:
    """The lines to print, and whether the call repeated what the memory already had."""
    options = _confirm_options(args, today, found[0])
    if getattr(args, "by_owner", False):
        return _confirm_by_owner(options, found[0], today)
    _confirm_check_source(options, found[0])
    if _confirm_is_counted(options, found[0]):
        return _confirm_counted(options, found, today)
    return _confirm_observe(options, found[0], today), False


@write_lock.locked
def cmd_confirm(args: argparse.Namespace) -> int:
    repeated: list[bool] = []

    def apply(found, today):
        lines, again = _confirm_apply(args, found, today)
        if again:
            repeated.append(True)
        return lines

    code = _act(args, [args.handle], apply, args.command, because=getattr(args, "note", None))
    return 3 if code == 0 and repeated else code


@write_lock.locked
def cmd_refute(args: argparse.Namespace) -> int:
    def apply(found, today):
        _text_change(found, "refuted", "Refuted", args.because, today)
        return [f"m:{found[0].handle}\trefuted"]

    return _act(args, [args.handle], apply, "refute", args.because)


@write_lock.locked
def cmd_forget(args: argparse.Namespace) -> int:
    def apply(found, today):
        _text_change(
            found, "forgotten", "Forgotten", args.because, today, triage=None, triage_reason=None
        )
        return [f"m:{found[0].handle}\tforgotten"]

    return _act(args, [args.handle], apply, "forget", args.because)
