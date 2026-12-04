"""Helpers the command families of `commands.memory` share: the memory a command names, the parent and child project checks, the reason and the end of a memory, and the writable store."""

from __future__ import annotations

import datetime
import logging
import os
import sys
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import yaml

from memory_cli.commands import common
from memory_cli.core import safe_io
from memory_cli.core.platform import files
from memory_cli.memories import model, move, records, visible
from memory_cli.memories.lifetimes import Lifetimes

if TYPE_CHECKING:
    import argparse
    from collections.abc import Callable, Sequence

logger = logging.getLogger(__name__)


def register_project(project: Path | None) -> None:
    """Record the project in the local registry; never fails or prints, the command it follows has succeeded.
    A sandboxed session writes no registry."""
    if project is None or safe_io.sandbox_active(os.environ):
        return
    try:
        records.register_project(common.data_dir(os.environ), project, datetime.date.today())
    except Exception:
        logger.debug("registering the project failed", exc_info=True)


def _approval(args: argparse.Namespace) -> dict[str, bool]:
    return {"owner_approved": True} if getattr(args, "owner_approved", False) else {}


def _check_short_topic(args: argparse.Namespace) -> int | None:
    """Collapse the whitespace of `args.short`, then 2 after a message when it or `args.topic` is not valid
    (empty is allowed: it means none), else None."""
    if args.short and len(args.short.splitlines()) > 1:
        print("mem: the short form must be one line: it has a line break.", file=sys.stderr)
        return 2
    if args.short is not None:
        args.short = " ".join(args.short.split())
    if args.short and not records.valid_short(args.short):
        print(
            f"mem: the short form must be one line of at most {records.SHORT_LIMIT} characters.",
            file=sys.stderr,
        )
        return 2
    if args.topic and not records.valid_topic(args.topic):
        print(
            f"mem: the topic must be one or two lowercase words, at most {records.TOPIC_LIMIT} characters, "
            f'not "other".',
            file=sys.stderr,
        )
        return 2
    return None


def _check_short_claim(args: argparse.Namespace, claim: str) -> int | None:
    """2 after a message when `--user-read` has no `--short`, or a short form the owner did not read is stronger
    than the claim it will sit on; else None."""
    user_read = getattr(args, "user_read", False)
    if user_read and args.short is None:
        print(
            "mem: --user-read goes with --short: it says the owner read that text.", file=sys.stderr
        )
        return 2
    if args.short and not user_read and (reasons := model.short_problems(claim, args.short)):
        print(
            "mem: the short form is refused: "
            + "; ".join(reasons)
            + ". Reword it, or pass --user-read if the "
            "owner read this text.",
            file=sys.stderr,
        )
        return 2
    return None


class _End(NamedTuple):
    """The end date a flag asked for: whether one was chosen, the date (None: no date) and the mark."""

    chosen: bool
    date: datetime.date | None
    mark: str | None


def _flag_date(flag: str, value: str | datetime.date) -> datetime.date:
    if isinstance(value, datetime.date):
        return value
    try:
        return datetime.date.fromisoformat(value)
    except ValueError:
        raise ValueError(f"{flag} needs a date as YYYY-MM-DD, not {value!r}") from None


def _end_choice(
    args: argparse.Namespace,
    kind: str,
    today: datetime.date,
    lifetimes: Lifetimes | None,
) -> _End:
    """The end date that `--until` (on remember also `--valid-until`) or `--for` ask for, and the mark: a date or
    a "no date" chosen by hand is marked manual; `--for default` is the date the settings give `kind` and no
    mark. ValueError when both flags are given. `lifetimes` is needed only for `--for default`."""
    given = {
        flag: value
        for flag, value in (
            ("--until", getattr(args, "until", None)),
            ("--valid-until", getattr(args, "valid_until", None)),
        )
        if value is not None
    }
    span = getattr(args, "for_days", None)
    if len(given) > 1:
        raise ValueError("--until and --valid-until are one flag: give only one")
    if given and span is not None:
        raise ValueError(f"{next(iter(given))} and --for cannot be used together")
    if given:
        flag, value = next(iter(given.items()))
        return _End(True, _flag_date(flag, value), model.MANUAL)
    return _end_of_span(span, kind, today, lifetimes)


