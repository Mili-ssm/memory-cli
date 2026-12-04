"""SubagentStart `subagent-start`: the port of the plugin's `subagent-start.sh`.

A fixed text for every subagent but the plugin's own, which carry their own instructions. Takes input that is not
JSON (`registry.RAW_INPUT`): the bash hook answered it too, with the subagent's name searched in the raw text."""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core.platform import executables

if TYPE_CHECKING:
    from collections.abc import Mapping

    from memory_cli.hooks.input import HookInput

OWN_AGENTS = (
    "memory-researcher",
    "memory-recorder",
    "memory-curator",
    "memory-synthesizer",
    "memory-status-checker",
)
_OWN = "|".join(OWN_AGENTS)
_OWN_TYPE = re.compile(rf"(memory:)?({_OWN})")
_ANY_OWN = re.compile(_OWN)
_AGENT_TYPE = re.compile(r'"agent_type"\s*:\s*"([^"]*)"')
# The bash heredoc, written as a template: `json.dumps` would not keep its spacing and escapes. `{cmd}` is `mem`, or the plugin launcher path on Codex when `mem` is not a command.
_TEXT = (
    "memory: a store holds past decisions, constraints and pitfalls the files miss. With a shell, search on an "
    'unexplained error or code, or a choice your brief leaves open: {cmd} search \\"<topic in English>\\", then '
    "{cmd} show <handle>. Skip what your brief states. [memory: ...] lines are experience, not fact. Never run "
    '{cmd} remember. After any required format, add \\"worth remembering: <what>\\" only for a pitfall, '
    "constraint or decision a later session needs."
)
_JSON = '{{"hookSpecificOutput": {{"hookEventName": "SubagentStart", "additionalContext": "{text}"}}}}\n'


def _agent_type(hook: HookInput) -> str | None:
    """The `agent_type` field: from the parsed JSON, else (non-JSON input, other shapes) the first such field in the text."""
    if hook.payload is not None and isinstance(value := hook.payload.get("agent_type"), str):
        return value
    match = _AGENT_TYPE.search(hook.raw)
    return match.group(1) if match else None


def _is_own(hook: HookInput) -> bool:
    """A prompt that merely mentions a memory-* name must not silence the hook: only an input without the
    `agent_type` field falls back to the name anywhere in it."""
    agent_type = _agent_type(hook)
    if agent_type is None:
        return _ANY_OWN.search(hook.raw) is not None
    return _OWN_TYPE.fullmatch(agent_type) is not None


def _mem_on_path(env: Mapping[str, str]) -> bool:
    return any(
        executables.find_in(folder, "mem")
        for folder in env.get("PATH", "").split(os.pathsep)
        if folder
    )


def _command(hook: HookInput) -> str | None:
    """`mem`, or on Codex without `mem` as a command the plugin launcher; None when that needs a plugin folder
    that is unknown."""
    if hook.host != "codex" or _mem_on_path(os.environ):
        return "mem"
    if hook.plugin_root is None:
        return None
    return str(Path(os.path.realpath(hook.plugin_root)) / "bin" / "mem")


def handle(hook: HookInput) -> int:
    if _is_own(hook):
        return 0
    command = _command(hook)
    if command is None:
        return 0
    escaped = command.replace("\\", "\\\\").replace('"', '\\"')
    sys.stdout.write(_JSON.format(text=_TEXT.format(cmd=escaped)))
    return 0
