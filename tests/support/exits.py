"""The exit code of a refused option, however the implementation under test ends."""

from __future__ import annotations

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable


def exit_code(call: Callable[[], int]) -> int | str | None:
    """What `call` returns, or the code of its `SystemExit`: argparse ends the process on a bad value, the binary
    answers with a message and the same code."""
    try:
        return call()
    except SystemExit as stop:
        return stop.code
