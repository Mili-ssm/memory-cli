"""The hook handlers by event name. A handler takes a `HookInput`, prints to stdout and returns its exit code."""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable

    from memory_cli.hooks.input import HookInput

type Handler = Callable[[HookInput], int]

HANDLERS: dict[str, Handler] = {}


def events() -> list[str]:
    """The events `mem hook` handles, sorted: the plugin launcher runs its bash hook for any other."""
    return sorted(HANDLERS)
