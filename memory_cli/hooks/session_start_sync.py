"""SessionStart `session-start-sync`: the port of the plugin's `session-start-sync.sh`.

Silent, always exit 0. Starts `mem history commit --hook --detached --point start` detached (it commits what the store
holds and, for a store listed for sync, fetches, merges and pushes), with its standard input closed. Nothing starts
with `MEM_SANDBOX=1` or without a configured store. The store variables reach the child through `os.environ`, as the
bash exported them.

The bash wrapped the command in `timeout 30`. Here the command bounds its sync itself (`store_history.sync.SYNC_BUDGET`,
25 s counted from the start of the commit point, set in `commands.common._push_after`), so it is started directly."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from memory_cli.hooks import codex_options, detached, store_env

if TYPE_CHECKING:
    from memory_cli.hooks.input import HookInput

SANDBOX = "MEM_SANDBOX"
COMMAND = ("history", "commit", "--hook", "--detached", "--point", "start")


def handle(hook: HookInput) -> int:
    if os.environ.get(SANDBOX) == "1":
        return 0
    if hook.host == "codex":
        os.environ["MEM_HOST"] = "codex"
        os.environ.update(codex_options.codex_options(os.environ))
    os.environ.update(store_env.store_env(os.environ))
    if not os.environ.get("MEM_STORE"):
        return 0
    detached.start(None, COMMAND)
    return 0
