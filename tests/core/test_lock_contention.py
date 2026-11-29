"""Concurrent `mem` processes on one store: they never hold a lock together and no write is lost.

Every process starts through `resources.mem_command()` as the engine starts its own children; the lock under test is
the store's commit lock (`.git/mem-commit.lock`, taken by `mem history commit`) and the jobs' run lock."""

import os
import shlex
import subprocess
import sys
import time
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.core import jobs, resources, store_git

pytestmark = pytest.mark.slow

WORKERS = 6
ROUNDS = 3
SECONDS = 120
HOLD_PROBE_SECONDS = 1.5
MEM = shlex.join(resources.mem_command())

HOLDER = """import fcntl, os, sys
fd = os.open(sys.argv[1], os.O_RDWR | os.O_CREAT, 0o644)
fcntl.flock(fd, fcntl.LOCK_EX)
print("held", flush=True)
sys.stdin.readline()
"""
# Takes the run lock of `argv[1]` `ROUNDS` times, appending `enter PID` and `exit PID` to `argv[2]` while it holds it.
CONTENDER = """import os, sys, time
from memory_cli.core import jobs
folder, trace = sys.argv[1], sys.argv[2]
for _ in range(int(sys.argv[3])):
    while (fd := jobs.take_run_lock(__import__("pathlib").Path(folder))) is None:
        time.sleep(0.005)
    with open(trace, "a") as t:
        t.write(f"enter {os.getpid()}\\n")
    time.sleep(0.02)
    with open(trace, "a") as t:
        t.write(f"exit {os.getpid()}\\n")
    os.close(fd)
"""


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch, tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    (tmp_path / "gitconfig").write_text("", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", str(tmp_path / "gitconfig"))
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", os.devnull)


@pytest.fixture
def store(tmp_path) -> Path:
    folder = tmp_path / "store"
    assert mem.main(["init", str(folder)]) == 0
    store_git.init(folder)
    return folder


def _git(store: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(store), *args], capture_output=True, text=True, check=True, timeout=60
    )
    return done.stdout


def _finish(procs: list[subprocess.Popen[str]]) -> None:
    for proc in procs:
        out, err = proc.communicate(timeout=SECONDS)
        assert proc.returncode == 0, (out, err)


def test_concurrent_remember_and_commit_lose_no_write(store):
    """Each process records a memory then commits the store: all in flight at once."""
    root = shlex.quote(str(store))

    def script(n: int) -> str:
        remember = f"{MEM} --root {root} remember --global --kind decision"
        commit = f"{MEM} --root {root} history commit -m 'worker {n}'"
        return f"{remember} --claim 'Worker {n} keeps its own decision.' && {commit}"

    procs = [
        subprocess.Popen(
            ["sh", "-c", script(n)],
            env=resources.child_env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        for n in range(WORKERS)
    ]
    _finish(procs)
    tracked = _git(store, "ls-files", "memories").split()
    assert len(tracked) == WORKERS, tracked
    for n in range(WORKERS):
        assert f"memories/worker-{n}-keeps-its-own-decision.md" in tracked
    assert not _git(store, "status", "--porcelain")
    assert not _git(store, "rev-list", "--merges", "HEAD").split()  # one linear history
    assert not _git(store, "fsck", "--no-progress").strip().replace("Checking connectivity", "")
    checked = subprocess.run(
        [*resources.mem_command(), "--root", str(store), "check"],
        env=resources.child_env(),
        capture_output=True,
        text=True,
        check=False,
        timeout=SECONDS,
    )
    assert checked.returncode == 0, checked.stdout + checked.stderr


def test_the_run_lock_is_never_held_by_two_processes_at_once(tmp_path):
    folder, trace = tmp_path / "job", tmp_path / "trace"
    prefix = resources.mem_command()[
        :2
    ]  # the interpreter of the engine, isolated like its children
    procs = [
        subprocess.Popen(
            [*prefix, "-c", CONTENDER, str(folder), str(trace), str(ROUNDS)],
            env=resources.child_env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        for _ in range(WORKERS)
    ]
    _finish(procs)
    events = [line.split() for line in trace.read_text().splitlines()]
    assert (
        len(events) == 2 * WORKERS * ROUNDS
    )  # every round of every process got the lock: none starved
    for i in range(0, len(events), 2):  # `enter` is always followed by the same process's `exit`
        assert [events[i][0], events[i + 1][0]] == ["enter", "exit"]
        assert events[i][1] == events[i + 1][1], events
    assert not jobs.lock_held(folder)


def _hold(path: Path) -> subprocess.Popen[str]:
    holder = subprocess.Popen(
        [sys.executable, "-c", HOLDER, str(path)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )
    assert holder.stdout is not None and holder.stdout.readline().strip() == "held"
    return holder


def _release(holder: subprocess.Popen[str]) -> None:
    assert holder.stdin is not None
    holder.stdin.write("\n")
    holder.stdin.flush()
    holder.wait(timeout=30)


def test_a_commit_waits_for_the_process_that_holds_the_commit_lock(store):
    (store / "memories" / "waits.md").write_text("waits\n", encoding="utf-8")
    holder = _hold(store / ".git" / store_git.LOCK_NAME)
    try:
        waiting = subprocess.Popen(
            [*resources.mem_command(), "--root", str(store), "history", "commit", "-m", "waits"],
            env=resources.child_env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        time.sleep(HOLD_PROBE_SECONDS)
        assert waiting.poll() is None, "the commit ran while another process held the lock"
        assert "waits" not in _git(store, "log", "--format=%s")
    finally:
        _release(holder)
    out, err = waiting.communicate(timeout=SECONDS)
    assert waiting.returncode == 0, (out, err)
    assert "waits" in _git(store, "log", "--format=%s").splitlines()
    assert not _git(store, "status", "--porcelain")


def test_a_second_run_lock_is_refused_while_another_process_holds_it(tmp_path):
    folder = tmp_path / "job"
    folder.mkdir(mode=0o700)
    holder = _hold(folder / jobs.LOCK_NAME)
    try:
        assert jobs.take_run_lock(folder) is None
        assert jobs.lock_held(folder)
    finally:
        _release(holder)
    fd = jobs.take_run_lock(folder)
    assert fd is not None
    os.close(fd)
    assert not jobs.lock_held(folder)
