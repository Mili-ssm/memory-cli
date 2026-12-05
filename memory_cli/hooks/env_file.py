"""The session's `CLAUDE_ENV_FILE`: lines `export NAME=VALUE`, VALUE quoted as bash `printf %q` does.

Claude Code sources the file in its Bash tool (Git Bash on Windows), so the quoting is bash's, whatever the platform.
Differences from `printf %q`: a value with a non-ASCII character is always written in the `$'...'` form with octal
bytes (bash leaves it bare in a UTF-8 locale; the form works in any locale)."""

from __future__ import annotations

import contextlib
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping

ENV_FILE = "CLAUDE_ENV_FILE"
_SAFE = frozenset(b"%+-./0123456789:=@ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz~#")
_ESCAPES = {7: "\\a", 8: "\\b", 27: "\\E", 12: "\\f", 10: "\\n", 13: "\\r", 9: "\\t", 11: "\\v"}
_PRINTABLE = range(0x20, 0x7F)


def bash_quote(value: str) -> str:
    """`value` as `printf %q` prints it: backslash-escaped, `''` when empty, `$'...'` for control or non-ASCII."""
    data = value.encode("utf-8", errors="surrogateescape")
    if not data:
        return "''"
    if any(byte not in _PRINTABLE for byte in data):
        return "$'" + "".join(_ansi(byte) for byte in data) + "'"
    out: list[str] = []
    for index, byte in enumerate(data):
        char = chr(byte)
        # `~` opens a tilde expansion at the start or after `=` or `:`; `#` starts a comment only at the start
        tilde = char == "~" and (index == 0 or data[index - 1] in b"=:")
        hash_ = char == "#" and index == 0
        out.append(char if byte in _SAFE and not tilde and not hash_ else "\\" + char)
    return "".join(out)


def _ansi(byte: int) -> str:
    if byte in _ESCAPES:
        return _ESCAPES[byte]
    if byte in {0x27, 0x5C}:
        return "\\" + chr(byte)
    return chr(byte) if byte in _PRINTABLE else f"\\{byte:03o}"


def export(env: Mapping[str, str], name: str, value: str) -> None:
    """Append `export NAME=VALUE` to the session's env file; nothing without one, and a file that cannot be written
    is not an error (the hook never disturbs the session)."""
    path = env.get(ENV_FILE)
    if not path:
        return
    line = f"export {name}={bash_quote(value)}\n".encode("ascii")
    with contextlib.suppress(OSError), open(path, "ab") as file:
        file.write(line)
