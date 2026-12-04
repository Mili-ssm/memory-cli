"""The hook log: one JSON line per hook run in the data folder, outside the store."""

from __future__ import annotations

import contextlib
import datetime
import json
import os
from typing import TYPE_CHECKING, Any

from memory_cli.core import config

if TYPE_CHECKING:
    from collections.abc import Mapping


def _append(entry: dict[str, Any], env: Mapping[str, str]) -> None:
    folder = config.data_dir(env)
    if folder is None:
        return
    log_path = folder / "hooks" / "log.jsonl"
    log_path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(log_path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o644)
    try:
        os.write(fd, (json.dumps(entry) + "\n").encode("ascii"))
    finally:
        os.close(fd)


def append(entry: dict[str, Any], env: Mapping[str, str]) -> None:
    """Append `entry` with a UTC time to the log in the data folder `env` locates; never raises. Holds no text and no path."""
    entry = {"t": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"), **entry}
    with contextlib.suppress(OSError, ValueError, TypeError):
        _append(entry, env)
