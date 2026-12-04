"""The detached start the hooks share: a background `mem` or `mem-capture` run the hook never waits on.

Imports of the heavy modules are lazy (the hook's fast start, A2): a hook that never starts anything pays nothing."""

from __future__ import annotations

import contextlib
import os
import subprocess
import threading
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Mapping, Sequence


def start(
    script: str | None,
    args: Sequence[str],
    stdin_text: str | None = None,
    env: Mapping[str, str] | None = None,
) -> None:
    """Start `script` (`mem-capture`, or None for `mem`) with `args` detached, its output discarded; nothing waits on
    it and a failure to start it is ignored.

    `stdin_text` None closes the child's standard input (the bash `</dev/null`); a text is fed on a daemon thread, so
    a child that does not read it never holds the hook. `env` (default: the process environment) reaches the child."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    command = [*resources.mem_command(script), *args]
    try:
        child = processes.popen_detached(
            command,
            stdin=subprocess.DEVNULL if stdin_text is None else subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=resources.child_env(os.environ if env is None else env),
        )
        if stdin_text is not None:
            threading.Thread(
                target=_feed, args=(child, stdin_text), daemon=True, name="detached-input"
            ).start()
    except Exception:  # ruff: ignore[blind-except] - a start that fails in any way never costs the hook its text
        return


def _feed(child: subprocess.Popen[bytes], text: str) -> None:
    """Write `text` to the child's standard input and close it."""
    if child.stdin is None:
        return
    try:
        child.stdin.write(text.encode("utf-8", errors="surrogateescape"))
    except OSError:
        pass  # the child exited or closed its input: nothing to hand over
    finally:
        with contextlib.suppress(OSError):
            child.stdin.close()
