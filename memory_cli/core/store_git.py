"""A store that is a git repository: `mem` commits at the end of a curation pass, at session end and by hand
(plan 2026-11-17-memory-store-git); no other command runs git. A store its user listed in the `push` config file
also gets its commits pushed after a commit point (`push_if_ahead`, ADR 0048 of Agent-Skills).

A git failure never fails a command: `commit_if_changed` reports one line and returns None.
"""

from __future__ import annotations

import contextlib
import datetime
import fcntl
import fnmatch
import json
import logging
import os
import re
import shlex
import signal
import subprocess
import sys
import tempfile
import threading
import time
from contextvars import ContextVar
from pathlib import Path
from typing import TYPE_CHECKING, Any, NamedTuple, TypedDict, Unpack

from memory_cli.core import config, safe_io

if TYPE_CHECKING:
    from collections.abc import Callable, Generator, Mapping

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

TIMEOUT = 10
LOCK_WAIT = 10
STALE_LOCK_SECONDS = 600  # mem's own git calls time out at 10 s: a lock this old is left over
LOCK_NAME = "mem-commit.lock"
_GIT_FLAGS = [
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=",
]  # a user's signing or hooks cannot hang a commit


class GitError(Exception):
    pass


class GitTimeoutError(GitError):
    """A git call killed at its timeout: it may have written part of what it was doing."""


SYNC_BUDGET = 25  # seconds for a whole sync: the detached commit that runs it has 30
MIN_STEP = 2  # a step is not started with less time left than this
_clock: Callable[[], float] = time.monotonic  # patchable, so tests need no sleep
_DEADLINE: ContextVar[float | None] = ContextVar("mem_sync_deadline", default=None)


def _time_left() -> float | None:
    deadline = _DEADLINE.get()
    return None if deadline is None else deadline - _clock()


def _step_timeout(own: float) -> float:
    """The smaller of `own` and the time left in a running sync; raises GitTimeoutError when under MIN_STEP is left."""
    left = _time_left()
    if left is None:
        return own
    if left < MIN_STEP:
        raise GitTimeoutError("the sync time budget is spent")
    return min(own, left)


