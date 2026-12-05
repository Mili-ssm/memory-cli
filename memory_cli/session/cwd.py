"""The project folder a hook payload names."""

from __future__ import annotations

from pathlib import Path
from typing import Any

from memory_cli.core.platform.files import is_remote_or_device_path


def cwd_of(payload: dict[str, Any]) -> Path:
    """The payload's `cwd` when it is an existing local folder, else the current folder (a UNC or device path is never touched)."""
    value = payload.get("cwd")
    if isinstance(value, str) and value and not is_remote_or_device_path(value):
        folder = Path(value)
        if folder.is_dir():
            return folder
    return Path.cwd()
