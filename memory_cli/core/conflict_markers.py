"""Spotting the lines a failed merge leaves in a file."""

from __future__ import annotations

import re

_OPENING = re.compile(r"^<<<<<<< ", re.MULTILINE)
_CLOSING = re.compile(r"^>>>>>>> ", re.MULTILINE)


def has_markers(text: str) -> bool:
    """A line starting with `<<<<<<< ` and a later line starting with `>>>>>>> `.

    A fenced block that shows the markers counts too: reword the note."""
    opening = _OPENING.search(text)
    return opening is not None and _CLOSING.search(text, opening.end()) is not None
