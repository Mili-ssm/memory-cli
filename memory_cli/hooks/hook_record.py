"""The `.hook` record beside a config file the session-start hook writes: the port of `handle` in `session-env.sh`.

`<config folder>/<name>.hook` holds what the hook wrote into `<name>`. A file whose content differs from the record
(or that has no record) was written by hand and is never overwritten or removed. Failures are swallowed: a hook
must not disturb the session."""

from __future__ import annotations

import contextlib
from typing import TYPE_CHECKING

from memory_cli.core import config, safe_io

if TYPE_CHECKING:
    from collections.abc import Mapping
    from pathlib import Path

_LIMIT = 1 << 20  # a config file larger than this is not ours


def _read(path: Path) -> bytes | None:
    try:
        return safe_io.read_bounded(path, _LIMIT, follow_symlinks=True)
    except OSError:
        return None


def _remove(path: Path) -> None:
    with contextlib.suppress(OSError):
        path.unlink()


def sync_option_file(env: Mapping[str, str], name: str, value: str) -> None:
    """Make the config file `name` follow the plugin option `value` ("" when the option is cleared).

    Cleared: the file goes only when it equals the record; the record always goes. Set: the file and the record are
    written (`value` and a newline) only when the file is missing or equals the record."""
    base = config.config_dir(env)
    if base is None:
        return
    file, record = base / name, base / f"{name}.hook"
    current, recorded = _read(file), _read(record)
    ours = current is not None and current == recorded
    if not value:
        if ours:
            _remove(file)
        _remove(record)
        return
    if current is None or ours:
        data = f"{value}\n".encode()
        with contextlib.suppress(OSError):
            base.mkdir(parents=True, exist_ok=True)
            safe_io.replace_file(file, data)
            safe_io.replace_file(record, data)
