"""The sweep: finds idle Claude transcripts and Codex rollouts of the current project that no hook captured and runs `auto_run` on each."""

from __future__ import annotations

import contextlib
import datetime
import json
import os
import sys
import time
from pathlib import Path

from memory_cli.capture import codex_rollout
from memory_cli.capture import state as cs
from memory_cli.capture.auto import auto_run, count_lines, data_dir, log_unusable_hook
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.core.platform.files import is_remote_or_device_path
from memory_cli.memories import records

CWD_SCAN_LINES = 200  # lines of a transcript the sweep reads to find its working folder


DAY_DEPTH = 3  # a Codex day folder sits at sessions/YYYY/MM/DD


FIRST_LINE_LIMIT = 1 << 20  # a first line longer than this is not a Codex `session_meta`


def _cwd_value(raw: bytes) -> str | None:
    """The `cwd` string of one transcript line, if it has one."""
    if b'"cwd"' not in raw:
        return None
    try:
        item = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(item, dict):
        return None
    payload = item.get("payload")  # a Codex rollout keeps it in `session_meta` and `turn_context`
    nested = payload.get("cwd") if isinstance(payload, dict) else None
    value = item.get("cwd") or nested
    return value if isinstance(value, str) and value else None


def first_cwd(path: Path) -> Path | None:
    """The first `cwd` value that is an existing directory among the first CWD_SCAN_LINES lines; read line by line."""
    with path.open("rb") as f:
        for number, raw in enumerate(f):
            if number >= CWD_SCAN_LINES:
                break
            value = _cwd_value(raw)
            if value and not is_remote_or_device_path(value) and Path(value).expanduser().is_dir():
                return Path(value).expanduser()
    return None


def _first_line(path: Path) -> str:
    """The first line, "" when unreadable or longer than FIRST_LINE_LIMIT bytes."""
    try:
        with path.open("rb") as f:
            raw = f.readline(FIRST_LINE_LIMIT + 1)
    except OSError:
        return ""
    return "" if len(raw) > FIRST_LINE_LIMIT else raw.decode("utf-8", "replace")


def _is_codex_rollout(path: Path) -> bool:
    """A Codex rollout sits in a day folder and starts with `session_meta`; a Claude path is decided with no read."""
    root = _codex_root(path)
    if root is None:
        return False
    line = _first_line(path)
    # a start rollout whose first line is not written yet is still Codex's
    return codex_rollout.is_rollout(line) or not line.strip()


def _codex_root(transcript: Path) -> Path | None:
    """The `sessions` folder above a `YYYY/MM/DD` day folder of a Codex rollout, else None."""
    parents = transcript.parents
    if len(parents) > DAY_DEPTH and all(p.name.isdigit() for p in parents[:DAY_DEPTH]):
        return parents[DAY_DEPTH]
    return None


def _sweep_folders(transcript: Path, now: float, codex: bool | None = None) -> list[Path]:
    """Folders that hold the candidates: for a Codex rollout, today's day folder and the SWEEP_MAX_AGE_DAYS
    before it; else its own folder."""
    if codex is None:
        codex = _is_codex_rollout(transcript)
    root = _codex_root(transcript) if codex else None
    if root is None:
        return [transcript.parent]
    days = (
        datetime.date.fromtimestamp(now) - datetime.timedelta(days=n)
        for n in range(cs.SWEEP_MAX_AGE_DAYS + 1)
    )
    return [root / f"{d:%Y}" / f"{d:%m}" / f"{d:%d}" for d in days]


def _idle_sessions(
    transcript: Path, now: float, codex: bool | None = None
) -> list[tuple[float, int, Path]]:
    """(mtime, size, path) of the other transcripts of the folder(s) that are idle and not too old."""
    found = []
    for folder in _sweep_folders(transcript, now, codex):
        if not folder.is_dir():
            continue
        for item in folder.iterdir():
            if item.suffix != ".jsonl" or not item.is_file() or item.stem == transcript.stem:
                continue
            info = item.stat()
            if cs.SWEEP_IDLE_SECONDS <= now - info.st_mtime <= cs.SWEEP_MAX_AGE_DAYS * 86400:
                found.append((info.st_mtime, info.st_size, item))
    return found


def _project_of(cwd: Path | None) -> Path | None:
    return (
        records.project_root(cwd.resolve(), os.environ)
        if cwd is not None and cwd.is_dir()
        else None
    )


def _rollout_meta(item: Path) -> dict | None:
    """The `session_meta` payload of a Codex rollout, None when the file is not one."""
    line = _first_line(item)
    if not codex_rollout.is_rollout(line):
        return None
    meta = json.loads(line).get("payload")
    return meta if isinstance(meta, dict) else None


def _in_project(meta: dict, project: Path | None) -> bool:
    cwd = meta.get("cwd")
    return (
        project is not None
        and isinstance(cwd, str)
        and bool(cwd)
        and not is_remote_or_device_path(cwd)
        and _project_of(Path(cwd).expanduser()) == project
    )


def _sweep_cwd(store: Path, item: Path) -> Path | None:
    """The folder of a session that has lines left to read and a memory folder, else None."""
    if count_lines(item) <= cs.read_session(store, item.stem)["offset"]:
        return None
    cwd = first_cwd(item)
    if cwd is not None:
        project = records.project_root(cwd.resolve(), os.environ)
        try:
            folder = records.memory_folder(project, os.environ) if project else None
        except records.LinkUnreachableError:
            return None
        if folder is None or not folder.is_dir():
            return None
    return cwd


