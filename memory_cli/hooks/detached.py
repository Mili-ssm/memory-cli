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
    try:
        child = spawn(
            script,
            args,
            os.environ if env is None else env,
            stdin=subprocess.DEVNULL if stdin_text is None else subprocess.PIPE,
        )
        if stdin_text is not None:
            threading.Thread(
                target=_feed, args=(child, stdin_text), daemon=True, name="detached-input"
            ).start()
    except Exception:  # ruff: ignore[blind-except] - a start that fails in any way never costs the hook its text
        return


def run_bounded(
    args: Sequence[str],
    limit: float,
    env: Mapping[str, str],
    script: str | None = None,
) -> None:
    """Run `mem args` (or the console script `script`) with its streams closed for at most `limit` seconds, then kill
    its whole tree (the bash `timeout`). A start that fails is ignored."""
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    try:
        child = spawn(script, args, env)
    except Exception:  # ruff: ignore[blind-except] - a start that fails in any way never disturbs the session
        return
    try:
        child.wait(timeout=limit)
    except subprocess.TimeoutExpired:
        processes.kill_tree(child)
        with contextlib.suppress(subprocess.TimeoutExpired):
            child.wait(timeout=1)


def spawn(
    script: str | None,
    args: Sequence[str],
    env: Mapping[str, str],
    stdin: int = subprocess.DEVNULL,
) -> subprocess.Popen[bytes]:
    """Start `mem args` (or the console script `script`) detached with its output discarded and return the child;
    raises when it cannot start."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    return processes.popen_detached(
        [*resources.mem_command(script), *args],
        stdin=stdin,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=resources.child_env(env),
    )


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
