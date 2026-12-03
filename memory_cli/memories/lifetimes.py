"""Memory lifetimes: the built-in table and the settings files (store, user, project) that override it, per key.

Pure except `load`, which reads the settings files. A bad entry or file never raises: it is skipped, the next layer
decides, and a problem string names the file and the key."""

from __future__ import annotations

import datetime
import stat
from dataclasses import dataclass
from typing import TYPE_CHECKING

from memory_cli.core import config
from memory_cli.core.yaml_load import safe_load
from memory_cli.memories.model import KINDS, STORE_MARKER, UNCONFIRMED_DAYS

if TYPE_CHECKING:
    from collections.abc import Mapping, Sequence
    from pathlib import Path

LAPSED_DAYS = 60  # an unconfirmed transcript memory stays readable to capture and corroboration this long after its date
FORGET_AFTER_DAYS = 60
KEYS: tuple[str, ...] = (*KINDS, "unconfirmed", "lapsed", "forget_after")
BUILTIN: Mapping[str, int | None] = {
    **dict.fromkeys(KINDS),
    "finding": 90,
    "state": 30,
    "unconfirmed": UNCONFIRMED_DAYS,
    "lapsed": LAPSED_DAYS,
    "forget_after": FORGET_AFTER_DAYS,
}
BUILTIN_SOURCE = "built-in"
USER_FILE = "settings.yaml"
PROJECT_FILE = "mem-project.yaml"
MAX_DAYS = 36500
MAX_BYTES = (
    4 * 1024
)  # a project file comes from a cloned repository: a larger one is not parsed (YAML merge keys
# make parsing time grow fast with size)
_NEEDS_NUMBER = ("unconfirmed", "lapsed")


@dataclass(frozen=True)
class Lifetimes:
    days: Mapping[str, int | None]
    sources: Mapping[str, str]
    problems: tuple[str, ...] = ()

    @classmethod
    def builtin(cls) -> Lifetimes:
        return cls(dict(BUILTIN), dict.fromkeys(KEYS, BUILTIN_SOURCE), ())

    def of(self, key: str) -> int | None:
        return self.days[key]

    def end(self, key: str, today: datetime.date) -> datetime.date | None:
        days = self.days[key]
        return None if days is None else today + datetime.timedelta(days=days)


def _entry(key: object, value: object) -> tuple[bool, int | None, str]:
    """(valid, days, why not)."""
    if key not in KEYS:
        return False, None, "unknown key"
    if value == "none" and isinstance(value, str):
        if key in _NEEDS_NUMBER:
            return False, None, "needs a number of days"
        return True, None, ""
    if isinstance(value, bool) or not isinstance(value, int) or not 1 <= value <= MAX_DAYS:
        return False, None, f"must be a whole number of days from 1 to {MAX_DAYS}, or none"
    return True, value, ""


def _table(text: str, name: str) -> tuple[dict | None, str | None]:
    """(the `lifetimes:` mapping, or None; a problem, or None)."""
    try:
        doc = safe_load(text)
    except Exception as error:  # ruff: ignore[blind-except] - any parser failure is one problem, never a crash
        return None, f"{name}: not valid YAML ({type(error).__name__})"
    if doc is None:
        return None, None
    if not isinstance(doc, dict):
        return None, f"{name}: the document must be a mapping"
    table = doc.get("lifetimes")
    if table is not None and not isinstance(table, dict):
        return None, f"{name}: `lifetimes` must be a mapping"
    return table, None


def parse(text: str, name: str) -> tuple[dict[str, int | None], list[str]]:
    """The valid entries of the `lifetimes:` mapping in `text`, and a problem for each thing skipped."""
    table, problem = _table(text, name)
    days: dict[str, int | None] = {}
    problems = [problem] if problem else []
    for key, value in (table or {}).items():
        valid, number, why = _entry(key, value)
        if valid:
            days[key] = number
        else:
            problems.append(f"{name}: lifetimes.{key}: {why}")
    return days, problems


def merged(layers: Sequence[tuple[str, str | None]]) -> Lifetimes:
    """Each key from the highest layer that has a valid value for it (layers: `(name, text or None)`, highest first)."""
    days = dict(BUILTIN)
    sources = dict.fromkeys(KEYS, BUILTIN_SOURCE)
    problems: list[str] = []
    for name, text in reversed(layers):
        if text is None:
            continue
        found, bad = parse(text, name)
        days.update(found)
        sources.update(dict.fromkeys(found, name))
        problems += bad
    forget, lapsed = days["forget_after"], days["lapsed"]
    if forget is not None and lapsed is not None and forget < lapsed:
        problems.append(
            f"{sources['forget_after']}: forget_after ({forget}) is below lapsed ({lapsed}): "
            "capture and corroboration still read memories that search treats as forgotten"
        )
    return Lifetimes(days, sources, tuple(problems))


def settings_paths(
    env: Mapping[str, str], store: Path | None, folder: Path | None, scope: str
) -> list[tuple[str, Path]]:
    """Settings files, highest precedence first: project (only for project memories), user, store. `folder` is
    the project's memory folder, linked or local (`records.memory_folder`): a repository's own `.memory/` is not
    read for a linked project."""
    paths: list[tuple[str, Path]] = []
    if scope == "project" and folder is not None:
        paths.append(("project", folder / PROJECT_FILE))
    base = config.config_dir(env)
    if base is not None:
        paths.append(("user", base / USER_FILE))
    if store is not None:
        paths.append(("store", store / STORE_MARKER))
    return paths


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


def load(env: Mapping[str, str], store: Path | None, folder: Path | None, scope: str) -> Lifetimes:
    """The effective lifetimes; each file is read once, an unreadable or oversized one is a problem."""
    layers: list[tuple[str, str | None]] = []
    problems: list[str] = []
    for _, path in settings_paths(env, store, folder, scope):
        text, problem = read_small_file(path)
        if problem:
            problems.append(problem)
        layers.append((str(path), text))
    result = merged(layers)
    return Lifetimes(result.days, result.sources, (*problems, *result.problems))


def load_background(env: Mapping[str, str], folder: Path | None, scope: str) -> Lifetimes:
    """`load` for a background run, which has no `--root`: the store is the one `MEM_STORE` or the config names."""
    store = config.resolve_store(None, env)
    return load(env, store if store is not None and store.is_dir() else None, folder, scope)