def _end_of_span(
    span: str | None, kind: str, today: datetime.date, lifetimes: Lifetimes | None
) -> _End:
    """The end `--for` asks for: `<N>d`, `none`, `default` or (None) no end chosen."""
    if span is None:
        return _End(False, None, None)
    if span == "default":
        return _End(True, (lifetimes or Lifetimes.builtin()).end(kind, today), None)
    if span == "none":
        return _End(True, None, model.MANUAL)
    return _End(True, today + datetime.timedelta(days=int(span.removesuffix("d"))), model.MANUAL)


def _memory_scopes(args: argparse.Namespace) -> dict[str, dict[str, records.Memory]]:
    """The memories of each scope by handle."""
    return visible.scopes(Path.cwd(), os.environ, common._optional_store(args))


def _parent_holders() -> dict[str, tuple[str, str]]:
    """Where the nearest parent whose memories hold each handle is, as (`name (path from here)`, the path of this
    project from that parent: the `--to` of the move that brings the memory here), read once per command; nothing
    is written."""
    project = visible.current_project(Path.cwd(), os.environ) or Path.cwd()
    return {
        handle: (
            f"{parent.name} ({_relative_to_here(parent)})",
            move.relative_path(project, parent),
        )
        for handle, parent in visible.parent_holders(Path.cwd(), os.environ).items()
    }


def _relative_to_here(folder: Path) -> str:
    """The path of a project folder from the working directory: the messages print no home path."""
    return Path(files.relpath(folder, Path.cwd())).as_posix()


def _child_holders() -> dict[str, str]:
    """Where the child project whose memories hold each handle is, as `name (path from here)`; read only for a handle
    no scope holds."""
    return {
        handle: f"{child.name} ({_relative_to_here(child.path)})"
        for handle, child in visible.child_holders(Path.cwd(), os.environ).items()
    }


def _parent_message(
    name: str, owner: str, to: str, in_global: bool = False, relation: str = "parent"
) -> str:
    """The refusal for a handle that sits in a parent or child project (`owner`: its name and path from here): where
    to run the command, or the exact `mem move` that brings it here when run from there (`to`: its `--to`);
    `in_global` adds the way to reach the global record."""
    text = (
        f"mem: m:{name} belongs to the {relation} project {owner}: "
        f"run the command there, or from there move it here: mem move m:{name} --to {to}"
    )
    return text + "; to change the global record, pass --global" if in_global else text


# the commands whose own --global picks the global record of a handle that exists in both scopes
_GLOBAL_FLAG_COMMANDS = frozenset({
    "confirm",
    "observe",
    "refute",
    "forget",
    "supersede",
    "merge",
    "distinct",
    "restore",
    "memory",
})


def _parent_refused(
    loaded: dict[str, dict[str, records.Memory]],
    is_global: bool,
    handles: Sequence[str],
    global_hint: bool = False,
) -> bool:
    """True, after a message on stderr, when a write names a handle that sits in a parent folder: a child never
    changes a parent. The project's own handle wins over the parent's; the global one needs --global
    (`global_hint`: the command takes it, so the message says so)."""
    holders: dict[str, tuple[str, str]] | None = None
    for handle in handles:
        name = handle.removeprefix("m:")
        if name in loaded["project" if not is_global else "global"]:
            continue
        if holders is None:
            holders = _parent_holders()
        held = holders.get(name)
        if held is not None:
            print(
                _parent_message(name, *held, in_global=global_hint and name in loaded["global"]),
                file=sys.stderr,
            )
            return True
        if name not in loaded["global"] and (owner := _child_holders().get(name)):
            print(_parent_message(name, owner, move.PARENT, relation="child"), file=sys.stderr)
            return True
    return False


def _memory_missing(
    loaded: dict[str, dict[str, records.Memory]], order: Sequence[str], handles: Sequence[str]
) -> str | None:
    """The first handle that no scope in `order` holds."""
    for handle in handles:
        if not any(handle.removeprefix("m:") in loaded[scope] for scope in order):
            return handle
    return None


def _memory_pick(
    loaded: dict[str, dict[str, records.Memory]], order: Sequence[str], handles: Sequence[str]
) -> list[records.Memory] | None:
    """The memories of the first scope in `order` that holds all `handles`; None after a message on stderr."""
    missing = _memory_missing(loaded, order, handles)
    if missing is not None:
        print(f"mem: no memory named {missing}", file=sys.stderr)
        return None
    names = [h.removeprefix("m:") for h in handles]
    scope = next((s for s in order if all(name in loaded[s] for name in names)), None)
    if scope is None:
        print(
            f"mem: {' and '.join('m:' + n for n in names)} are in different scopes: both must be in the same one.",
            file=sys.stderr,
        )
        return None
    return [loaded[scope][name] for name in names]


