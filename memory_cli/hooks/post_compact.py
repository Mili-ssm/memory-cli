"""PostCompact `post-compact`: the port of the plugin's `post-compact.sh`, which ran `mem compact-log --hook`.

Runs the compact-log check in-process. (The bash hook exported the store variables first, but compact-log never
read them: the data folder rule never looks at the store variables.) Input that is not JSON is silent (`registry.RAW_INPUT`:
the dispatcher would otherwise print its error on stderr, which the bash hook discarded).

The bash hook ran `timeout 4`. In-process work cannot be killed, so the check runs on a daemon thread and the hook
stops waiting `TIME_LIMIT` seconds after the hook started (`HookInput.started`, so the stdin wait counts, as it
did under `timeout 4`): it prints nothing then (never a partial line) and the process exits, which
ends the thread."""

from __future__ import annotations

import os
import sys
import threading
import time
from typing import TYPE_CHECKING

from memory_cli.session import compact_log

if TYPE_CHECKING:
    from memory_cli.hooks.input import HookInput

TIME_LIMIT = 4.0  # seconds


def _check(hook: HookInput, started: float, result: list[str]) -> None:
    try:
        result.append(
            compact_log.check(hook.payload or {}, os.environ, hook.project, started, log=True)
        )
    except Exception:  # ruff: ignore[blind-except] - the hook never fails; nothing is printed
        return


def handle(hook: HookInput) -> int:
    result: list[str] = []
    worker = threading.Thread(
        target=_check, args=(hook, time.monotonic(), result), daemon=True, name="post-compact"
    )
    worker.start()
    worker.join(max(0.0, TIME_LIMIT - (time.monotonic() - hook.started)))
    if not worker.is_alive() and result and result[0]:
        sys.stdout.write(result[0] + "\n")
    return 0
