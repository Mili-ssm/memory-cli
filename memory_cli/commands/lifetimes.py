"""`mem lifetimes`: the lifetimes in force for the current project's memories and for global memories, the file each
value comes from, and the problems found in the settings files."""

from __future__ import annotations

import os
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.commands import common
from memory_cli.memories import lifetimes as settings
from memory_cli.memories import records

if TYPE_CHECKING:
    import argparse


def _table(title: str, found: settings.Lifetimes) -> list[str]:
    lines = [title]
    for key in settings.KEYS:
        days = found.of(key)
        lines.append(f"{key}\t{'none' if days is None else days}\t{found.sources[key]}")
    return lines


def cmd_lifetimes(args: argparse.Namespace) -> int:
    store = common._optional_store(args)
    try:
        project = records.project_root(Path.cwd(), os.environ)
    except OSError:
        project = None
    scopes: list[tuple[str, Path | None]] = [("project", project)] if project is not None else []
    scopes.append(("global", None))
    out: list[str] = []
    problems: list[str] = []
    for scope, root in scopes:
        folder = records.memory_folder(root, os.environ) if root else None
        found = settings.load(os.environ, store, folder, scope)
        out += _table(f"{scope} memories" + (f" ({root})" if root else ""), found)
        problems += [p for p in found.problems if p not in problems]
    if problems:
        out += ["problems", *problems]
    print("\n".join(out))
    return 0


def add_parser(sub: argparse._SubParsersAction[argparse.ArgumentParser]) -> None:
    parser = sub.add_parser(
        "lifetimes",
        help="the lifetimes in force (days until a memory of each kind ends), where each value comes from, and the problems in the settings files",
    )
    parser.set_defaults(func=cmd_lifetimes)
