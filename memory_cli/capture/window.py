"""One capture window: the extract, the headless session, the candidates it kept, the result dict and, with `write`, their application."""

from __future__ import annotations

import json
import os
import shutil
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from memory_cli.capture import extract as capture
from memory_cli.capture.apply import apply_all
from memory_cli.capture.prompt import PARENT_LINE, _listed, recorded_lines, rules_text, session_cmd
from memory_cli.core import headless, jobs
from memory_cli.core.platform import executables
from memory_cli.core.platform.files import is_link
from memory_cli.memories import records

SESSION_TIMEOUT = 600


MAX_CANDIDATES_BYTES = 1_000_000


MIN_OWNER_LINES = 3


MIN_TAIL_CHARS = 10_000  # a window this long is read with fewer owner lines: autonomous work (ADR 0049 of Agent-Skills)


SESSION_VARS = (
    "CLAUDE_ENV_FILE",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
)


def private_dirs(folder: Path) -> None:
    """`folder` and the parents it lacks, mode 0700 (`mkdir(parents=True)` gives the parents the default mode)."""
    missing = []
    for p in (folder, *folder.parents):
        if p.exists():
            break
        missing.append(p)
    for p in reversed(missing):
        p.mkdir(mode=0o700, exist_ok=True)


def run_session(cmd: list[str], work: Path) -> dict:
    env = executables.harden_env({k: v for k, v in os.environ.items() if k not in SESSION_VARS})
    raw = headless.run_raw(cmd, cwd=work, env=env, timeout=SESSION_TIMEOUT).stdout
    return headless.parse(raw)


def read_candidates(path: Path) -> tuple[object, str | None]:
    if not path.is_file():
        return None, "the session wrote no candidates.json"
    try:
        if path.stat().st_size > MAX_CANDIDATES_BYTES:
            return None, "candidates file too large"
        rows = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None, "candidates.json is not valid JSON"
    return (rows, None) if isinstance(rows, list) else (None, "candidates.json is not a JSON list")


@dataclass
class Window:
    """What `run_window` is asked for. `allow_out_in_repo` skips only the refusal of an `--out` inside a repository
    (a symlink is always refused); `quiet` suppresses only the summary line on standard output; `project=None`
    is `--project` absent."""

    transcript: Path
    out_path: Path
    project: Path | None
    since_line: int
    model: str
    budget: float
    claude: str | None
    forward: bool
    write: bool
    no_rules: bool = False
    keep_work: bool = False
    allow_out_in_repo: bool = False
    quiet: bool = False


@dataclass
class Trial:
    """One window being run: its request, the resolved paths and the result dict that is filled as it goes."""

    opts: Window
    transcript: Path
    project: Path
    since: int
    out: dict


def _blank_result(name: str, since: int, model: str, project: Path) -> dict:
    return {
        "transcript": name,
        "lines": [since + 1, since],
        "model": model,
        "cost": None,
        "modeled": False,
        "extract": {**_extract_info(""), "skipped": 0, "more": False},
        "candidates": [],
        "dropped": [],
        "reason": None,
        "project": project.name,
    }


def _extract_info(text: str) -> dict:
    return {
        "chars": len(text),
        "cut": text.startswith(capture.LEFT_OUT_MARKER),
        "parts": len(capture.parts(text)) if text else 0,
        "skipped": capture.last_skipped,
        "more": capture.last_more,
        "lines": capture.counts(text),
        "rules_chars": 0,
        "rules_cut": False,
    }


def _out_refusal(out_path: Path, allow_out_in_repo: bool) -> str | None:
    repo = None if allow_out_in_repo else jobs.repo_above(out_path.parent.resolve())
    if repo is not None:
        return f"--out is inside a repository ({repo}); the result holds session text"
    if is_link(out_path):
        return "--out is a symlink; refusing to write through it"
    return None


def _summary_line(out: dict) -> str:
    cost = "unknown" if out["cost"] is None else f"{out['cost']:.3f}"
    line = (
        f"mem-capture: {len(out['candidates'])} kept, {len(out['dropped'])} dropped, "
        f"lines {out['lines'][0]}-{out['lines'][1]}, cost {cost}"
    )
    if "written" in out:
        n = [
            sum(w["outcome"] == k for w in out["written"])
            for k in ("remembered", "sighting", "skipped")
        ]
        line += f", written {n[0]} new, {n[1]} sightings, {n[2]} skipped"
    return line


