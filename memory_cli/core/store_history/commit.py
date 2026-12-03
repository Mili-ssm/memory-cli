"""The history commit of a store: staging, files held back, the commit lock, `init`, `log` and the trim of the curation logs."""

from __future__ import annotations

import datetime
import fcntl
import fnmatch
import json
import logging
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import TYPE_CHECKING, TypedDict, Unpack

from memory_cli.core import config, safe_io
from memory_cli.core.store_history import git_run, merge_apply
from memory_cli.core.store_history.git_run import GitError

if TYPE_CHECKING:
    from collections.abc import Callable

logger = logging.getLogger(__name__)

# Same values as mem.py (_LOCAL_DIRS, MAX_FILE_BYTES); mem.py cannot be imported from here (it imports this module, and `engine/run.py` runs it)
# and a test keeps both copies equal.
LOCAL_DIRS = frozenset({
    "__pycache__",
    ".venv",
    "target",
    "node_modules",
    ".pytest_cache",
    ".sources",
    ".playwright-mcp",
})
MAX_FILE_BYTES = 5 * 1024 * 1024
SETTLE_FILES = (".settle-log", ".settle-state.json", ".settle-lock")
IGNORED_FILES = (
    "research/*/data/",
    ".*.tmp",
    ".merge_file_*",  # git's temporary files of a merge driver
    ".curation-log",
    *SETTLE_FILES,
)  # logs: git holds every earlier state already; settle state is per machine


LOCK_WAIT = 10
STALE_LOCK_SECONDS = 600  # mem's own git calls time out at 10 s: a lock this old is left over
LOCK_NAME = "mem-commit.lock"


def _oversized(store: Path) -> list[str]:
    """Files over MAX_FILE_BYTES outside the ignored folders; they are never staged."""
    found = []
    for dirpath, dirnames, filenames in os.walk(store):
        in_research = Path(dirpath).parent == store / "research"
        dirnames[:] = [
            d
            for d in dirnames
            if d != ".git" and d not in LOCAL_DIRS and not (in_research and d == "data")
        ]
        for name in filenames:
            if name == ".curation-log" or fnmatch.fnmatch(name, ".*.tmp"):
                continue  # ignored already; git add fails when an exclude pathspec names an ignored file
            path = Path(dirpath) / name
            try:
                if path.lstat().st_size > MAX_FILE_BYTES:
                    found.append(path.relative_to(store).as_posix())
            except OSError:
                continue
    return found


_IN_PROGRESS_MARKERS = (
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
)
IN_PROGRESS_TEXT = (
    "a merge or rebase is in progress: finish or abort it, then run mem history commit"
)


def integration_marker(store: Path) -> bool:
    """Whether git left a stopped merge, rebase, cherry-pick or revert marker in the store (file checks only)."""
    git_dir = Path(store) / ".git"
    return any((git_dir / name).exists() for name in _IN_PROGRESS_MARKERS)


def integration_in_progress(store: Path) -> bool:
    """Whether a merge, rebase, cherry-pick or revert is stopped in the store, or the index holds unmerged paths.

    Raises GitError when the index cannot be listed, so a caller never goes on blind."""
    if integration_marker(store):
        return True
    return bool(
        git_run._git(Path(store), "ls-files", "-u").strip()
    )  # a GitError propagates: never commit blind


def _lock(store: Path, wait: float | None = None):
    fd = os.open(store / ".git" / LOCK_NAME, os.O_RDWR | os.O_CREAT, 0o644)
    deadline = time.monotonic() + (LOCK_WAIT if wait is None else wait)  # read at call time
    while True:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return fd
        except BlockingIOError:
            if time.monotonic() >= deadline:
                os.close(fd)
                raise GitError("the commit lock stayed busy for 10 s") from None
            time.sleep(0.05)


def _drop_stale_index_lock(store: Path) -> None:
    lock = store / ".git" / "index.lock"
    try:
        if time.time() - lock.stat().st_mtime > STALE_LOCK_SECONDS:
            lock.unlink()
    except OSError:
        pass


HELD_NAME = "mem-held-back"


def held_back(store: Path) -> list[str]:
    """The paths the last commit held back because they fail `mem check`; empty when none or no repository."""
    try:
        text = (Path(store) / ".git" / HELD_NAME).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return []
    return [ln for ln in text.split("\n") if ln]


FAILED_NAME = "mem-commit-failed"


def commit_failure(store: Path) -> str | None:
    """The reason the last hook-mode commit failed; None when it did not, or no repository."""
    try:
        text = (Path(store) / ".git" / FAILED_NAME).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return None
    return " ".join(text.split())[:REASON_CAP] or "unknown"


REASON_CAP = 200


def _scrubbed(reason: str) -> str:
    """`reason` on one line, capped, with every path-like or `user@host` token replaced: it reaches the session start text."""
    tokens = ("(redacted)" if "/" in t or "@" in t else t for t in reason.split())
    return " ".join(tokens)[:REASON_CAP]


