"""Argument helpers shared by the parsers of the memory commands."""

from __future__ import annotations

import argparse
from typing import TYPE_CHECKING, Any

from memory_cli.notes import due as due_queries

if TYPE_CHECKING:
    import datetime

OWNER_APPROVED = "the owner agreed to a write that mentions a soft term: never add it on your own"

USER_READ = (
    "with --short: the owner read this text, so it skips the code check and carries no mark; "
    "without it the short form is checked against the claim and marked as written by a model"
)


def date_arg(value: str) -> datetime.date:
    if (date := due_queries._iso_date(value)) is None:
        raise argparse.ArgumentTypeError("use a real date as YYYY-MM-DD")
    return date


def memory_command(
    sub: Any, name: str, help_text: str, *handles: str, because: bool = False
) -> argparse.ArgumentParser:
    cmd = sub.add_parser(name, help=help_text)
    for h in handles:
        cmd.add_argument(h, metavar="m:HANDLE")
    if because:
        cmd.add_argument(
            "--because", metavar="TEXT", help="the reason, appended to the memory's body"
        )
        cmd.add_argument("--owner-approved", action="store_true", help=OWNER_APPROVED)
    cmd.add_argument(
        "--global",
        dest="is_global",
        action="store_true",
        help="act on the global memory when the handle exists in both scopes",
    )
    return cmd