def _env() -> dict[str, str]:
    """The environment without any GIT_* variable that could redirect the repository, index or work tree."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["LC_ALL"] = "C"  # git's text is matched in English, whatever the user's locale
    for keep in (
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
    ):  # the user's config choice, as the plan keeps it
        if keep in os.environ:
            env[keep] = os.environ[keep]
    return env


def _run(store: Path, args: tuple[str, ...], *, text: bool) -> subprocess.CompletedProcess[Any]:
    timeout = _step_timeout(TIMEOUT)
    try:
        done = subprocess.run(
            ["git", "-C", str(store), *_GIT_FLAGS, *args],
            capture_output=True,
            text=text,
            check=False,
            timeout=timeout,
            env=_env(),
        )
    except subprocess.TimeoutExpired as exc:
        raise GitTimeoutError(f"git {args[0]}: {exc}") from exc
    except (OSError, subprocess.SubprocessError) as exc:
        raise GitError(f"git {args[0]}: {exc}") from exc
    if done.returncode != 0:
        raw = done.stderr or done.stdout
        detail = (raw if text else raw.decode("utf-8", "replace")).strip().splitlines()
        raise GitError(f"git {args[0]} failed" + (f": {detail[-1]}" if detail else ""))
    return done


def _git(store: Path, *args: str) -> str:
    return _run(store, args, text=True).stdout


def _git_bytes(store: Path, *args: str) -> bytes:
    return _run(store, args, text=False).stdout


def is_repo(store: Path) -> bool:
    return (Path(store) / ".git").exists()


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


def integration_in_progress(store: Path) -> bool:
    """Whether a merge, rebase, cherry-pick or revert is stopped in the store, or the index holds unmerged paths.

    Raises GitError when the index cannot be listed, so a caller never goes on blind."""
    git_dir = Path(store) / ".git"
    if any((git_dir / name).exists() for name in _IN_PROGRESS_MARKERS):
        return True
    return bool(
        _git(Path(store), "ls-files", "-u").strip()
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
    out = _git(store, "diff", "--cached", "--name-only", "-z", "--diff-filter=d")
    return [p for p in out.split("\0") if p]


def _rename_sources(store: Path, held: list[str]) -> list[str]:
    """The old paths of the staged renames whose new path is held: resetting only the new side would commit the deletion.

    Only renames git detects by similarity are paired; a rename whose text changed almost entirely stages as an
    unrelated deletion and addition, so the deletion is committed (the old text stays in earlier commits)."""
    fields = _git(store, "diff", "--cached", "-M", "--name-status", "-z").split("\0")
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
    changed = _git(store, "diff", "--name-only", "-z", "--", *paths).split("\0")
    held = sorted(set(bad) | {p for p in changed if p})
    if held:
        _git(store, "reset", "-q", "--", *held, *_rename_sources(store, held))
    return sorted(set(bad))


def _stage(
    store: Path,
    validate: Callable[[list[str]], list[str]] | None,
    warn: Callable[[str], None],
    on_held: Callable[[list[str]], None],
) -> None:
    _git(store, "add", "-A", "--", ".", *(f":(exclude,literal){rel}" for rel in _oversized(store)))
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
        ["git", "-C", str(store), *_GIT_FLAGS, "diff", "--cached", "--quiet"],
        capture_output=True,
        text=True,
        check=False,
        timeout=TIMEOUT,
        env=_env(),
    )
    if staged.returncode == 0:
        return None
    if staged.returncode != 1:
        raise GitError("git diff failed: " + (staged.stderr.strip() or f"exit {staged.returncode}"))
    if callable(message):
        message = message(len(_git(store, "diff", "--cached", "--name-only").splitlines()))
    _git(store, "commit", "-q", "-m", message)
    return _git(store, "rev-parse", "--short", "HEAD").strip()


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
        finish_interrupted_merge(store)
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
    if is_repo(store):
        _ignore_lines(Path(store), [*SETTLE_FILES, ".merge_file_*"])


MERGE_DRIVER = "mem-memory"
MERGE_ATTRIBUTE = f"memories/*.md merge={MERGE_DRIVER}"


def merge_driver_line(interpreter: str) -> str:
    """The driver string git runs through a shell: the interpreter is quoted, and its `%` is written `%%` because
    git expands `%O`, `%A`, `%B` in the string first."""
    command = shlex.join([interpreter, "-I", "-m", "memory_cli.mem", "history", "merge-file"])
    return f"{command.replace('%', '%%')} %O %A %B"


def ensure_merge_driver(store: Path) -> None:
    """Register `mem history merge-file` as the git merge driver of the store's global memories.

    Both places are local to a clone (`.git/config`, `.git/info/attributes`), so every sync rewrites them. `-I` keeps
    the store folder, where git runs the driver, off the import path."""
    store = Path(store)
    _git(store, "config", f"merge.{MERGE_DRIVER}.name", "mem memory file merge")
    _git(store, "config", f"merge.{MERGE_DRIVER}.driver", merge_driver_line(sys.executable))
    attributes = store / ".git" / "info" / "attributes"
    have = attributes.read_text(encoding="utf-8").splitlines() if attributes.exists() else []
    if MERGE_ATTRIBUTE not in have:
        attributes.parent.mkdir(parents=True, exist_ok=True)
        safe_io.replace_file(
            attributes, "".join(ln + "\n" for ln in [*have, MERGE_ATTRIBUTE]).encode("utf-8")
        )


def init(store: Path) -> str | None:
    """Make the store a repository: local identity, .gitignore, a first commit of everything present."""
    store = Path(store)
    _git(store, "init", "-q")
    _git(store, "config", "user.name", "mem")
    _git(store, "config", "user.email", "mem@localhost")
    _ignore_lines(store, [f"{name}/" for name in sorted(LOCAL_DIRS)] + list(IGNORED_FILES))
    return _commit(store, "mem history init")


def log(store: Path, count: int) -> list[str]:
    """The last `count` commits, one line each: `<id> <date> <message>`."""
    out = _git(Path(store), "log", f"-n{max(count, 1)}", "--date=short", "--format=%h %ad %s")
    return out.splitlines()


TRIM_DAYS = 30
_LOG_FOLDERS = (
    "",
    "syntheses",
    "memories",
)  # the store's own curation logs; a project's .memory/ is never one of them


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

    A removed entry becomes an empty line, not a missing one: `mem restore` marks an undone entry by its line number.
    Call it only for a store whose git history is intact."""
    now = now or datetime.datetime.now(datetime.UTC)
    cutoff = now - datetime.timedelta(days=TRIM_DAYS)
    removed = 0
    for folder in _LOG_FOLDERS:
        path = Path(store) / folder / ".curation-log"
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


