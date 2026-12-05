"""The hook handlers by event name. A handler takes a `HookInput`, prints to stdout and returns its exit code."""

from __future__ import annotations

from typing import TYPE_CHECKING

from memory_cli.hooks import (
    offload_policy,
    post_compact,
    pre_compact,
    session_end,
    session_env,
    session_index,
    session_start_sync,
    subagent_start,
)

if TYPE_CHECKING:
    from collections.abc import Callable

    from memory_cli.hooks.input import HookInput

type Handler = Callable[[HookInput], int]

HANDLERS: dict[str, Handler] = {
    "offload-policy": offload_policy.handle,
    "post-compact": post_compact.handle,
    "pre-compact": pre_compact.handle,
    "session-end": session_end.handle,
    "session-env": session_env.handle,
    "session-index": session_index.handle,
    "session-start-sync": session_start_sync.handle,
    "subagent-start": subagent_start.handle,
}
# Events whose handler also takes stdin that is not JSON (`payload` is None, `raw` holds the text): the plugin's bash
# hook for the event answers such input (offload-policy never reads it; post-compact is silent; session-index treats it as `{}`; pre-compact, session-end, session-env and session-start-sync never parsed it), so the dispatcher
# must not reject it first.
RAW_INPUT = {
    "offload-policy",
    "post-compact",
    "pre-compact",
    "session-end",
    "session-env",
    "session-index",
    "session-start-sync",
    "subagent-start",
}

# Events whose bash hook never read stdin: the dispatcher does not wait on it (a host that leaves it open would cost
# up to the stdin deadline out of the hook's time-out); `raw` is empty and `payload` None.
NO_INPUT = {"offload-policy", "session-env", "session-start-sync"}


def skips_stdin(event: str, args: tuple[str, ...]) -> bool:
    """True when the dispatcher must not read stdin: the event never used it (`NO_INPUT`), or it is the
    `session-end --tail` process the hook starts detached with its input closed."""
    return event in NO_INPUT or (event == "session-end" and args[:1] == (session_end.TAIL,))


def events() -> list[str]:
    """The events `mem hook` handles, sorted: the plugin launcher runs its bash hook for any other."""
    return sorted(HANDLERS)
