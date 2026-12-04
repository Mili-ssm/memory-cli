"""The `claude` binary that runs this session: the port of the plugin's `find-claude.sh`."""

from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import TYPE_CHECKING

from memory_cli.core.platform import executables

if TYPE_CHECKING:
    from collections.abc import Mapping

ENV_VARIABLE = "CLAUDE_CODE_EXECPATH"
NAMES = ("claude", "claude.exe")


def _claude_parent() -> str:
    """The executable of the parent process (Linux only) when it is `claude`, else ""."""
    if sys.platform != "linux":
        return ""
    try:
        parent = os.readlink(f"/proc/{os.getppid()}/exe")
    except OSError:
        return ""
    return parent if Path(parent).name in NAMES else ""


def find_claude(env: Mapping[str, str] | None = None) -> str:
    """`CLAUDE_CODE_EXECPATH`, else (Linux) the parent process's executable when it is `claude`, else the `claude`
    command on the path; "" when there is none. Call it from the hook's own process: it reads the parent's."""
    env = os.environ if env is None else env
    if found := env.get(ENV_VARIABLE) or _claude_parent():
        return found
    for folder in filter(None, env.get("PATH", "").split(os.pathsep)):
        if path := executables.find_in(folder, "claude"):
            return str(path)
    return ""