PUSH_FILE = "push"  # config file: one absolute store path per line
PUSH_TIMEOUT = 15
FETCH_TIMEOUT = 8
MERGE_TIMEOUT = 15
PUSH_LOCK_NAME = "mem-push.lock"
PENDING_NAME = "mem-push-pending"
MERGING_NAME = "mem-merging"  # `<old head> <new commit>` while a merge is applied
DIVERGED_NAME = "mem-diverged"  # the upstream cannot be merged: nothing was applied
PENDING_SECONDS = (
    60  # the session start line waits this long, so a push still running does not show it
)
PUSHED = "pushed"
# Words for a failed push: git's own text can hold a URL or a credential, so it never leaves this module.
_FAILURE_PHRASES = (
    (
        "rejected",
        ("[rejected]", "non-fast-forward", "fetch first"),
    ),  # not `[remote rejected]`: a hook said no
    (
        "auth",
        (
            "authentication failed",
            "permission denied",
            "could not read username",
            "could not read password",
            "terminal prompts disabled",
            "host key verification failed",
            "error: 403",
            "returned error: 40",
        ),
    ),
    (
        "network",
        (
            "could not resolve host",
            "connection refused",
            "connection timed out",
            "connection reset",
            "connection closed",
            "network is unreachable",
            "no route to host",
            "unable to access",
            "could not read from remote repository",
        ),
    ),
)


class _Target(NamedTuple):
    remote: str
    ref: str


class _Merge(NamedTuple):
    old: str  # HEAD when the merge was computed
    new: str  # the commit HEAD moves to


def push_listed(store: Path, env: Mapping[str, str] | None = None) -> bool:
    """Whether a line of the `push` config file, stripped, equals the store's resolved path.

    The line is never resolved, so a relative, blank or `~` line cannot match, nor can a symlink that was
    re-pointed; the file is per user, so a copy of the store elsewhere does not match either. Never in a sandbox."""
    env = os.environ if env is None else env
    if env.get(safe_io.SANDBOX) == "1":
        return False
    here = str(Path(store).resolve())
    return any(line.strip() == here for line in config.config_lines(env, PUSH_FILE))


def _pending_path(store: Path) -> Path:
    return Path(store) / ".git" / PENDING_NAME


def _mark_pending(store: Path) -> None:
    """Create the marker when it is absent: an older one keeps its time, so a push that keeps failing ages it."""
    with contextlib.suppress(OSError):
        path = _pending_path(store)
        if not path.exists():
            path.touch()


def _clear_pending(store: Path) -> None:
    with contextlib.suppress(OSError):
        _pending_path(store).unlink(missing_ok=True)


def push_pending(
    store: Path, now: float | None = None, env: Mapping[str, str] | None = None
) -> bool:
    """Whether a listed store has commits not pushed since an attempt over PENDING_SECONDS ago. File reads only."""
    try:
        age = (time.time() if now is None else now) - _pending_path(store).stat().st_mtime
    except OSError:
        return False
    return age > PENDING_SECONDS and push_listed(store, env)


def _plan(store: Path) -> tuple[_Target, int] | None:
    """The upstream's remote and branch, and how many commits the branch is ahead of it; None without a usable one.

    Reads the local tracking ref: there is no fetch. A detached HEAD, a missing upstream and an upstream in
    this repository (remote `.`) give None."""
    try:
        branch = _git(store, "symbolic-ref", "-q", "--short", "HEAD").strip()
        remote = _git(store, "config", "--get", f"branch.{branch}.remote").strip()
        ref = _git(store, "config", "--get", f"branch.{branch}.merge").strip()
        ahead = int(_git(store, "rev-list", "--count", "@{u}..HEAD").strip())
    except GitTimeoutError:
        raise
    except (GitError, ValueError):
        return None
    if not remote or remote == "." or not ref.startswith("refs/heads/"):
        return None
    return _Target(remote, ref), ahead


def _kill_group(proc: subprocess.Popen[str]) -> None:
    with contextlib.suppress(ProcessLookupError, PermissionError):
        os.killpg(proc.pid, signal.SIGKILL)


