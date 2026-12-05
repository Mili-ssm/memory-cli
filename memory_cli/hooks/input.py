"""What a hook handler receives: host, stdin text and JSON, project folder."""

from __future__ import annotations

import dataclasses
import json
import os
import sys
import threading
import time
from pathlib import Path
from typing import TYPE_CHECKING, Any

from memory_cli.session.cwd import cwd_of

if TYPE_CHECKING:
    from collections.abc import Mapping

STDIN_DEADLINE = 2.0  # seconds; a host that leaves stdin open must not hang the session
_CHUNK = 65536


@dataclasses.dataclass(frozen=True)
class HookInput:
    host: str
    payload: dict[str, Any] | None  # the stdin JSON object, None when absent or not an object
    raw: str
    project: Path
    plugin_root: Path | None = (
        None  # the plugin folder (`MEM_PLUGIN_ROOT`, `CLAUDE_PLUGIN_ROOT`, `PLUGIN_ROOT`); None when unset
    )
    started: float = dataclasses.field(
        default_factory=time.monotonic
    )  # monotonic time the hook began, before the stdin wait: a handler's time limit counts from here
    args: tuple[
        str, ...
    ] = ()  # the positional arguments after the event (`session-index status`), `--host` left out

    def remaining(self, limit: float) -> float:
        """Seconds left of `limit`, counted from `started`; 0 when it has passed. The one time base of the handlers'
        time limits: the stdin wait counts, as it did under the bash `timeout`."""
        return max(0.0, limit - (time.monotonic() - self.started))


def _drain(fd: int, chunks: list[bytes]) -> None:
    try:
        while data := os.read(fd, _CHUNK):
            chunks.append(data)
    except Exception:  # ruff: ignore[blind-except] - unreadable input is no input; the hook goes on
        return


def read_stdin(fd: int | None = None, deadline: float = STDIN_DEADLINE) -> str:
    """Text on `fd` (standard input) until EOF or `deadline` seconds; what arrived by then.

    The thread reads the descriptor, not `sys.stdin`: a daemon thread blocked in a buffered `sys.stdin` read makes
    the interpreter abort at exit when it cannot take that buffer's lock."""
    if fd is None:
        try:
            fd = sys.stdin.fileno()
        except (AttributeError, OSError, ValueError):
            return ""
    chunks: list[bytes] = []
    reader = threading.Thread(target=_drain, args=(fd, chunks), daemon=True)
    reader.start()
    reader.join(deadline)
    return b"".join(list(chunks)).decode("utf-8-sig", errors="replace")


def parse_payload(raw: str) -> dict[str, Any] | None:
    """The JSON object in `raw`; None when it is empty, not JSON or not an object. A blank `raw` is not an error."""
    if not raw.strip():
        return None
    value = json.loads(raw)
    return value if isinstance(value, dict) else None


def project_folder(payload: dict[str, Any] | None) -> Path:
    """The payload's `cwd` when it is an existing folder, else the current folder; the process never changes folder."""
    return cwd_of(payload or {})


PLUGIN_ROOT_VARIABLES = ("MEM_PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "PLUGIN_ROOT")


def plugin_root(env: Mapping[str, str]) -> Path | None:
    """The plugin folder from the first non-empty variable of `PLUGIN_ROOT_VARIABLES` (the launcher, Claude, Codex)."""
    for name in PLUGIN_ROOT_VARIABLES:
        if value := env.get(name):
            return Path(value)
    return None
