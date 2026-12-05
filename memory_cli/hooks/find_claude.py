"""The `claude` binary that runs this session: the port of the plugin's `find-claude.sh`."""

from __future__ import annotations

import os
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core.platform import executables, processes

if TYPE_CHECKING:
    from collections.abc import Mapping

ENV_VARIABLE = "CLAUDE_CODE_EXECPATH"
NAMES = ("claude", "claude.exe")


def _claude_parent() -> str:
    """The executable of the parent process when it is `claude`, else ""."""
    parent = processes.parent_executable()
    return parent if parent and Path(parent).name in NAMES else ""


def find_claude(env: Mapping[str, str] | None = None) -> str:
    """`CLAUDE_CODE_EXECPATH`, else the parent process's executable when it is `claude`, else the `claude`
    command on the path; "" when there is none. Call it from the hook's own process: it reads the parent's."""
    env = os.environ if env is None else env
    if found := env.get(ENV_VARIABLE) or _claude_parent():
        return found
    return executables.resolve("claude", env.get("PATH", ""), allow_script=True) or ""
