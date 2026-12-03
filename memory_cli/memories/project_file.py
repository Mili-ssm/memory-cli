"""`mem-project.yaml`, the settings file of one project: its name and the bounded read of a file that comes from a cloned repository."""

from __future__ import annotations

from typing import TYPE_CHECKING

from memory_cli.core import safe_io

if TYPE_CHECKING:
    from pathlib import Path

PROJECT_FILE = "mem-project.yaml"
MAX_BYTES = (
    4 * 1024
)  # a project file comes from a cloned repository: a larger one is not parsed (YAML merge keys
# make parsing time grow fast with size)


def read_small_file(path: Path) -> tuple[str | None, str | None]:
    """(text, problem); a missing file is neither. A file from a cloned repository is read only when it is a
    regular file, not a symlink, of at most `MAX_BYTES`."""
    try:
        return safe_io.read_bounded(path, MAX_BYTES).decode("utf-8"), None
    except FileNotFoundError:
        return None, None
    except safe_io.UnsafePathError:
        return None, f"{path}: not a regular file, not read"
    except safe_io.FileTooLargeError:
        return None, f"{path}: larger than {MAX_BYTES // 1024} KiB, not read"
    except (OSError, UnicodeDecodeError) as error:
        return None, f"{path}: unreadable ({type(error).__name__})"