def _catchable_signals() -> list[signal.Signals]:
    if threading.current_thread() is not threading.main_thread():
        return []
    wanted = (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)
    return [signum for signum in wanted if signal.getsignal(signum) != signal.SIG_IGN]


@contextlib.contextmanager
def _group_dies_with_us(proc: subprocess.Popen[str]) -> Generator[None]:
    """SIGTERM, SIGINT and SIGHUP to `mem` kill the push's whole process group before they take effect (one that is
    ignored stays ignored); any exit but SIGKILL leaves none running. Handlers can only be set from the main thread."""
    previous: dict[int, object] = {}

    def handler(signum: int, frame: object) -> None:
        _kill_group(proc)  # no reaping here: this runs inside the main thread's own wait
        signal.signal(signum, previous[signum])  # pyright: ignore[reportArgumentType]
        os.kill(os.getpid(), signum)

    for signum in _catchable_signals():
        previous[signum] = signal.signal(signum, handler) or signal.SIG_DFL
    try:
        yield
    finally:
        for signum, old in previous.items():
            signal.signal(signum, old)  # pyright: ignore[reportArgumentType]
        if proc.poll() is None:
            _kill_group(proc)
            with contextlib.suppress(subprocess.SubprocessError, OSError):
                proc.wait(timeout=PUSH_TIMEOUT)


def _failure_word(stderr: str) -> str:
    text = stderr.lower()
    for word, phrases in _FAILURE_PHRASES:
        if any(phrase in text for phrase in phrases):
            return word
    return "other"


def _push_env() -> dict[str, str]:
    """Never prompts, never sets the ssh command."""
    return {
        **_env(),
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_ASKPASS": "",
        "SSH_ASKPASS_REQUIRE": "never",
    }


class _Ran(NamedTuple):
    code: int
    out: str
    err: str


def _run_grouped(store: Path, args: list[str], timeout: float) -> _Ran | None:
    """One git call in its own process group, with no prompt and no standard input; None when it timed out (the
    group is killed). A git that cannot start gives code -1."""
    cmd = ["git", "-C", str(store), *_GIT_FLAGS, *args]
    timeout = _step_timeout(timeout)
    try:
        proc = subprocess.Popen(
            cmd,
            env=_push_env(),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            errors="replace",
            start_new_session=True,
        )
    except OSError:
        return _Ran(-1, "", "")
    with _group_dies_with_us(proc):
        try:
            out, err = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            _kill_group(proc)
            with contextlib.suppress(subprocess.SubprocessError, OSError):
                proc.communicate(timeout=PUSH_TIMEOUT)
            return None
    return _Ran(proc.returncode, out, err)


def _run_push(store: Path, target: _Target) -> str:
    """`PUSHED` or a failure word. Never forced, no fetch, no standard input, its own process group."""
    ran = _run_grouped(
        store,
        [
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            target.remote,
            f"HEAD:{target.ref}",
        ],
        PUSH_TIMEOUT,
    )
    if ran is None:
        return "timeout"
    return PUSHED if ran.code == 0 else _failure_word(ran.err)


def _run_fetch(store: Path, target: _Target) -> str | None:
    """None after a fetch of the upstream branch (it updates the remote-tracking ref), else a failure word."""
    ran = _run_grouped(
        store,
        ["fetch", "--no-tags", "--recurse-submodules=no", "--", target.remote, target.ref],
        FETCH_TIMEOUT,
    )
    if ran is None:
        return "timeout"
    return None if ran.code == 0 else _failure_word(ran.err)


def _under_push_lock(store: Path, run: Callable[[], str | None]) -> str | None:
    """`run` under the push lock; None (skipped) when another push or sync holds it."""
    try:
        fd = os.open(store / ".git" / PUSH_LOCK_NAME, os.O_RDWR | os.O_CREAT, 0o644)
    except OSError:
        return "other"
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return None
        except OSError:
            return "other"
        return run()
    finally:
        os.close(fd)


def _push_locked(store: Path, target: _Target) -> str | None:
    """`_run_push` under a push lock of its own; None (skipped) when another push holds it."""
    return _under_push_lock(store, lambda: _run_push(store, target))


