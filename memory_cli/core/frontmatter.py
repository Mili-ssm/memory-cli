"""The YAML frontmatter block of a note, memory or synthesis: one grammar for every reader and writer.

A block opens with a `---` line on the first line (after an optional BOM) and closes with the first later
`---` line, trailing spaces allowed. LF and CRLF endings are accepted, and so is a closing fence with no
newline after it. `split` keeps what `join` needs to rebuild the text byte for byte: the BOM, the line ending
of the opening fence and the closing fence as written. Imports only the standard library.
"""

import re
from collections.abc import Sequence
from dataclasses import dataclass

# A text cut off at a size limit closes the same way: its closing `---` line ends where the text ends.
_BLOCK = re.compile(
    r"\A(?P<bom>﻿?)---(?P<eol>\r?\n)(?P<inner>(?:[^\n]*\n)*?)(?P<close>---[ \t]*(?:\r?\n|\Z))"
)


@dataclass(frozen=True)
class Parts:
    bom: str  # "" or "﻿"
    eol: str  # the line ending of the opening fence: "\n" or "\r\n"
    inner: str  # the lines between the fences as stored, each with its line ending; "" for an empty block
    close: str  # the closing fence line as stored, with trailing spaces and line ending
    body: str  # everything after the closing fence line, as stored

    @property
    def head(self) -> str:
        """The block's text with LF endings, each line ending kept (`a: 1` then a newline for a one-line block)."""
        return self.inner.replace("\r\n", "\n")

    @property
    def lines(self) -> list[str]:
        """The block's lines without line endings (blank lines included); `[]` for an empty block."""
        return self.head.split("\n")[:-1]

    @property
    def end(self) -> int:
        """Offset in the split text where the body starts."""
        return len(self.bom) + 3 + len(self.eol) + len(self.inner) + len(self.close)

    @property
    def body_line(self) -> int:
        """1-based line where the body starts."""
        return 3 + self.inner.count("\n")


def split(text: str) -> Parts | None:
    """The frontmatter block at the start of `text`, or None when there is none."""
    m = _BLOCK.match(text)
    if m is None:
        return None
    return Parts(m["bom"], m["eol"], m["inner"], m["close"], text[m.end() :])


def join(head: str | Sequence[str], body: str, like: Parts | None = None) -> str:
    """A text of the block `head` then `body`.

    `head` is the block's text (one final newline optional: a second one is a blank line) or its lines.
    With `like`, the text keeps that block's BOM, line endings and closing fence, so editing one field of a CRLF
    file leaves its other bytes alone; an unchanged head gives the stored block back. Without it the block is
    plain LF.
    """
    lines = head.split("\n") if isinstance(head, str) else list(head)
    if isinstance(head, str) and not lines[-1]:
        lines.pop()
    bom, eol, close = (like.bom, like.eol, like.close) if like else ("", "\n", "---\n")
    inner = like.inner if like and lines == like.lines else "".join(f"{ln}{eol}" for ln in lines)
    if body and not close.endswith("\n"):
        close += eol
    return f"{bom}---{eol}{inner}{close}{body}"
