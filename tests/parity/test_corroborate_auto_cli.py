"""`mem-corroborate auto`: what a hook starts, Python against the Rust binary, and what only the binary is held to.

The worlds are those of the `run` cases (`test_corroborate_run_cli.py`). On an interrupt the binary stops the passes
that are left and exits 130; Python swallows the interrupt and goes on, so those cases run the binary alone."""

from __future__ import annotations

import datetime
import os
import shutil
import signal
import subprocess
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.memories import records
from parity import driver_world as dw
from parity.test_corroborate_run_cli import (
    ENTRY,
    GLOBAL,
    TWIN,
    TWINS,
    answers,
    both,
    told,
    world,
)
from parity.write_cli_world import write_launcher
from support import driver_install, process_mode
from support.executables import WINDOWS

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
ON = {OPTION: "true"}
EVERY_PASS = {
    **ON,
    "CLAUDE_PLUGIN_OPTION_AUTO_REWORD": "true",
    "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "digest",
}
ENVS = {
    "the option off": {OPTION: "TRUE"},
    "run and fill": ON,
    "every pass": EVERY_PASS,
    "loaded rules off": {**EVERY_PASS, "CLAUDE_PLUGIN_OPTION_LOADED_RULES": "false"},
    "loaded rules off by the variable": {**EVERY_PASS, "MEM_LOADED_RULES": "off"},
}
posix = pytest.mark.skipif(WINDOWS, reason="signals to a child are POSIX")


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("corroborate-auto-install"), (ENTRY,))


@pytest.mark.parametrize("options", ENVS.values(), ids=ENVS)
def test_auto_runs_the_passes_its_options_ask(tmp_path, tools, options):
    def scenario(w: dw.World) -> list:
        # the sessions after the two of the run write no file: the passes that ask end as failed sessions
        w.fake.plan(*answers(TWINS), *[{}] * 4)
        return [told(w, w.run("auto", env=options))]

    (done,), shot = both(tmp_path, tools, TWIN | GLOBAL, scenario)
    assert done == (0, "", False)
    assert bool(shot["state"]) == (options[OPTION] == "true")


def seed_digest(w: dw.World) -> None:
    """Global lessons with a short form and a topic: nothing for the fill, something for the digest."""
    for claim, short in (
        ("Pin the toolchain before a release build.", "Pin it before a release."),
        ("Read the whole failing output before a change.", "Read it all first."),
    ):
        made = records.write_memory(
            w.store,
            "global",
            kind="lesson",
            claim=claim,
            body="b\n",
            today=datetime.date.today(),
            origin="transcript",
            reach="general",
            weight="light",
            topic="briefing",
            sources=["session s5 project aaaaaaaaaaaa", "session s6 project bbbbbbbbbbbb"],
        )
        records.update(made, datetime.date.today(), short=short, short_by="model", triage=None)


LONE = {"p1/.memory/one.md": TWIN["p1/.memory/keep.md"]}
# where the signal lands: the files of the world, the sessions that end before it, the passes the log then shows
STOPS = {
    "in the run": (TWIN, [], []),
    "in the fill": (LONE, [], ["run"]),
    "in the digest": ({}, [{"write": {"groups.json": '{"groups": []}'}}], ["run", "fill"]),
}


@posix
@pytest.mark.parametrize("stop", STOPS)
def test_an_interrupt_stops_the_passes_that_are_left(tmp_path, tools, stop):
    files, before, logged = STOPS[stop]
    w = world(tmp_path / "w", "rs", tools, files)
    if stop == "in the digest":
        seed_digest(w)
    pid_file = w.root / "session.pid"
    py = f"import time\nopen({str(pid_file)!r}, 'w').write(str(os.getpid()))\ntime.sleep(60)"
    w.fake.plan(*before, {"py": py})
    w.env.update(EVERY_PASS)

    def session_pid() -> int:
        return int(pid_file.read_text(encoding="utf-8") or 0) if pid_file.exists() else 0

    ended, cleanup = dw.signal_run(w, ("auto",), signal.SIGINT, session_pid)
    try:
        assert ended.session_gone and ended.code == 128 + signal.SIGINT
        assert not locks.is_held(w.state / "run.lock")
        log = w.state / "log.jsonl"
        lines = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
        found = ["fill" if '"fill"' in x else "digest" if '"digest"' in x else "run" for x in lines]
        assert found == logged
        assert not (w.root / "data" / "rules-digest.json").exists()
    finally:
        assert not cleanup()


def test_a_hooks_start_reaches_rust_and_its_killed_tree_frees_the_lock(tmp_path, tools):
    """A hook starts `python -m memory_cli --bin mem-corroborate`: the binary beside that interpreter answers, and
    on Windows, where the interpreter waits for it, killing the tree leaves no holder of the lock."""
    w = world(tmp_path / "w", "rs", tools, TWIN)
    root = w.root / "install"
    log = w.root / "python-starts.log"
    scripts = driver_install.create(root, log)
    driver_install.forbid_python_entry(root, "corroborate")
    if not WINDOWS:
        write_launcher(scripts / "mem-py", f"#!{scripts / 'python'}\n")
    for name in ("mem", ENTRY):
        shutil.copy2(tools.binary(name), scripts / tools.binary(name).name)
    args = ["-P", "-m", "memory_cli", "--bin", ENTRY, "auto"]
    env = {k: v for k, v in w.env.items() if k not in {"PYTHONPATH", "MEM_TEST_START_LOG"}}
    pid_file = w.root / "session.pid"
    py = f"import time\nopen({str(pid_file)!r}, 'w').write(str(os.getpid()))\ntime.sleep(60)"
    w.fake.plan({"py": py})
    hook = subprocess.Popen(
        [str(driver_install.python_in(scripts)), *args],
        env={**env, **ON},
        cwd=w.root,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=not WINDOWS,
    )
    try:
        dw.wait_for(lambda: pid_file.exists() and pid_file.read_text(), "the session to start")
    finally:
        process_mode._kill_tree(hook)  # pyright: ignore[reportPrivateUsage]
        hook.wait(timeout=dw.BOUND)
        # POSIX: a session in a group of its own outlives the tree
        if not WINDOWS and pid_file.exists() and dw.alive(int(pid_file.read_text())):
            os.kill(int(pid_file.read_text()), signal.SIGKILL)
    drivers = [start for start in driver_install.starts(log) if ENTRY in start[1]]
    assert drivers == [("", args)], "a Python driver ran"
    lock = jobs.take_run_lock(w.state)
    assert lock is not None, "the killed tree still holds the run lock"
    locks.release(lock)