def _clear_pending_if_level(store: Path) -> None:
    """A push that went through stays one when there is no time to check: the marker waits for the next commit point."""
    try:
        after = _plan(store)
    except GitTimeoutError:
        return
    if after is not None and not after[1]:  # another session may have committed during the push
        _clear_pending(store)


def _integration_unsafe(store: Path) -> bool:
    """`integration_in_progress`, true too when the index cannot be listed."""
    try:
        return integration_in_progress(store)
    except GitError:
        return True


def _push_step(store: Path, push: Callable[[Path, _Target], str | None]) -> str | None:
    """The push of `push_if_ahead`, with `push` running the git call (under the push lock or already holding it)."""
    plan = _plan(store)
    if plan is None:
        _mark_pending(store)
        return "no-upstream"
    target, ahead = plan
    if not ahead:
        _clear_pending(store)
        return None
    _mark_pending(store)
    result = push(store, target)
    if result == PUSHED:
        _clear_pending_if_level(store)
    return result


def push_if_ahead(store: Path, env: Mapping[str, str] | None = None) -> str | None:
    """Push the current branch to its upstream when the store is listed and the branch is ahead.

    None: nothing was done (not listed, not ahead, or another push was running); `PUSHED`; or one failure word
    (`rejected`, `timeout`, `auth`, `network`, `no-upstream`, `other`). Never raises, never changes the commit.
    Call it after the commit lock is released."""
    store = Path(store)
    if not is_repo(store) or not push_listed(store, env):
        return None
    if _integration_unsafe(store):
        return "other"
    try:
        return _push_step(store, _push_locked)
    except GitTimeoutError:  # `_plan` ran a git call that hung
        return "timeout"


def diverged(store: Path) -> bool:
    """Whether the last sync found an upstream it could not merge (file stat only)."""
    return (Path(store) / ".git" / DIVERGED_NAME).exists()


def _move_head(store: Path, merge: _Merge) -> None:
    """The end of step 2: HEAD to the new commit, then the marker goes."""
    _git(store, "update-ref", "HEAD", merge.new, merge.old)
    (store / ".git" / MERGING_NAME).unlink(missing_ok=True)


def _read_marker(marker: Path) -> _Merge | None:
    try:
        old, new = marker.read_text(encoding="utf-8").split()
    except FileNotFoundError:
        return None
    except (OSError, ValueError):  # unreadable: it cannot be finished
        marker.unlink(missing_ok=True)
        return None
    return _Merge(old, new)


INTERRUPTED_TEXT = "a store merge was interrupted: run mem history commit again"


class _Change(NamedTuple):
    path: str
    old: (
        str | None
    )  # blob ids in the trees of the old head and of the new commit; None: no such path
    new: str | None


def _readable(store: Path, rev: str) -> bool:
    try:
        _git(store, "cat-file", "-e", f"{rev}^{{commit}}")
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _changes(store: Path, merge: _Merge) -> list[_Change]:
    """The paths whose blob differs between the trees of the old head and of the new commit."""
    raw = _git(store, "diff-tree", "-r", "--no-renames", "-z", merge.old, merge.new)
    fields = raw.split("\0")
    changes: list[_Change] = []
    for meta, path in zip(fields[0::2], fields[1::2], strict=False):
        _, _, old, new, *_ = meta.split()
        changes.append(
            _Change(path, None if set(old) == {"0"} else old, None if set(new) == {"0"} else new)
        )
    return changes


def _work_blob(store: Path, path: str) -> str | None:
    """The blob id of the working-tree file; None when absent, `?` for anything that is not a regular file."""
    target = store / path
    if not os.path.lexists(target):
        return None
    if target.is_symlink() or not target.is_file():
        return "?"
    return _git(store, "hash-object", "--", path).strip()


def _remove_empty_parents(store: Path, target: Path) -> None:
    for folder in target.parents:
        if folder == store:
            return
        try:
            folder.rmdir()
        except OSError:
            return


def _undo_write(store: Path, change: _Change) -> None:
    """Put `change.path` back to the old head's blob when the merge wrote it; a file a writer changed stays."""
    work = _work_blob(store, change.path)
    if work != change.new or work == change.old:
        return
    target = store / change.path
    if change.old is None:
        target.unlink(missing_ok=True)
        _remove_empty_parents(store, target)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    safe_io.replace_file(target, _git_bytes(store, "cat-file", "blob", change.old))


