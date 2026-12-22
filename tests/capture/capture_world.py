"""Helpers the capture tests share: the launchers of `mem-capture`, the state readers, the session and rollout builders."""

import datetime
import json
import os
import subprocess
import time
from pathlib import Path

import pytest
from memory_cli.capture import auto as capture_auto
from memory_cli.capture import state as capture_state
from memory_cli.core import jobs
from memory_cli.entry import capture as capture_entry
from support import process_mode
from support.capture import SPEC, hook
from support.executables import write_fake
from support.launch import dispatch_mem, mem_run, run_entry

DAY = 86400


def capture_command() -> list[str]:
    """What starts `mem-capture` as a process: the binary in `MEM_IMPL=rust`."""
    return process_mode.mem_command("mem-capture")


def env_of(w, option="true", mode="good", extra=None, project=True):
    base = {k: v for k, v in os.environ.items() if k not in {"MEM_PROJECT", capture_state.OPTION}}
    if option is not None:
        base[capture_state.OPTION] = option
    return {**base, "FAKE_MODE": mode, **(extra or {})}


def auto_process(w, trigger="session-end", stdin=None, **kw):
    """`auto` as a real `bin/mem-capture` process: the one launch check of the command (the others run in-process)."""
    cmd = [*capture_command(), "auto", "--trigger", trigger, "--claude", str(w.fake)]
    return subprocess.run(
        cmd,
        input=hook(w) if stdin is None else stdin,
        env=env_of(w, **kw),
        check=False,
        capture_output=True,
        text=True,
        timeout=120,
    )


def no_corroboration(claude):
    """Stands in for `start_corroboration`: the detached pass is checked by the tests that start it for real."""


def run_main(argv, env, stdin="", cwd=None, run_mem=mem_run):
    """`capture_entry.main(argv)` in-process, as `bin/mem-capture *argv` would run: `env` is the whole environment,
    `cwd` the working folder, `stdin` the hook JSON, the `bin/mem` calls run in-process (`run_mem`; the fake `claude`
    stays a process) and no detached pass starts."""
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(subprocess, "run", dispatch_mem(subprocess.run, run_mem))
        patch.setattr(capture_auto, "start_corroboration", no_corroboration)
        return run_entry(capture_entry.main, argv, env=env, cwd=cwd, stdin=stdin)


def auto(w, trigger="session-end", stdin=None, run_mem=mem_run, **kw):
    """The same call as `auto_process`, in-process."""
    argv = ["auto", "--trigger", trigger, "--claude", str(w.fake)]
    return run_main(argv, env_of(w, **kw), hook(w) if stdin is None else stdin, run_mem=run_mem)


def failure(w) -> str:
    line = capture_state.failure_line(w.data, time.time())
    assert line is not None
    return line


def held_lock(w) -> int:
    fd = jobs.take_run_lock(w.cdir)
    assert fd is not None
    return fd


def status(w):
    return jobs.read_json(w.cdir / "status.json")


def log_lines(w):
    path = w.cdir / "log.jsonl"
    return [json.loads(x) for x in path.read_text().splitlines()] if path.exists() else []


def offset_of(w, transcript=None):
    return capture_state.read_session(w.data, (transcript or w.transcript).stem)["offset"]


def window(w, n=1):
    return json.loads((Path(status(w)["log"]) / f"window-{n}.json").read_text())


def set_cands(w, items):
    w.cands.write_text(json.dumps(items))


def load_capture(monkeypatch, world, started, detached=False):
    """mem-capture as a module in this process, its `bin/mem` calls in-process and `mem-corroborate` replaced by a script
    that records its arguments. The detached pass starts for real only when `detached` is true (a slow test unless the command cannot start)."""
    module = capture_entry
    monkeypatch.setattr(subprocess, "run", dispatch_mem(subprocess.run))
    if not detached:
        monkeypatch.setattr(capture_auto, "start_corroboration", no_corroboration)
    fake = write_fake(
        world.tmp,
        "fake-corroborate",
        f'import sys\nopen({str(started)!r}, "a").write(" ".join(sys.argv[1:]) + "\\n")\n',
    )
    monkeypatch.setattr(capture_auto, "CORROBORATE", [str(fake)])
    for name, value in (("FAKE_MODE", "good"), (capture_state.OPTION, "true")):
        monkeypatch.setenv(name, value)
    monkeypatch.delenv("MEM_PROJECT", raising=False)
    return module


def start(module, w, monkeypatch, transcript=None, env=True):
    hook = {"transcript_path": str(transcript or w.transcript), "cwd": str(w.project)}
    done = run_entry(capture_entry.main, ["sweep", "--claude", str(w.fake)], stdin=json.dumps(hook))
    assert done.returncode == 0, done.stderr


def swept(w):
    return [x["session"] for x in log_lines(w) if x["trigger"] == "sweep"]


def _day_folder(w, days_ago=0):
    day = datetime.date.fromtimestamp(time.time() - days_ago * DAY)
    folder = w.tmp / "codex" / "sessions" / f"{day:%Y}" / f"{day:%m}" / f"{day:%d}"
    folder.mkdir(parents=True, exist_ok=True)
    return folder


def rollout(w, name, days_ago=0, age=DAY, **meta):
    """A Codex rollout in the day folder `days_ago` back, last changed `age` seconds ago."""
    where = str(meta.get("cwd", w.project))
    stamp = "2026-01-01T00:00:00.000Z"
    rows = [
        {
            "timestamp": stamp,
            "type": "session_meta",
            "payload": {"id": name, "cwd": where, "thread_source": meta.get("source", "user")},
        }
    ]
    for i, kind in enumerate(SPEC):
        role, part, text = (
            (
                "user",
                "input_text",
                f"Owner line {i} that asks for something concrete in the project.",
            )
            if kind == "O"
            else ("assistant", "output_text", f"Working on item {i}.")
        )
        rows.append({
            "timestamp": stamp,
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": role,
                "content": [{"type": part, "text": text}],
            },
        })
    path = _day_folder(w, days_ago) / f"rollout-{name}.jsonl"
    path.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    stamp_at = time.time() - age
    os.utime(path, (stamp_at, stamp_at))
    return path