def _memory_refused(found: Sequence[records.Memory], store: Path | None) -> bool:
    """Whether a memory cannot be changed (an unreadable record, or a read-only store), after a message on stderr."""
    for m in found:
        if m.error is not None:
            print(f"mem: {common.shown_path(m.path)}: {m.error}", file=sys.stderr)
            return True
        if common._read_only_store(store, m.path.resolve()):
            print(
                common._READ_ONLY_PROJECT if m.scope == "project" else common._READ_ONLY_MEMORIES,
                file=sys.stderr,
            )
            return True
    return False


def _memory_of(args: argparse.Namespace, handles: Sequence[str]) -> list[records.Memory] | None:
    """The named memories, all in one scope: the project's unless --global; None after a message on stderr.

    A handle found in both scopes means the project one, as for any lookup; with several handles the scope is
    one that holds all of them, and handles that exist only in different scopes are refused."""
    loaded = _memory_scopes(args)
    order = ("global",) if args.is_global else ("project", "global")
    if _parent_refused(
        loaded, args.is_global, handles, getattr(args, "command", None) in _GLOBAL_FLAG_COMMANDS
    ):
        return None
    found = _memory_pick(loaded, order, handles)
    if found is None or _memory_refused(found, common._optional_store(args)):
        return None
    if getattr(args, "command", None) != "restore" and _moved_refused(found):
        return None
    return found


def _moved_refused(found: Sequence[records.Memory]) -> bool:
    """True, after a message on stderr, when a record is the dead source of a `mem move`: a write there would change
    a record nobody reads, so the message names the live one."""
    for m in found:
        if m.moved_to is not None:
            print(
                f"mem: m:{m.handle} moved to {move.moved_project(m.moved_to)}: run it there",
                file=sys.stderr,
            )
            return True
    return False


def _with_note(body: str, heading: str, text: str) -> str:
    """The body with a heading line and the text under it added at the end."""
    head = body.rstrip("\n")
    return (
        f"{head}\n\n{heading}\n{text.strip()}\n" if head.strip() else f"{heading}\n{text.strip()}\n"
    )


def _reason_allowed(memory: records.Memory, because: str | None, approved: bool) -> int:
    """0 when the reason may be written: it goes through the secret patterns; one written into a global memory also
    through the term list, failing closed. Else the exit code, after a message."""
    if not because:
        return 0
    if common._refuse_secret([because]):
        return 4
    if memory.scope != "global":
        return 0
    return common._check_terms([because], memory.kind, approved)


def _act(
    args: argparse.Namespace,
    handles: Sequence[str],
    apply: Callable[[list[records.Memory], datetime.date], list[str]],
    name: str,
    because: str | None = None,
) -> int:
    found = _memory_of(args, handles)
    if found is None:
        return 2
    refused = _reason_allowed(found[0], because, getattr(args, "owner_approved", False))
    if refused:
        return refused
    try:
        lines = apply(found, datetime.date.today())
    except (OSError, ValueError, yaml.YAMLError) as exc:
        print(f"mem: {exc}", file=sys.stderr)
        return 2
    if found[0].scope == "project":
        register_project(records.project_root(Path.cwd(), os.environ))
    print("\n".join(lines))
    common.log_usage(
        common._optional_store(args), {"cmd": name, "scope": found[0].scope, **_approval(args)}
    )
    return 0


def _text_change(
    found: list[records.Memory],
    key: str,
    heading: str,
    because: str | None,
    today: datetime.date,
    **extra,
) -> records.Memory:
    m = found[0]
    records.log_before(m, {"refuted": "refute", "forgotten": "forget"}[key])
    changes = {"status": key, key: today, **extra}
    if because and because.strip():
        changes["body"] = _with_note(m.body, f"{heading} {today.isoformat()}:", because)
    return records.update(m, today, **changes)


def _writable_store(args: argparse.Namespace, command: str) -> Path | None:
    root = args.root
    if not isinstance(root, Path) or not root.is_dir():
        print(
            common.no_store_message(os.environ) if root is None else common.NO_STORE,
            file=sys.stderr,
        )
        return None
    if not records.store_is_writable(root):
        print(
            f"mem: {command} writes to the store, which is read-only: it has no mem-store.yaml "
            '(create a store with "mem init").',
            file=sys.stderr,
        )
        return None
    return root
