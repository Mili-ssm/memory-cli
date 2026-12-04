"""The YAML frontmatter block of a note, memory or synthesis: one grammar for every reader and writer.

A block opens with a `---` line on the first line (after an optional BOM) and closes with the first later
`---` line, trailing spaces allowed. LF and CRLF endings are accepted, and so is a closing fence with no
newline after it. `split` keeps what `join` needs to rebuild the text byte for byte: the BOM, the line ending
of the opening fence and the closing fence as written. Imports only the standard library.
"""

import re
from dataclasses import dataclass

_BLOCK = r"\A(?P<bom>﻿?)---(?P<eol>\r?\n)(?P<inner>(?:[^\n]*\n)*?)(?P<close>---[ \t]*{end})"
_CLOSED = re.compile(_BLOCK.format(end=r"(?:\r?\n|\Z)"))
# Reading a prefix of a file: a closing `---` is enough, the rest of the line may be cut off.
_OPEN_END = re.compile(_BLOCK.format(end=""))


@dataclass(frozen=True)
class Parts:
    bom: str  # "" or "﻿"
    eol: str  # the line ending of the opening fence: "\n" or "\r\n"
    inner: str  # the lines between the fences as stored, each with its line ending; "" for an empty block
    close: str  # the closing fence line as stored, with trailing spaces and line ending
    body: str  # everything after the closing fence line, as stored

    @property
    def head(self) -> str:
        """The block's text with LF endings and no final newline (`a: 1` for a block holding one line)."""
        return self.inner.replace("\r\n", "\n").removesuffix("\n")

    @property
    def end(self) -> int:
        """Offset in the split text where the body starts."""
        return len(self.bom) + 3 + len(self.eol) + len(self.inner) + len(self.close)

    @property
    def body_line(self) -> int:
        """1-based line where the body starts."""
        return 3 + self.inner.count("\n")


def split(text: str, *, open_end: bool = False) -> Parts | None:
    """The frontmatter block at the start of `text`, or None when there is none.

    `open_end` takes a closing `---` without checking what follows it, for a text cut off at a size limit.
    """
    m = (_OPEN_END if open_end else _CLOSED).match(text)
    if m is None:
        return None
    return Parts(m["bom"], m["eol"], m["inner"], m["close"], text[m.end() :])


def join(head: str, body: str, like: Parts | None = None) -> str:
    """A text of `head` (with or without its final newline) then `body`.

    With `like`, the text keeps that block's BOM, line endings and closing fence, so editing one field of a CRLF
    file leaves its other bytes alone. Without it the block is plain LF.
    """
    bom, eol, close = (like.bom, like.eol, like.close) if like else ("", "\n", "---\n")
    if body and not close.endswith("\n"):
        close += eol
    lines = head.removesuffix("\n")
    inner = lines.replace("\n", eol) + eol if lines else ""
    return f"{bom}---{eol}{inner}{close}{body}"
