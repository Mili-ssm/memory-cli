"""What a hook starts: the saved offset, the lock, the windows of one session, the status and log files, and the detached corroboration."""

from __future__ import annotations

import contextlib
import datetime
import json
import math
import os
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

from memory_cli.capture import state as cs
from memory_cli.capture.window import NO_CLAUDE, Window, run_window_of
from memory_cli.core import jobs, resources
from memory_cli.core.platform import locks, processes
from memory_cli.core.platform.files import is_remote_or_device_path
from memory_cli.memories import records

LOCK_POLL_SECONDS = 5.0


MIN_LOCK_POLL_SECONDS = 0.01


DEFAULT_BUDGET = 0.25  # USD; also the default of `auto`


CORROBORATE = resources.mem_command("mem-corroborate")


data_dir = jobs.state_dir  # the data folder, resolved as `mem-auto` does


def seconds_env(name: str, default: float) -> float:
    try:
        value = float(os.environ[name])
    except (KeyError, ValueError):
        return default
    return value if math.isfinite(value) and value >= 0 else default


append_log = jobs.append_log


def hook_input() -> tuple[Path, Path] | None:
    """(transcript, cwd) from the hook JSON on standard input, or None when either is missing or unusable."""
    try:
        data = json.load(sys.stdin)
    except Exception:  # ruff: ignore[blind-except]
        return None
    if not isinstance(data, dict):
        return None
    path, cwd = data.get("transcript_path"), data.get("cwd")
    if not isinstance(path, str) or not path or is_remote_or_device_path(path):
        return None
    if not isinstance(cwd, str) or not cwd or is_remote_or_device_path(cwd):
        return None
    if not Path(path).expanduser().is_file() or not Path(cwd).expanduser().is_dir():
        return None
    return Path(path).expanduser(), Path(cwd).expanduser()


def without_paths(reason: str) -> str:
    """`reason` with every token that holds a `/` replaced, so a log line carries no path."""
    return " ".join("(path)" if "/" in token else token for token in reason.split())


def window_failure(res: dict, code: int) -> str | None:
    """Why a window counts as failed, else None: a failed run, or candidates that `mem` could not record at all."""
    if code != 0:
        return str(res.get("reason") or f"exit code {code}")
    rows = res.get("written") or []
    reasons = [str(w.get("reason") or "") for w in rows]
    if (
        res["candidates"]
        and rows
        and all(r.startswith(("mem could not run", "mem failed")) for r in reasons)
    ):
        return reasons[0]
    return None


def log_unusable_hook(trigger: str, reason: str) -> None:
    """One log line for a hook run that had no usable input, so the run is not invisible. Never raises."""
    with contextlib.suppress(OSError, ValueError):
        append_log(
            cs.capture_dir(data_dir()),
            {
                "t": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
                "trigger": trigger,
                "skipped": reason,
            },
        )


def auto(trigger: str, claude: str | None) -> None:
    """What a hook starts: read the hook JSON, then `auto_run`. Never raises and never prints."""
    if os.environ.get(cs.OPTION) != "true":
        return
    given = hook_input()
    if given is None:
        log_unusable_hook(trigger, "hook input: no JSON with a readable transcript_path and cwd")
        return
    auto_run(trigger, given[0], given[1], claude)


def start_corroboration(claude: str | None) -> None:
    """Start `mem-corroborate auto` detached; a failure to start it is swallowed."""
    with contextlib.suppress(Exception):
        cmd = [*CORROBORATE, "auto", *(["--claude", claude] if claude else [])]
        processes.popen_detached(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=resources.child_env(),
        )


def session_budget() -> float:
    """The budget of one window from the plugin option, else DEFAULT_BUDGET."""
    try:
        budget = float(os.environ[cs.BUDGET_OPTION])
    except (KeyError, ValueError):
        return DEFAULT_BUDGET
    return budget if math.isfinite(budget) and budget > 0 else DEFAULT_BUDGET


@dataclass
class Progress:
    """Where the windows of one `auto_run` stand: the saved offset and attempts, the memories made, and the failure."""

    offset: int = 0
    attempts: int = 0
    new: int = 0
    modeled: int = 0
    failed: str | None = None


