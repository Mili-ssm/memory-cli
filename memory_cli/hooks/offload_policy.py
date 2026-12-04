"""SessionStart `offload-policy`: the port of the plugin's `offload-policy.sh`.

Prints the plugin's offload table (`<plugin>/user-config/offload-policy.md`) as plain standard output, which the host
adds to the context. Silent, and always exit 0, when the option is off, inside an eval, the owner's file already holds
the table, or the policy file is missing. Codex: opt-in, and the table is adapted to the roles Codex installs."""

from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.hooks import codex_options

if TYPE_CHECKING:
    from collections.abc import Mapping

    from memory_cli.hooks.input import HookInput

HEADING = "### Offload policy: memory plugin (main conversation only)"
OPTION = codex_options.variable("offload_table")
POLICY_FILE = ("user-config", "offload-policy.md")
# The `sed` expressions of the bash hook, in order: the first one on every match, the others on the first match of a line.
_ROLE_PREFIX = ("memory:memory-", "memory-")
_BACKGROUND_QUESTION = (
    ", in the background (when the owner asked, wait for its card before answering); ask it follow-up questions with `SendMessage`",
    " (when the owner asked, wait for its card before answering)",
)
_BACKGROUND_PLAIN = (", in the background, without asking first", ", without asking first")
CODEX_TAIL = (
    "\nUse a listed role when available. If it is unavailable, do that work inline with mem.\n"
)


def _read(path: Path) -> str | None:
    try:
        with path.open(encoding="utf-8", errors="surrogateescape", newline="\n") as handle:
            return handle.read()
    except OSError:
        return None


def _holds_heading(folder: str | None, name: str) -> bool:
    """`folder/name` has the table heading as an exact line (`grep -qxF`)."""
    text = _read(Path(folder, name)) if folder else None
    return text is not None and HEADING in text.split("\n")


def _config_folder(env: Mapping[str, str], variable: str, default: str) -> str | None:
    if env.get(variable):
        return env[variable]
    return str(Path(env["HOME"], default)) if env.get("HOME") else None


def _adapt(policy: str) -> str:
    """The `sed` rewrites of the bash hook: Codex roles have no `memory:` prefix and no background or `SendMessage`."""
    return "\n".join(_adapt_line(line) for line in policy.split("\n"))


def _adapt_line(line: str) -> str:
    adapted = line.replace(*_ROLE_PREFIX)
    for old, new in (_BACKGROUND_QUESTION, _BACKGROUND_PLAIN):
        adapted = adapted.replace(old, new, 1)
    return adapted


def _silent_on_codex(env: Mapping[str, str]) -> bool:
    """Codex: opt-in (the option is `true`), and the owner's AGENTS.md does not already hold the table."""
    return env.get(OPTION) != "true" or _holds_heading(
        _config_folder(env, "CODEX_HOME", ".codex"), "AGENTS.md"
    )


def _silent_on_claude(env: Mapping[str, str]) -> bool:
    """Claude: the option is `false`, an eval run without the `on` switch, or the owner's CLAUDE.md holds the table."""
    return (
        env.get(OPTION) == "false"
        or ("CLAUDE_CODE_EVAL_CONFINED" in env and env.get("EVAL_OFFLOAD_HOOK") != "on")
        or _holds_heading(_config_folder(env, "CLAUDE_CONFIG_DIR", ".claude"), "CLAUDE.md")
    )


def handle(hook: HookInput) -> int:
    codex = hook.host == "codex"
    env: Mapping[str, str] = (
        {**os.environ, **codex_options.codex_options(os.environ)} if codex else os.environ
    )
    policy = None if hook.plugin_root is None else _read(hook.plugin_root.joinpath(*POLICY_FILE))
    if policy is None or (_silent_on_codex(env) if codex else _silent_on_claude(env)):
        return 0
    sys.stdout.write(_adapt(policy) + CODEX_TAIL if codex else policy)
    return 0
