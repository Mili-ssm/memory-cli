"""`memories` and `rules`: list the visible memories and the loaded rules."""

from __future__ import annotations

import argparse
import datetime
import os
import shlex
import shutil
import sys
import textwrap
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.commands import common, read
from memory_cli.commands.memory.shared import _parent_holders, _parent_message
from memory_cli.core import write_lock
from memory_cli.corroborate import decide as corroborate_decide
from memory_cli.memories import records, rules

if TYPE_CHECKING:
    from collections.abc import Sequence

_CLAIM_PREVIEW_CHARS = 160  # a claim longer than this is cut in a listing
_DEFAULT_PAGE = (
    50  # memories a listing prints without --limit or --kind (--names and --limit 0 print all)
)


def _loaded(
    folders: Sequence[tuple[str, Path | None]],
) -> list[tuple[str, Path | None, list[records.Memory]]]:
    out = []
    for scope, folder in folders:
        loaded = records.load_memories(folder, scope)
        for m in loaded:
            if m.error is not None:
                print(f"mem: skipped {common.shown_path(m.path)}: {m.error}", file=sys.stderr)
        out.append((scope, folder, loaded))
    return out


def _flat(text: str) -> str:
    return " ".join(
        text.split()
    )  # a hand-edited tab or newline must not split the claim's paragraph


def _preview(claim: str) -> str:
    """The claim on one line, cut to `_CLAIM_PREVIEW_CHARS` with an ellipsis: `mem show` prints it whole."""
    flat = _flat(claim)
    return (
        flat if len(flat) <= _CLAIM_PREVIEW_CHARS else flat[: _CLAIM_PREVIEW_CHARS - 1] + "\u2026"
    )


def _non_negative(text: str) -> int:
    value = int(text)
    if value < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return value