def _index_holds(store: Path, rev: str) -> bool:
    """Whether the index is exactly the tree of `rev`: then it is left as it is, byte for byte."""
    try:
        _git(store, "diff-index", "--cached", "--quiet", rev)
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _roll_back(store: Path, merge: _Merge) -> None:
    """Undo what a `read-tree` that failed may have written, then the marker goes; the index is the old head's again.

    The index goes first: a stop at any later step leaves the index at the old head and some files at the new
    commit, the half-applied case this rolls back again. The reverse order leaves the files old under an index
    that holds the merge, which a commit would turn into a revert. A file the merge wrote (it equals the new blob and not the old one) goes back to the old blob; every other file is
    a writer's and stays. A timeout keeps the marker, so the next commit point repeats this."""
    if not _index_holds(store, merge.old):
        _git(store, "read-tree", merge.old)
    if _readable(store, merge.new):
        for change in _changes(store, merge):
            _undo_write(store, change)
    (store / ".git" / MERGING_NAME).unlink(missing_ok=True)


def _roll_back_or_report(store: Path, merge: _Merge) -> None:
    try:
        _roll_back(store, merge)
    except GitTimeoutError:
        raise
    except GitError:
        raise GitError(INTERRUPTED_TEXT) from None


def _tree_behind_index(store: Path, merge: _Merge) -> bool:
    """Whether the index holds the new commit while a path it changes still has the old content in the files.

    Going forward would then leave the index and HEAD at the merge over files at the old head: the next commit would
    revert it. Only a rollback cut after it undid the files leaves this state; it is rolled back again."""
    if not _index_holds(store, merge.new):
        return False
    return any(_work_blob(store, change.path) == change.old for change in _changes(store, merge))


def _read_tree_forward(store: Path, merge: _Merge) -> bool:
    """Whether `read-tree -m -u` applied the merge to the index and the files."""
    try:
        _git(store, "read-tree", "-m", "-u", merge.old, merge.new)
    except GitTimeoutError:
        raise
    except GitError:
        return False
    return True


def _finish_or_roll_back(store: Path, merge: _Merge) -> None:
    if _tree_behind_index(store, merge) or not _read_tree_forward(store, merge):
        _roll_back_or_report(store, merge)
        return
    try:
        _move_head(store, merge)
    except GitTimeoutError:
        raise
    except GitError:
        raise GitError(INTERRUPTED_TEXT) from None


def finish_interrupted_merge(store: Path) -> None:
    """Finish a merge cut between `read-tree` and `update-ref`, or roll it back; call it under the commit lock.

    A marker whose old head is still HEAD gets its `read-tree` and `update-ref` again; when `read-tree` fails (a writer
    changed a file the merge touches, an untracked file is in its way) the merge is rolled back and the commit goes on.
    Any other marker is dropped. Raises GitTimeoutError when a git call timed out (the marker stays) and GitError when
    it can neither finish nor roll back: until then the index may hold the merged files, so nothing may be committed."""
    store = Path(store)
    marker = store / ".git" / MERGING_NAME
    merge = _read_marker(marker)
    if merge is None:
        return
    if _rev(store, "HEAD") != merge.old:
        marker.unlink(missing_ok=True)
        return
    _finish_or_roll_back(store, merge)


def _rev(store: Path, rev: str) -> str:
    return _git(store, "rev-parse", "--verify", rev).strip()


def _count(store: Path, span: str) -> int:
    try:
        return int(_git(store, "rev-list", "--count", span).strip())
    except ValueError:
        raise GitError("rev-list: unreadable count") from None


def _merge_commit(store: Path, target: _Target) -> str:
    """The merge of the upstream into HEAD, written off the working tree; a failure word when there is none."""
    ran = _run_grouped(
        store, ["merge-tree", "--write-tree", "-X", "no-renames", "HEAD", "@{u}"], MERGE_TIMEOUT
    )
    if ran is None:
        return "timeout"
    if ran.code == 1:
        (store / ".git" / DIVERGED_NAME).touch()
        return "diverged"
    if ran.code != 0 or not ran.out.strip():
        return "other"
    branch = target.ref.removeprefix("refs/heads/")
    return _git(
        store, "commit-tree", ran.out.splitlines()[0], "-p", "HEAD", "-p", "@{u}",
        "-m", f"sync: merge {target.remote}/{branch}",
    ).strip()  # fmt: skip