def append_run_log(run: Path, text: str) -> None:
    fd = os.open(run / "log.txt", os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8", newline="\n") as f:
        f.write(f"{time.strftime('%H:%M:%S')} {text}\n")


class AutoRun:
    """The state of one `auto_run`: the log line it fills and the lock it holds."""

    def __init__(self, trigger: str, transcript: Path, cwd: Path, claude: str | None) -> None:
        self.transcript, self.cwd, self.claude = transcript, cwd, claude
        self.data = data_dir()
        self.cdir = cs.capture_dir(self.data)
        self.session = transcript.stem
        self.start = time.time()
        self.line: dict = {
            "t": datetime.datetime.now(datetime.UTC).isoformat(timespec="seconds"),
            "trigger": trigger,
            "session": self.session,
            "windows": 0,
            "modeled": False,
            "kept": 0,
            "written": {"remembered": 0, "sighting": 0, "skipped": 0},
            "cost": None,
            "offset": 0,
            "more": False,
            "skipped": None,
            "failed": None,
            "given_up": 0,
            "ms": 0,
        }
        self.result: dict | None = self.line
        self.logged = False
        self.usable = False
        self.lock: int | None = None
        self.progress = Progress()

    def finish_log(self) -> None:
        self.line["ms"] = int((time.time() - self.start) * 1000)
        append_log(self.cdir, self.line)
        self.logged = True

    def take_lock(self, lock_wait: float) -> bool:
        """Wait for the capture lock, polling, up to `lock_wait` seconds."""
        if self.line["trigger"] == "pre-compact":
            time.sleep(seconds_env("MEM_CAPTURE_DELAY", cs.PRE_COMPACT_DELAY_SECONDS))
        deadline = time.time() + seconds_env("MEM_CAPTURE_LOCK_WAIT", lock_wait)
        # a floor, so a zero poll cannot spin the loop until the deadline
        poll = max(seconds_env("MEM_CAPTURE_LOCK_POLL", LOCK_POLL_SECONDS), MIN_LOCK_POLL_SECONDS)
        self.lock = jobs.take_run_lock(self.cdir)
        while self.lock is None and time.time() < deadline:
            time.sleep(min(poll, max(deadline - time.time(), 0.0)))
            self.lock = jobs.take_run_lock(self.cdir)
        return self.lock is not None

    def skip(self, why: str) -> bool:
        self.line["skipped"] = why
        self.finish_log()
        return False

    def tally(self, res: dict) -> None:
        """Add one window's result to the log line and the count of new memories."""
        line = self.line
        line["windows"] += 1
        line["modeled"] = line["modeled"] or bool(res.get("modeled"))
        if res.get("cost") is not None:
            line["cost"] = (line["cost"] or 0.0) + res["cost"]
        line["kept"] += len(res["candidates"])
        for row in res.get("written") or []:
            line["written"][row["outcome"]] += 1
        self.progress.new += sum(w["outcome"] == "remembered" for w in res.get("written") or [])

    def window_failed(self, res: dict, reason: str) -> None:
        """A window failed: retry from the same offset, or give the window up after MAX_ATTEMPTS."""
        progress = self.progress
        progress.failed, self.line["more"] = reason, True
        progress.attempts += 1
        if progress.attempts < cs.MAX_ATTEMPTS:
            cs.save_session(self.data, self.session, progress.offset, progress.attempts)
            return
        progress.offset, progress.attempts = res["lines"][1], 0
        cs.save_session(self.data, self.session, progress.offset, 0)
        self.line["given_up"] += 1

    def step(self, project: Path, run: Path, number: int, budget: float) -> bool:
        """One window; whether another follows."""
        progress = self.progress
        opts = Window(
            self.transcript,
            run / f"window-{number}.json",
            project,
            progress.offset,
            "haiku",
            budget,
            self.claude,
            forward=True,
            write=True,
            allow_out_in_repo=True,
            quiet=True,
        )
        res, code = run_window_of(opts)
        self.tally(res)
        more = bool(res["extract"]["more"])
        if res["reason"] == NO_CLAUDE:  # nothing can run: a skip, not a failure, and no retry
            self.line["skipped"], self.line["more"] = (
                NO_CLAUDE,
                True,
            )  # `more`: a sweep keeps the file open
            append_run_log(run, f"window {number}: skipped: {NO_CLAUDE}")
            return False
        reason = window_failure(res, code)
        append_run_log(
            run,
            f"window {number}: lines {res['lines'][0]}-{res['lines'][1]}, kept {len(res['candidates'])}, "
            f"dropped {len(res['dropped'])}, written {len(res.get('written') or [])}, more {more}"
            + (f", failed: {reason}" if reason else ""),
        )
        if reason:
            self.window_failed(res, reason)
            return False
        self.line["more"] = more
        short = res["reason"] == "too short"
        if short and not more:
            return False
        progress.modeled += not short
        progress.offset, progress.attempts = res["lines"][1], 0
        cs.save_session(self.data, self.session, progress.offset, 0)
        return more

    def read_windows(self, project: Path, run: Path) -> None:
        """Read the session from its saved offset, in up to MAX_WINDOWS windows."""
        budget = session_budget()
        saved = cs.read_session(self.data, self.session)
        progress = self.progress
        progress.offset, progress.attempts = saved["offset"], saved["attempts"]
        if count_lines(self.transcript) < progress.offset:
            progress.offset, progress.attempts = 0, 0
        for number in range(1, cs.MAX_WINDOWS + 1):
            if progress.new >= cs.MAX_NEW_PER_TRIGGER or not self.step(
                project, run, number, budget
            ):
                break

    def end_status(self, run: Path) -> dict:
        progress = self.progress
        done = time.time()
        end: dict = {
            "state": "failed" if progress.failed else "ok",
            "finished": done,
            "cost": self.line["cost"],
        }
        if progress.failed:
            end["failure"] = {"at": done, "reason": progress.failed, "log": str(run)}
        elif progress.modeled:
            end["failure"] = None
        return end

    def capture(self, project: Path) -> bool:
        """The windows, then the end status and the log line; whether the corroboration pass should start."""
        run = self.cdir / "runs" / f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
        jobs.private_dir(run)
        jobs.save_status(self.cdir, state="running", started=time.time(), log=str(run))
        self.read_windows(project, run)
        progress, written = self.progress, self.line["written"]
        failed = progress.failed
        self.line["offset"], self.line["failed"] = (
            progress.offset,
            without_paths(failed) if failed else None,
        )
        jobs.save_status(self.cdir, **self.end_status(run))
        self.finish_log()
        cs.prune_runs(self.cdir / "runs", cs.KEEP_RUNS, cs.KEEP_RUN_DAYS, time.time())
        return not failed and bool(written["remembered"] or written["sighting"])

    def attempt(self, lock_wait: float) -> bool:
        """Everything up to the end of the run; whether the corroboration pass should start."""
        project = records.project_root(self.cwd.resolve(), os.environ)
        self.usable = True
        try:
            folder = records.memory_folder(project, os.environ) if project else None
        except records.LinkUnreachableError:
            return self.skip("the project's linked memory folder cannot be reached")
        if project is None or folder is None or not folder.is_dir():
            return self.skip("the project has no memory folder")
        if not self.take_lock(lock_wait):
            return self.skip("another capture is running")
        if cs.is_excluded(self.data, self.transcript):
            return self.skip("transcript excluded")
        return self.capture(project)

    def report_crash(self, exc: Exception) -> None:
        with contextlib.suppress(Exception):
            reason = self.line["failed"] = type(exc).__name__
            log = str(jobs.read_json(self.cdir / jobs.STATUS_NAME).get("log") or "")
            failure = {"at": time.time(), "reason": reason, "log": log}
            jobs.save_status(self.cdir, state="failed", finished=time.time(), failure=failure)
        if not self.logged and (self.usable or self.cdir.exists()):
            with contextlib.suppress(Exception):
                self.finish_log()


def auto_run(
    trigger: str,
    transcript: Path,
    cwd: Path,
    claude: str | None,
    lock_wait: float = cs.LOCK_WAIT_SECONDS,
) -> dict | None:
    """The whole of `auto` for one transcript; see the module docstring. Never raises and never prints.
    `lock_wait` is the seconds to wait for the capture lock (`MEM_CAPTURE_LOCK_WAIT` overrides it);
    `MEM_CAPTURE_LOCK_POLL` overrides the seconds between attempts.
    After a run that wrote a record and did not fail, and once the capture lock is released, it starts the
    corroboration pass. Returns the run's log line. In it `windows` counts
    the windows read (0 when nothing was read: lock held, no memory folder) and `modeled` is true when a model
    session was started in any of them, even one that failed; `cost` is not that signal (a killed session has none)."""
    job = AutoRun(trigger, transcript, cwd, claude)
    corroborate = False
    try:
        corroborate = job.attempt(lock_wait)
    except Exception as exc:  # ruff: ignore[blind-except] - a background process reports and ends
        job.report_crash(exc)
    finally:
        if job.lock is not None:
            locks.release(job.lock)
    if corroborate:
        start_corroboration(claude)
    return job.result


def count_lines(path: Path) -> int:
    with path.open("rb") as f:
        return sum(1 for _ in f)
