"""`mem-project.yaml`, the settings file of one project: its name and the bounded read of a file that comes from a cloned repository."""

from __future__ import annotations

import stat
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from pathlib import Path

PROJECT_FILE = "mem-project.yaml"
MAX_BYTES = (
    4 * 1024
)  # a project file comes from a cloned repository: a larger one is not parsed (YAML merge keys
# make parsing time grow fast with size)


def _refusal(path: Path) -> tuple[bool, str | None]:
    """(missing, problem) before a file is opened: only a regular file, not a symlink, may be read."""
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return True, None
    except OSError as error:
        return False, f"{path}: unreadable ({type(error).__name__})"
    # a symlink, a directory, a FIFO or a device would block, exhaust memory or leave the repository
    return False, None if stat.S_ISREG(mode) else f"{path}: not a regular file, not read"


def read_small_file(path: Path) -> tuple[str | None, str | None]:
    """(text, problem); a missing file is neither. A file from a cloned repository is read only when it is a
    regular file, not a symlink, of at most `MAX_BYTES`."""
    missing, problem = _refusal(path)
    if missing or problem:
        return None, problem
    try:
        with path.open("rb") as handle:
            raw = handle.read(MAX_BYTES + 1)
        if len(raw) > MAX_BYTES:
            return None, f"{path}: larger than {MAX_BYTES // 1024} KiB, not read"
        return raw.decode("utf-8"), None
    except FileNotFoundError:
        return None, None
    except (OSError, UnicodeDecodeError) as error:
        return None, f"{path}: unreadable ({type(error).__name__})"
