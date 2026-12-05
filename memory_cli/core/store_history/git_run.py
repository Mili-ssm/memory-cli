"""Running git for a store: the environment, `_git`, the errors, the timeouts and the sync deadline every call honors."""

from __future__ import annotations

import os
import subprocess
import time
from contextvars import ContextVar
from pathlib import Path
from typing import TYPE_CHECKING, Any

from memory_cli.core.platform import executables

if TYPE_CHECKING:
    from collections.abc import Callable

TIMEOUT = 10


# Every git call that writes or hashes file content must use these (commit, merge-file, diff of content); calls that
# only print names, hashes or subjects may skip them.
_GIT_FLAGS = [
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=",
    "-c",
    "core.autocrlf=false",
    "-c",
    "core.eol=lf",
]  # a user's signing or hooks cannot hang a commit, and git's line-end conversion (Git for Windows sets autocrlf) cannot change a store file


_FALLBACK_IDENTITY = {"user.name": "mem", "user.email": "mem@localhost"}
# `_run` keeps only git's last stderr line, and "Author identity unknown" is its first: the "fatal:" line is the one to match
_NO_IDENTITY = ("unable to auto-detect", "auto-detection is disabled", "empty ident")


class GitError(Exception):
    pass


class GitTimeoutError(GitError):
    """A git call killed at its timeout: it may have written part of what it was doing."""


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
            [executables.program("git"), "-C", str(store), *_GIT_FLAGS, *args],
            capture_output=True,
            text=text,
            encoding="utf-8" if text else None,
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


def _rev(store: Path, rev: str) -> str:
    return _git(store, "rev-parse", "--verify", rev).strip()


def _is_set(store: Path, key: str) -> bool:
    try:
        return bool(_git(store, "config", "--get", key).strip())
    except GitError:  # exit 1: the key is unset
        return False


def _git_commit(store: Path, message: str) -> None:
    """`git commit`; when git has no identity for the store, once more with a fallback for each key that is unset.

    Retrying on that error costs nothing in the usual case, and a configured name or email is never replaced."""
    try:
        _git(store, "commit", "-q", "-m", message)
    except GitError as exc:
        if not any(text in str(exc) for text in _NO_IDENTITY):
            raise
        fallback = [
            arg
            for key, value in _FALLBACK_IDENTITY.items()
            if not _is_set(store, key)
            for arg in ("-c", f"{key}={value}")
        ]
        _git(store, *fallback, "commit", "-q", "-m", message)
