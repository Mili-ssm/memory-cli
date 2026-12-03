"""The sync of a listed store with its upstream: push, fetch, merge, the markers a failed attempt leaves, and the merge driver."""

from __future__ import annotations

import contextlib
import fcntl
import os
import re
import shlex
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

from memory_cli.core import config, safe_io
from memory_cli.core.store_history.commit import (
    LOCK_WAIT,
    _drop_stale_index_lock,
    _lock,
    integration_in_progress,
)
from memory_cli.core.store_history.git_run import (
    _DEADLINE,
    _GIT_FLAGS,
    MIN_STEP,
    GitError,
    GitTimeoutError,
    _clock,
    _env,
    _git,
    _rev,
    _step_timeout,
    _time_left,
    is_repo,
)
from memory_cli.core.store_history.merge_apply import (
    MERGING_NAME,
    _Merge,
    _move_head,
    _roll_back,
    finish_interrupted_merge,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Generator, Mapping

SYNC_BUDGET = 25  # seconds for a whole sync: the detached commit that runs it has 30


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


PUSH_FILE = "push"  # config file: one absolute store path per line
PUSH_TIMEOUT = 15
FETCH_TIMEOUT = 8
MERGE_TIMEOUT = 15
PUSH_LOCK_NAME = "mem-push.lock"
PENDING_NAME = "mem-push-pending"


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