def add_memories_arguments(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--kind", choices=records.KINDS)
    parser.add_argument(
        "--quarantine",
        action="store_true",
        help="only the global lessons in quarantine (not shown anywhere else until corroborated)",
    )
    parser.add_argument(
        "--dead", action="store_true", help="also list refuted, superseded, cold and forgotten"
    )
    parser.add_argument("--names", action="store_true", help="list only the m:<handle> names")
    parser.add_argument(
        "--pretty",
        action="store_true",
        help="group by topic (with --full, also wrap claims to the terminal width)",
    )
    parser.add_argument(
        "--full",
        action="store_true",
        help="print each memory's whole text under a heading, not one line per memory",
    )
    parser.add_argument(
        "--limit",
        type=_non_negative,
        metavar="N",
        help=(
            f"list at most N memories (default: {_DEFAULT_PAGE} without --kind, all with --kind or "
            "--names; 0 lists all)"
        ),
    )
    parser.add_argument(
        "--offset", type=_non_negative, metavar="N", default=0, help="skip the first N memories"
    )


def _memory_meta(m: records.Memory, args: argparse.Namespace, today: datetime.date) -> str:
    dead = common._memory_status(m, today, common.memory_lifetimes(args, m), named=True)
    created = m.created.isoformat() if m.created else "undated"
    return (
        f"{m.kind}{f' · topic: {m.topic}' if m.topic else ''} · observed {m.observed} · {created}"
        f"{common._unconfirmed(m).replace(', ', ' · ')}"
        f"{' · quarantine' if args.quarantine else ''}"
        f"{' · ' + dead if dead else ''}"
    )


def _memories_footer(shown: list[records.Memory]) -> str:
    if not shown:
        return "0 memories"
    topics = len({m.topic for m in shown if m.topic})
    bare = sum(1 for m in shown if not m.topic)
    memories = "1 memory" if len(shown) == 1 else f"{len(shown)} memories"
    return (
        f"{memories} · {topics} {'topic' if topics == 1 else 'topics'}"
        f"{f' ({bare} without topic)' if bare else ''}"
    )


def _memories_groups(shown: list[records.Memory]) -> list[tuple[str, list[records.Memory]]]:
    """Topic groups by count descending then name; the no-topic group last."""
    groups: dict[str, list[records.Memory]] = {}
    for m in shown:
        groups.setdefault(m.topic or "", []).append(m)
    named = sorted(((t, g) for t, g in groups.items() if t), key=lambda x: (-len(x[1]), x[0]))
    return [*named, *([("no topic", groups[""])] if "" in groups else [])]


def _memory_entry(m: records.Memory, args: argparse.Namespace, today: datetime.date) -> str:
    claim = _flat(m.claim)
    if args.pretty:  # only the full form has a paragraph to wrap
        claim = textwrap.fill(claim, width=shutil.get_terminal_size((100, 24)).columns)
    return f"### m:{m.handle}\n{_memory_meta(m, args, today)}\n\n{claim}"


def _memories_body(
    items: list[records.Memory], args: argparse.Namespace, today: datetime.date
) -> str:
    if args.names:
        return "\n".join(f"{'- ' if args.pretty else ''}m:{m.handle}" for m in items)
    if args.full:
        return "\n\n".join(_memory_entry(m, args, today) for m in items)
    return "\n".join(read._memory_line(m, today, common.memory_lifetimes(args, m)) for m in items)


def _page_size(args: argparse.Namespace) -> int | None:
    """Memories per page; None prints them all (`--limit 0`, or no `--limit` with `--names` or `--kind`)."""
    if args.limit is None:
        return None if args.names or args.kind else _DEFAULT_PAGE
    return args.limit or None


def _continue_command(args: argparse.Namespace, end: int) -> str:
    """The command that prints the next page: this call's scope, filters and form, from `end`."""
    words = ["mem", "memories"]
    if args.project:
        words += ["--project", args.project]
    words += [
        flag
        for flag, on in (
            ("--global", args.is_global),
            ("--all", args.all),
            ("--dead", args.dead),
            ("--quarantine", args.quarantine),
            ("--names", args.names),
            ("--pretty", args.pretty),
            ("--full", args.full),
        )
        if on
    ]
    if args.kind:
        words += ["--kind", args.kind]
    if args.limit:
        words += ["--limit", str(args.limit)]
    return shlex.join([*words, "--offset", str(end)])


def _more_line(left: int, args: argparse.Namespace, end: int) -> str:
    noun = "memory" if left == 1 else "memories"
    names = "--names lists them all by handle; " if args.limit is None and not args.names else ""
    return f"-- {left} more {noun}; {names}continue with: {_continue_command(args, end)}"


def _print_memories(
    matched: list[records.Memory], args: argparse.Namespace, today: datetime.date
) -> None:
    size = _page_size(args)
    end = args.offset + size if size else len(matched)
    shown = matched[args.offset : end]
    if args.pretty:
        text = "\n\n".join(
            f"## {topic} ({len(items)})\n\n{_memories_body(items, args, today)}"
            for topic, items in _memories_groups(shown)
        )
    else:
        text = _memories_body(shown, args, today)
    if shown:
        print(f"{text}\n")
    if end < len(matched):
        print(_more_line(len(matched) - end, args, end))
    print(_memories_footer(shown))


def cmd_memories(args: argparse.Namespace) -> int:
    today = datetime.date.today()
    if args.project:
        named = common._other_projects([args.project], False)
        if named is None:
            return 2
        folder = common._named_folder(args.project)
        if folder is not None and not folder.is_dir():
            print(
                f"mem: the memory folder of project {args.project} was not found: {folder} (moved or deleted?)",
                file=sys.stderr,
            )
            return 2
        folders = [("project", folder)]
    else:
        folders = common._memory_folders(args)
        if not args.all:
            folders = [f for f in folders if (f[0] == "global") == args.is_global]
    shown = [
        m
        for _, _, loaded in _loaded(folders)
        for m in loaded
        if m.error is None
        and (args.kind is None or m.kind == args.kind)
        and (
            args.dead or records.is_live(m, today) or (args.quarantine and m.status == "active")
        )  # a lapsed lesson in quarantine is still listed
        and records.quarantined(m) == args.quarantine
    ]
    shown.sort(
        key=lambda m: (m.kind != "state", -(m.created or datetime.date.min).toordinal(), m.handle)
    )
    _print_memories(shown, args, today)
    return 0


RULES_OFF_NOTICE = "Loaded rules are switched off (plugin option loaded_rules): nothing below loads at session start."


def _rules_read_targets(
    args: argparse.Namespace, pool: list[records.Memory], unread: list[records.Memory]
) -> list[records.Memory] | None:
    """The memories `--read` names (`all` is every unread short form); None, with the error printed, when one is not live."""
    if args.read == ["all"]:
        return unread
    names = [raw.removeprefix("m:") for raw in args.read]
    mine = {
        m.handle for m in pool if m.scope == "project"
    }  # the project's own handle wins over a parent's
    holders = _parent_holders() if any(n not in mine for n in names) else {}
    targets = []
    for raw, name in zip(args.read, names, strict=True):
        hit = next(
            (m for m in pool if m.handle == name), None
        )  # project first: the order of the scopes
        held = None if name in mine else holders.get(name)
        if held is not None:
            print(_parent_message(name, *held), file=sys.stderr)
            return None
        if hit is None:
            print(f"mem: no live memory named {raw}", file=sys.stderr)
            return None
        targets.append(hit)
    return targets


def _rules_read_only_refused(args: argparse.Namespace, targets: list[records.Memory]) -> bool:
    """True, with the reason printed, when a target sits in a store that cannot be written."""
    store = common._optional_store(args)
    for m in targets:
        if common._read_only_store(store, m.path.resolve()):
            print(
                common._READ_ONLY_PROJECT if m.scope == "project" else common._READ_ONLY_MEMORIES,
                file=sys.stderr,
            )
            return True
    return False


def _rules_print_unread(unread: list[records.Memory]) -> None:
    for m in unread:
        print(f"m:{m.handle}\t{m.scope}\t{m.short}\n\tclaim: {_flat(m.claim)}")
    if not unread:
        print("No short form is waiting to be read.")


def _rules_mark_read(targets: list[records.Memory], today: datetime.date) -> None:
    for m in targets:
        if m.short_by:
            records.log_before(m, "edit")
            records.update(m, today, short_by=None)
        print(f"m:{m.handle}\tread")


def _rules_unread(args: argparse.Namespace, today: datetime.date) -> int:
    """`--unread` lists the short forms a model wrote that nobody read; `--read` marks them read."""
    if args.unread and args.read:
        print("mem: --unread and --read cannot be used together.", file=sys.stderr)
        return 2
    scopes = _loaded(common._memory_folders(args))
    pool = [
        m
        for _, _, loaded in scopes
        for m in loaded
        if m.error is None and records.is_live(m, today)
    ]
    unread = [m for m in pool if m.short_by == "model" and m.short]
    if args.unread:
        _rules_print_unread(unread)
        return 0
    targets = _rules_read_targets(args, pool, unread)
    if targets is None or _rules_read_only_refused(args, targets):
        return 2
    _rules_mark_read(targets, today)
    return 0


def _rules_stuck(
    choice: rules.Choice, root: Path | None, attempts: dict, today: datetime.date
) -> int:
    """How many established lessons without a short form the automatic fill will not write."""
    if common._rules_off():
        return 0  # the pass skips the fill while the loaded rules are off (`cmd_auto` of mem-corroborate)
    return sum(
        1
        for m in choice.unready_lessons
        if (root is not None or m.scope != "project")
        and corroborate_decide.fill_wont_write(
            m, root if m.scope == "project" else None, attempts, today
        )
    )


def _rules_unready_sentence(choice: rules.Choice, stuck: int) -> str:
    """The line about the established lessons that have no short form yet, and who writes it."""
    unready = f"{choice.unready} established lesson{' has' if choice.unready == 1 else 's have'} no short form yet"
    if common._rules_off():
        return unready + "."
    if stuck == choice.unready:
        return (
            unready
            + ": the automatic fill will not write "
            + f"{'it, so it needs' if stuck == 1 else 'them, so they need'} curation (mem curate)."
        )
    if stuck:
        return (
            unready
            + f": {stuck} need{'s' if stuck == 1 else ''} curation (mem curate), the background pass writes the "
            + f"{'other' if choice.unready - stuck == 1 else 'others'} when auto_capture is on (mem-corroborate status shows the last one)."
        )
    return (
        unready
        + ": the background pass writes them when auto_capture is on (mem-corroborate status shows the last one)."
    )


def _rules_more_line(m: records.Memory, why: str) -> str:
    """One row of `mem rules --more`: a lesson that was left out, and why."""
    claim = _preview(rules.shown_text(m.claim, m))
    return f"m:{m.handle}\t{m.scope}\t{why}\t{rules.mark_of(m)}\t{m.topic or '-'}\t{claim}\t{records.mark_words(m) or '-'}"


def _rules_more(more: str | bool, choice: rules.Choice, unready: str) -> int:
    """`mem rules --more [topic]`: list the lessons left out of the loaded rules (all, or one topic)."""
    topic = None if more is True else more
    shown = [
        (m, why)
        for m, why in choice.left
        if topic is None or (m.topic or "other") == topic or (topic == "other" and not m.topic)
    ]
    order = [t for t, _ in rules.topic_counts(choice)] + [None]
    if shown:
        print(rules.UNMARKED)
    for group in order:
        for m, why in (x for x in shown if x[0].topic == group):
            print(_rules_more_line(m, why))
    if shown:
        print("mem show m:<handle> prints a whole lesson.")
    else:
        print("No lessons left out" + (f" under {topic}." if topic else "."))
    if choice.unready:
        print(unready)
    return 0


def _rules_print(
    args: argparse.Namespace,
    choice: rules.Choice,
    global_: list[records.Memory],
    today: datetime.date,
    unready: str,
) -> int:
    """Print the rules block, the index lines and the lessons that failed after they loaded."""
    digest_data, topics = common._rules_digest(global_, today)
    lines = rules.block(
        choice, common._rules_layout(args.layout), digest=digest_data, topics=topics
    )
    print("\n".join(lines) if lines else "No rules loaded.")
    index = rules.index_lines(choice, digest=digest_data, topics=topics)
    if index:  # also alone: index-only lessons are reachable when no rule loads
        print("\n".join(index))
    if not lines and choice.unready:
        print(unready)
    failed = [
        (m, words)
        for m in [*choice.loaded, *(m for m, why in choice.left if why == rules.OVER)]
        if (words := records.mark_words(m))
    ]
    if failed:
        print("Failed after it loaded:")
        for m, words in failed:
            print(f"m:{m.handle}\t{words}")
    return 0


def cmd_rules(args: argparse.Namespace) -> int:
    """Print the rules block and the line after it exactly as session start does; --more lists what was left out."""
    today = datetime.date.today()
    if args.unread or args.read:
        run = write_lock.locked(_rules_unread) if args.read else _rules_unread
        return run(args, today)
    (_, _, project), (_, _, global_) = _loaded(common._memory_folders(args))
    try:
        root = records.project_root(Path.cwd(), os.environ)
    except OSError:
        root = None
    project = records.mark_repository(
        project, records.tracked_memories(root) if root else frozenset()
    )
    choice = rules.choose(project, global_, today)
    if common._rules_off():
        print(RULES_OFF_NOTICE)
    stuck = _rules_stuck(choice, root, common._fill_attempts(os.environ), today)
    unready = _rules_unready_sentence(choice, stuck)
    if args.more is not None:
        return _rules_more(args.more, choice, unready)
    return _rules_print(args, choice, global_, today, unready)