def record_commit_result(store: Path, failure: str | None) -> None:
    """Keep the reason of a failed commit for the session start; a successful commit drops it. Never raises."""
    path = Path(store) / ".git" / FAILED_NAME
    try:
        if failure is None:
            path.unlink(missing_ok=True)
        else:
            safe_io.replace_file(path, _scrubbed(failure).encode("utf-8"))
    except OSError:
        logger.debug("recording the commit result failed", exc_info=True)


def _replace_held(path: Path, held: list[str]) -> None:
    if not held:
        path.unlink(missing_ok=True)
        return
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=HELD_NAME + ".")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write("".join(f"{p}\n" for p in held))
        os.replace(tmp, path)
    except OSError:
        Path(tmp).unlink(missing_ok=True)
        raise


def _write_held(store: Path, held: list[str]) -> None:
    """Replace the list in one step: a reader sees the old list or the new one, never half of one."""
    try:
        _replace_held(store / ".git" / HELD_NAME, held)
    except OSError as exc:
        raise GitError(f"held-back list: {exc}") from exc


def _staged_paths(store: Path) -> list[str]:
    out = git_run._git(store, "diff", "--cached", "--name-only", "-z", "--diff-filter=d")
    return [p for p in out.split("\0") if p]


def _rename_sources(store: Path, held: list[str]) -> list[str]:
    """The old paths of the staged renames whose new path is held: resetting only the new side would commit the deletion.

    Only renames git detects by similarity are paired; a rename whose text changed almost entirely stages as an
    unrelated deletion and addition, so the deletion is committed (the old text stays in earlier commits)."""
    fields = git_run._git(store, "diff", "--cached", "-M", "--name-status", "-z").split("\0")
    sources, i = [], 0
    while i < len(fields) and fields[i]:
        status = fields[i]
        width = 3 if status[0] in "RC" else 2
        if status[0] == "R" and fields[i + 2] in held:
            sources.append(fields[i + 1])
        i += width
    return sources


def _hold_back(
    store: Path, validate: Callable[[list[str]], list[str]], warn: Callable[[str], None]
) -> list[str]:
    """Unstage the changed files that fail `validate` (returned) and, silently, any that a writer changed while it ran."""
    paths = _staged_paths(store)
    if not paths:
        return []
    try:
        bad = list(validate(paths))
    except (
        Exception
    ) as exc:  # a broken validator must not stop history: commit everything and say so
        logger.debug("validator raised", exc_info=True)
        warn(f"check failed, nothing held back: {exc}")
        return []
    # writers do not take the commit lock: a file that differs from the index now changed after it was staged
    changed = git_run._git(store, "diff", "--name-only", "-z", "--", *paths).split("\0")
    held = sorted(set(bad) | {p for p in changed if p})
    if held:
        git_run._git(store, "reset", "-q", "--", *held, *_rename_sources(store, held))
    return sorted(set(bad))


def _stage(
    store: Path,
    validate: Callable[[list[str]], list[str]] | None,
    warn: Callable[[str], None],
    on_held: Callable[[list[str]], None],
) -> None:
    git_run._git(
        store, "add", "-A", "--", ".", *(f":(exclude,literal){rel}" for rel in _oversized(store))
    )
    if validate is None:
        return
    held = _hold_back(store, validate, warn)
    on_held(held)
    try:  # only after the gate ran, so a reader never sees a list this run has not decided yet
        _write_held(store, held)
    except GitError as exc:  # the list is a convenience: the commit must not be lost for it
        warn(str(exc))


def _commit_staged(store: Path, message: str | Callable[[int], str]) -> str | None:
    staged = subprocess.run(
        ["git", "-C", str(store), *git_run._GIT_FLAGS, "diff", "--cached", "--quiet"],
        capture_output=True,
        text=True,
        check=False,
        timeout=git_run.TIMEOUT,
        env=git_run._env(),
    )
    if staged.returncode == 0:
        return None
    if staged.returncode != 1:
        raise GitError("git diff failed: " + (staged.stderr.strip() or f"exit {staged.returncode}"))
    if callable(message):
        message = message(len(git_run._git(store, "diff", "--cached", "--name-only").splitlines()))
    git_run._git_commit(store, message)
    return git_run._git(store, "rev-parse", "--short", "HEAD").strip()


def _commit(
    store: Path,
    message: str | Callable[[int], str],
    validate: Callable[[list[str]], list[str]] | None = None,
    warn: Callable[[str], None] = lambda reason: None,
    on_held: Callable[[list[str]], None] = lambda held: None,
) -> str | None:
    try:
        fd = _lock(store)
    except (OSError, GitError) as exc:
        raise (exc if isinstance(exc, GitError) else GitError(f"lock: {exc}")) from None
    try:
        if integration_in_progress(store):
            raise GitError(IN_PROGRESS_TEXT)
        _drop_stale_index_lock(
            store
        )  # before the recovery: it needs the index as much as the staging does
        merge_apply.finish_interrupted_merge(store)
        _stage(store, validate, warn, on_held)
        return _commit_staged(store, message)
    except (OSError, subprocess.SubprocessError) as exc:
        raise GitError(str(exc)) from exc
    finally:
        os.close(fd)  # closing releases the flock