def _compute(store: Path, target: _Target) -> _Merge | str:
    """Step 1 of a sync, with no lock and nothing touched: the commit to move HEAD to, or a failure word."""
    old = _rev(store, "HEAD")
    if _count(store, "@{u}..HEAD") == 0:
        return _Merge(old, _rev(store, "@{u}"))  # fast-forward
    new = _merge_commit(store, target)
    return _Merge(old, new) if re.fullmatch(r"[0-9a-f]{40,64}", new) else new


def _apply_merge(store: Path, merge: _Merge) -> str | None:
    """Step 2 of a sync, under the commit lock: None once HEAD is the new commit, else `busy` or `other`."""
    git_dir = store / ".git"
    _drop_stale_index_lock(store)
    finish_interrupted_merge(store)
    if _rev(store, "HEAD") != merge.old:
        return "busy"  # a commit landed since step 1: the next commit point retries
    if _integration_unsafe(store):
        return "other"
    marker = git_dir / MERGING_NAME
    marker.write_text(f"{merge.old} {merge.new}\n", encoding="utf-8")
    try:
        _git(store, "read-tree", "-m", "-u", merge.old, merge.new)
    except (
        GitTimeoutError
    ):  # killed: it may have written part of the tree, so the marker stays for the recovery
        return "timeout"
    except (
        GitError
    ):  # git refused (local changes in the way) or died: undo what it may have written
        _roll_back(store, merge)
        _mark_pending(store)
        return "busy"
    _move_head(store, merge)
    (git_dir / DIVERGED_NAME).unlink(missing_ok=True)
    return None


def _apply_locked(store: Path, merge: _Merge) -> str | None:
    left = _time_left()
    try:
        fd = _lock(store) if left is None else _lock(store, max(0, min(LOCK_WAIT, left - MIN_STEP)))
    except (OSError, GitError):
        return "busy"
    token = _DEADLINE.set(
        None
    )  # a started apply is finished: stopping inside it is what the marker recovers
    try:
        return _apply_merge(store, merge)
    except GitTimeoutError:  # the marker stays: the next commit point finishes or rolls back
        return "timeout"
    except (OSError, GitError):
        return "other"
    finally:
        _DEADLINE.reset(token)
        os.close(fd)


def _integrate(store: Path, target: _Target) -> str | None:
    """Merge a fetched upstream that holds commits HEAD lacks; None when applied or when there was nothing to take."""
    if _count(store, "HEAD..@{u}") == 0:
        (store / ".git" / DIVERGED_NAME).unlink(
            missing_ok=True
        )  # in step again, however it came about
        return None
    merge = _compute(store, target)
    if isinstance(merge, str):
        return merge
    _step_timeout(MIN_STEP)  # no time left: apply nothing
    return _apply_locked(store, merge)


def _sync_locked(store: Path, target: _Target) -> str | None:
    ensure_merge_driver(store)
    outcome = _run_fetch(store, target) or _integrate(store, target)
    return _push_step(store, _run_push) if outcome is None else outcome


def _sync_checked(store: Path) -> str | None:
    if _integration_unsafe(store):
        return "other"
    plan = _plan(store)
    if plan is None:
        _mark_pending(store)
        return "no-upstream"
    if plan[1]:
        _mark_pending(store)  # commits wait for a sync that works, also when another one runs now
    return _under_push_lock(store, lambda: _sync_locked(store, plan[0]))


def sync(store: Path, env: Mapping[str, str] | None = None) -> str | None:
    """Fetch the upstream of a listed store, merge it, then push (`push_if_ahead`'s contract, plus `diverged` and `busy`).

    `timeout` also when SYNC_BUDGET is spent. `diverged`: the upstream cannot be merged, nothing was applied. `busy`: local changes or a commit in the way, the
    next commit point retries. Holds the push lock for the whole run (one sync at a time), the commit lock only while
    the merge is applied. Never raises. Call it after the commit lock is released."""
    store = Path(store)
    if not is_repo(store) or not push_listed(store, env):
        return None
    token = _DEADLINE.set(_clock() + SYNC_BUDGET)
    try:
        return _sync_checked(store)
    except GitTimeoutError:
        return "timeout"
    except (OSError, GitError):
        return "other"
    finally:
        _DEADLINE.reset(token)
