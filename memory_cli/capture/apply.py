"""Applying kept candidates to the project's memory: one `mem` subprocess per candidate, so every check `mem` makes at writing applies."""

from __future__ import annotations

import datetime
import os
import subprocess
from pathlib import Path

from memory_cli.capture import extract as capture
from memory_cli.core import resources, write_lock
from memory_cli.memories import records

MEM = resources.mem_command()


MEM_TIMEOUT = 60


MEM_EXIT_COUNTED = 3  # `bin/mem`: this session already counted, or the claim is already recorded


MEM_EXIT_SECRET = 4  # `bin/mem`: the claim holds a secret


Applied = tuple[str, str | None, str | None]  # (outcome, handle, reason)


def _run_mem(
    cmd: list[str], env: dict, stdin: str | None = None
) -> subprocess.CompletedProcess | None:
    """`bin/mem` with `cmd`, or None when it could not run."""

    def run() -> subprocess.CompletedProcess | None:
        try:
            return subprocess.run(
                cmd,
                check=False,
                env=resources.child_env(env),
                input=stdin,
                capture_output=True,
                text=True,
                encoding="utf-8",
                timeout=MEM_TIMEOUT,
            )
        except (OSError, subprocess.TimeoutExpired):
            return None

    return write_lock.run_retrying(run, exit_of=lambda d: d.returncode)


def apply_global_sighting(
    item: dict, session: str, env: dict, clean, day: str | None = None
) -> Applied:
    """One more sighting of a global record, counted with the project's key. The note never holds the evidence:
    text of a transcript must not reach the global scope."""
    project = Path(env["MEM_PROJECT"])
    if records.under_temp(project):
        return "skipped", None, "a temporary project"
    handle = item["same_as"][2:]
    if not any(
        m.handle == handle and m.origin == "transcript" and m.status == "active"
        for m in records.load_memories(records.global_memories_root(os.environ), "global")
    ):
        return "skipped", None, "not a global memory any more"
    source = records.sighting_entry(session, records.project_key(project))
    cmd = [
        *MEM,
        "confirm",
        f"m:{handle}",
        "--global",
        clean(f"--source={source}"),
        f"--note=Seen again ({item['signal']}).",
        f"--outcome={capture.outcome(item['signal'])}",
        *_seen_on(day),
    ]
    done = _run_mem(cmd, env)
    if done is None:
        return "skipped", None, "mem could not run"
    if done.returncode == 0:
        return "sighting", handle, None
    if done.returncode == MEM_EXIT_COUNTED:
        return "skipped", None, "this session already counted"
    return "skipped", None, _failed_reason(done)


def _failed_reason(done: subprocess.CompletedProcess) -> str:
    """Why a `mem` call that neither wrote nor refused skipped the item; busy after its retries has its own words."""
    if done.returncode == write_lock.BUSY_EXIT:
        return "mem busy: the write lock stayed held after retries"
    return f"mem failed ({done.returncode})"


def _seen_on(day: str | None) -> list[str]:
    return [f"--seen-on={day}"] if day else []


def _clean(text: str) -> str:
    """A lone surrogate cannot be encoded as an argument."""
    return text.encode("utf-8", "replace").decode("utf-8")


def _confirm_cmd(item: dict, session: str, day: str | None) -> list[str]:
    return [
        *MEM,
        "confirm",
        item["same_as"],
        f"--source={session}",
        _clean(f"--note=Seen again ({item['signal']}): “{item['evidence']}”"),
        f"--outcome={capture.outcome(item['signal'])}",
        *_seen_on(day),
    ]


def _remember_cmd(item: dict, session: str, day: str | None) -> tuple[list[str], str]:
    """The `mem remember` command and what it reads on standard input."""
    cmd = [
        *MEM,
        "remember",
        f"--kind={item['kind']}",
        _clean(f"--claim={item['claim']}"),
        _clean(f"--context={item['context']}"),
        "--origin",
        "transcript",
        "--reach",
        item["reach"],
        "--weight",
        item["weight"],
        f"--source={session}",
        "--body-file",
        "-",
        f"--outcome={capture.outcome(item['signal'])}",
        *_seen_on(day),
    ]
    body = _clean(
        f"Signal: {item['signal']}\nForm: {item['form']}\nEvidence: “{item['evidence']}”\n"
    )
    return cmd, body


def _already_recorded(item: dict, stdout: str) -> Applied:
    """`mem remember` found the same claim: what it printed first says whether this session counted."""
    if item["same_as"]:
        return "skipped", None, "this session already counted"
    lines = stdout.strip().splitlines()
    handle, _, verdict = lines[0].partition("\t") if lines else ("", "", "")
    if verdict in {"sighting", "case"}:
        return "sighting", handle, None
    if verdict == "already counted":
        return "skipped", handle, "this session already counted"
    return "skipped", None, "same claim already recorded"


def _mem_result(item: dict, done: subprocess.CompletedProcess) -> Applied:
    handle = done.stdout.split("\t", 1)[0].strip() if done.stdout.startswith("m:") else None
    if done.returncode == 0:
        return ("sighting" if item["same_as"] else "remembered"), handle, None
    if done.returncode == MEM_EXIT_COUNTED:
        return _already_recorded(item, done.stdout)
    if done.returncode == MEM_EXIT_SECRET:
        return "skipped", None, "refused: a secret"
    return "skipped", None, _failed_reason(done)


def _is_project_memory(handle: str, env: dict) -> bool:
    """`mem confirm` also finds global records: only a memory of this project may get the sighting."""
    project = records.memory_folder(Path(env["MEM_PROJECT"]), env)
    return any(f"m:{m.handle}" == handle for m in records.load_memories(project, "project"))


def apply_one(item: dict, session: str, env: dict, day: str | None = None) -> Applied:
    """Apply one kept candidate with `bin/mem`: (outcome, handle, reason). Text arguments use `--name=value`
    because a claim may start with `-`."""
    same_as = item["same_as"]
    if same_as and same_as.startswith("g:"):
        return apply_global_sighting(item, session, env, _clean, day)
    stdin = None
    if same_as:
        if not _is_project_memory(same_as, env):
            return "skipped", None, "not a memory of this project any more"
        cmd = _confirm_cmd(item, session, day)
    else:
        cmd, stdin = _remember_cmd(item, session, day)
    done = _run_mem(cmd, env, stdin)
    if done is None:
        return "skipped", None, "mem could not run"
    return _mem_result(item, done)


def apply_all(items: list[dict], transcript: Path, project: Path) -> list[dict]:
    session = f"session {transcript.stem}"
    env = {**os.environ, "MEM_PROJECT": str(project)}
    try:  # the day the session ended (its file's last change, local time), not the day of a late sweep
        day = datetime.date.fromtimestamp(transcript.stat().st_mtime).isoformat()
    except (OSError, OverflowError, ValueError):
        day = None
    rows = []
    for item in items:
        try:
            outcome, handle, reason = apply_one(item, session, env, day)
        except Exception:  # ruff: ignore[blind-except] - one odd candidate never stops the others
            outcome, handle, reason = "skipped", None, "could not be applied"
        rows.append({
            "claim": item["claim"][:80].encode("utf-8", "replace").decode("utf-8"),
            "outcome": outcome,
            "handle": handle,
            "reason": reason,
        })
    return rows