def _print_reason(reason: str) -> None:
    print(f"mem: history: {reason}", file=sys.stderr)


class _CommitOptions(TypedDict, total=False):
    report: Callable[[str], None]
    warn: Callable[[str], None]
    validate: Callable[[list[str]], list[str]] | None
    on_held: Callable[[list[str]], None]


def commit_if_changed(
    store: Path, message: str | Callable[[int], str], **options: Unpack[_CommitOptions]
) -> str | None:
    """Stage everything and commit (keyword options: `report`, `warn`, `validate`, `on_held`); the short commit id, or None when nothing changed or git failed (reported).

    `message` may be a function of the number of files the commit holds. `validate` gets the changed paths (deletions
    excluded) and returns those to hold back: they stay in the working tree, listed by `held_back`. When it raises,
    everything is committed and `warn` says so (it is not a git failure). `on_held` gets the paths this run held back
    for failing `validate` (not those a writer changed meanwhile), once the gate has run."""
    try:
        return _commit(
            Path(store),
            message,
            options.get("validate"),
            options.get("warn", _print_reason),
            options.get("on_held", lambda held: None),
        )
    except GitError as exc:
        options.get("report", _print_reason)(str(exc))
        return None


def _ignore_lines(store: Path, lines: list[str]) -> None:
    ignore = store / ".gitignore"
    have = ignore.read_text(encoding="utf-8").splitlines() if ignore.exists() else []
    missing = [ln for ln in lines if ln not in have]
    if missing or not ignore.exists():
        prefix = "\n" if have and not ignore.read_text(encoding="utf-8").endswith("\n") else ""
        safe_io.append_text(ignore, prefix + "".join(ln + "\n" for ln in missing))


def ensure_ignored(store: Path) -> None:
    """Add the settle files to the .gitignore of a store that is a repository already (`init` writes them for new ones)."""
    if git_run.is_repo(store):
        _ignore_lines(Path(store), [*SETTLE_FILES, ".merge_file_*"])


def init(store: Path) -> str | None:
    """Make the store a repository: local identity, .gitignore, a first commit of everything present."""
    store = Path(store)
    git_run._git(store, "init", "-q")
    git_run._git(store, "config", "user.name", "mem")
    git_run._git(store, "config", "user.email", "mem@localhost")
    _ignore_lines(store, [f"{name}/" for name in sorted(LOCAL_DIRS)] + list(IGNORED_FILES))
    return _commit(store, "mem history init")


def log(store: Path, count: int) -> list[str]:
    """The last `count` commits, one line each: `<id> <date> <message>`."""
    out = git_run._git(
        Path(store), "log", f"-n{max(count, 1)}", "--date=short", "--format=%h %ad %s"
    )
    return out.splitlines()


TRIM_DAYS = 30
_LOG_FOLDERS = (
    "",
    "syntheses",
    "memories",
)  # the store's own curation logs; a repository's .memory/ is never one of them. Each
# folder under projects/ is trimmed as well: its log is per machine and git-ignored like these


def _entry_time(line: str) -> datetime.datetime | None:
    try:
        if not line.strip():
            return None
        entry = json.loads(line)
        return datetime.datetime.strptime(entry["t"], "%Y-%m-%dT%H:%M:%SZ").replace(
            tzinfo=datetime.UTC
        )
    except (ValueError, TypeError, KeyError):
        return None  # unreadable or undated lines stay


def _blank_old(lines: list[str], cutoff: datetime.datetime) -> int:
    changed = 0
    for number, line in enumerate(lines):
        when = _entry_time(line)
        if when is not None and when < cutoff:
            lines[number] = ""
            changed += 1
    return changed


def trim_logs(store: Path, now: datetime.datetime | None = None) -> int:
    """Blank the `.curation-log` entries older than TRIM_DAYS; the number of entries removed.

    A removed entry becomes an empty line, not a missing one: a restore marker of an older version names its entry by line
    number (newer markers name a key of the line's text, which a trim never changes).
    Call it only for a store whose git history is intact."""
    now = now or datetime.datetime.now(datetime.UTC)
    cutoff = now - datetime.timedelta(days=TRIM_DAYS)
    removed = 0
    projects = sorted(p for p in (Path(store) / config.PROJECTS_DIR).glob("*") if p.is_dir())
    folders = [*(Path(store) / name for name in _LOG_FOLDERS), *projects]
    for folder in folders:
        path = folder / ".curation-log"
        try:
            lines = path.read_text(encoding="utf-8").split("\n")
        except (OSError, UnicodeDecodeError):
            continue
        changed = _blank_old(lines, cutoff)
        if not changed:
            continue
        try:
            safe_io.replace_file(path, "\n".join(lines).encode("utf-8"))
        except OSError:
            continue
        removed += changed
    return removed


def trim_logs_locked(store: Path) -> int:
    """`trim_logs` under the commit lock; 0 when the lock stays busy (the next pass trims)."""
    try:
        fd = _lock(Path(store))
    except (OSError, GitError):
        return 0
    try:
        return trim_logs(store)
    finally:
        os.close(fd)