def _note_sweep_run(store: Path, now: float, item: Path, size: int, run: dict | None) -> bool:
    """Record what a sweep run settled; whether it started a model session."""
    if run is None or not run["windows"]:
        return False  # nothing was read (lock held, no memory folder): a later start may
    if run["modeled"]:
        cs.note_sweep(store, now)
    if not run["failed"] and not run["more"]:
        # read to the end; otherwise a later start continues or retries
        cs.save_swept_size(store, item.stem, size)
    return bool(run["modeled"])


def _swept_transcript(data: object) -> Path | None:
    """The starting session's transcript from the hook JSON, when its folder exists."""
    path = data.get("transcript_path") if isinstance(data, dict) else None
    if not isinstance(path, str) or not path or is_remote_or_device_path(path):
        return None
    transcript = Path(path).expanduser()
    return transcript if transcript.parent.is_dir() else None


def _sweep_limit_reached(store: Path, now: float, used: int, examined: int) -> bool:
    return (
        used >= cs.SWEEP_MAX_SESSIONS
        or examined >= cs.SWEEP_MAX_EXAMINED
        or cs.sweeps_today(store, now) >= cs.SWEEP_MAX_PER_DAY
    )


def _to_examine(store: Path, size: int, item: Path, codex: bool, project: Path | None) -> bool:
    """False for a file unchanged since its last sweep (one stat) and, on Codex, for another project's or a
    subagent's rollout (a day folder mixes them): neither counts as an examination. A rollout that is not an
    owner thread stays so while the file is unchanged, so its size is remembered; another project's rollout
    is not (the store is shared: that project's own start must still take it)."""
    if cs.swept_size(store, item.stem) == size:
        return False
    if not codex:
        return True
    meta = _rollout_meta(item)
    if (
        meta is None
    ):  # unreadable now (or not a rollout): not remembered, a later start reads it again
        return False
    if (
        meta.get("thread_source", "user") != "user"
    ):  # a missing key is an owner thread, as the decoder reads it
        cs.save_swept_size(store, item.stem, size)
        return False
    return _in_project(meta, project)


def _sweep_start(store: Path, transcript: Path, hook: dict, now: float) -> tuple | None:
    lock = jobs.take_run_lock(cs.capture_dir(store))
    if lock is None:
        return None
    try:
        if cs.is_excluded(store, transcript):
            codex = _codex_root(transcript) is not None
            cwd = hook.get("cwd") if isinstance(hook, dict) else None
            project = (
                _project_of(Path(cwd))
                if codex and isinstance(cwd, str) and not is_remote_or_device_path(cwd)
                else None
            )
        else:
            codex = _is_codex_rollout(transcript)
            project = _project_of(first_cwd(transcript)) if codex else None
        found = _idle_sessions(transcript, now, codex)
        return codex, project, found
    finally:
        locks.release(lock)


def _sweep_candidate(
    store: Path, size: int, item: Path, codex: bool, project: Path | None
) -> tuple[bool, Path | None] | None:
    lock = jobs.take_run_lock(cs.capture_dir(store))
    if lock is None:
        return None
    try:
        eligible = not cs.is_excluded(store, item) and _to_examine(
            store, size, item, codex, project
        )
        cwd = _sweep_cwd(store, item) if eligible else None
        if eligible and cwd is None:
            cs.save_swept_size(store, item.stem, size)
        return eligible, cwd
    finally:
        locks.release(lock)


def _sweep_found(store: Path, now: float, setup: tuple, claude: str | None) -> None:
    codex, project, found = setup
    examined = used = 0  # files opened; runs that started a model session
    for _mtime, size, item in sorted(found, key=lambda row: row[0], reverse=True):
        if _sweep_limit_reached(store, now, used, examined):
            break
        candidate = _sweep_candidate(store, size, item, codex, project)
        if candidate is None:
            return
        eligible, cwd = candidate
        if not eligible:
            continue
        examined += 1
        if cwd is not None:
            run = auto_run("sweep", item, cwd, claude, lock_wait=cs.SWEEP_LOCK_WAIT_SECONDS)
            used += _note_sweep_run(store, now, item, size, run)


def _sweep(claude: str | None) -> None:
    if os.environ.get(cs.OPTION) != "true":
        return
    try:
        hook = json.load(sys.stdin)
    except ValueError:
        hook = {}
    transcript = _swept_transcript(hook)
    if transcript is None:
        log_unusable_hook(
            "sweep-input", "hook input: no JSON with a transcript_path in an existing folder"
        )
        return
    store, now = data_dir(), time.time()
    setup = _sweep_start(store, transcript, hook, now)
    if setup is not None:
        _sweep_found(store, now, setup, claude)


def sweep(claude: str | None) -> None:
    """Capture sessions of the starting session's folder that were left open and never ended. Never raises, never prints."""
    with contextlib.suppress(Exception):  # a background process ends quietly
        try:
            _sweep(claude)
        except cs.ExclusionRegistryError as exc:
            now = time.time()
            cdir = cs.capture_dir(data_dir())
            jobs.save_status(
                cdir, state="failed", finished=now, failure={"at": now, "reason": str(exc)}
            )