def _finish(out: dict, out_path: Path, code: int, quiet: bool) -> tuple[dict, int]:
    try:
        private_dirs(out_path.parent)
        jobs.write_private(out_path, json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    except OSError as exc:
        print(f"mem-capture: cannot write {out_path.name}: {exc.strerror or exc}", file=sys.stderr)
        return out, 1
    if code:
        print(f"mem-capture: {out['reason']}", file=sys.stderr)
    elif not quiet:
        print(_summary_line(out))
    return out, code


def _model_session(cmd: list[str], work: Path, out: dict, claude: str) -> str | None:
    """Run the session; fill `modeled` and `cost` in `out`; the reason it failed, else None."""
    try:
        done = run_session(cmd, work)
    except OSError as exc:
        return f"cannot start claude ({claude}): {exc.strerror or exc}"
    out["modeled"] = True  # a model session ran, whatever its end
    out["cost"] = done["cost"] if done["has_result"] else None
    if not done["has_result"]:
        return "the session ended without a cost report"
    return "the session failed" if done["error"] else None


def _write_work(work: Path, text: str, trial: Trial) -> tuple[list[str], dict[str, str]]:
    """The files the session reads; the recorded lines and their handles."""
    for number, piece in enumerate(capture.parts(text), 1):
        jobs.write_private(work / f"extract-{number}.txt", piece + "\n")
    recorded, handles = recorded_lines(trial.project)
    jobs.write_private(work / "recorded.txt", "".join(f"{c}\n" for c in _listed(recorded)))
    rules, rules_cut = ("", False) if trial.opts.no_rules else rules_text(trial.project)
    jobs.write_private(work / "rules.txt", rules)
    trial.out["extract"]["rules_chars"], trial.out["extract"]["rules_cut"] = len(rules), rules_cut
    return recorded, handles


def _in_work_folder(root: Path, trial: Trial, claude: str, text: str) -> int:
    work = root / "work"
    work.mkdir(mode=0o700)
    recorded, handles = _write_work(work, text, trial)
    settings = root / "settings.json"
    # no hook of the session may run anything
    jobs.write_private(settings, json.dumps({"disableAllHooks": True}))
    opts, out = trial.opts, trial.out
    cmd = session_cmd(claude, work, settings, opts.model, opts.budget)
    out["reason"] = _model_session(cmd, work, out, claude)
    if out["reason"]:
        return 1
    rows, out["reason"] = read_candidates(work / "candidates.json")
    if out["reason"]:
        return 1
    out["candidates"], out["dropped"] = capture.validate(
        rows,
        text,
        [c.split("\t", 1)[1] for c in recorded if not c.startswith(PARENT_LINE)],
        handles,
        [c.split("\t", 1)[1] for c in recorded if c.startswith(PARENT_LINE)],
    )
    if opts.write:
        out["written"] = apply_all(out["candidates"], trial.transcript, trial.project)
    return 0


def _with_work_root(trial: Trial, claude: str, text: str) -> int:
    root = Path(tempfile.mkdtemp(prefix="mem-capture-"))  # mode 0700
    try:
        return _in_work_folder(root, trial, claude, text)
    finally:
        if trial.opts.keep_work:
            print(f"mem-capture: work folder kept at {root}", file=sys.stderr)
        else:
            shutil.rmtree(root, ignore_errors=True)


def _read_window(trial: Trial) -> int:
    """Extract the window and run the session on it; the exit code. Fills `trial.out`."""
    out, opts = trial.out, trial.opts
    if not trial.transcript.is_file():
        out["reason"] = f"no transcript at {trial.transcript.name}"
        return 1
    text, last = capture.extract(trial.transcript, trial.since, opts.forward)
    out["lines"] = [trial.since + 1, last]
    out["extract"] = _extract_info(text)
    info = out["extract"]
    if info["lines"]["OWNER"] < MIN_OWNER_LINES and info["chars"] < MIN_TAIL_CHARS:
        out["reason"] = "too short"
        return 0
    if not opts.claude:
        out["reason"] = NO_CLAUDE
        return 1
    return _with_work_root(trial, opts.claude, text)


def run_window(*args: Any, **kwargs: Any) -> tuple[dict, int]:
    """One window of one transcript: the result dict (also written to its `out_path`) and the exit code.
    The arguments are the fields of `Window`, in order or by name."""
    return run_window_of(Window(*args, **kwargs))


def run_window_of(opts: Window) -> tuple[dict, int]:
    """`run_window` for a ready `Window`."""
    transcript = Path(opts.transcript).expanduser()
    given = Path(opts.project or ".").expanduser().resolve()
    if opts.project is not None and not given.is_dir():
        out: dict = {"reason": f"--project is not a folder: {given.name}"}
        print(f"mem-capture: {out['reason']}", file=sys.stderr)
        return out, 2
    # an explicit --project wins over MEM_PROJECT in the caller's environment
    env = (
        {k: v for k, v in os.environ.items() if k != "MEM_PROJECT"}
        if opts.project is not None
        else os.environ
    )
    project = records.project_root(given, env) or given
    since = max(opts.since_line, 0)
    out = _blank_result(transcript.name, since, opts.model, project)
    out_path = Path(opts.out_path).expanduser()
    out["reason"] = _out_refusal(out_path, opts.allow_out_in_repo)
    if out["reason"]:
        print(f"mem-capture: {out['reason']}", file=sys.stderr)
        return out, 1
    code = _read_window(Trial(opts, transcript, project, since, out))
    return _finish(out, out_path, code, opts.quiet)


NO_CLAUDE = "no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)"
