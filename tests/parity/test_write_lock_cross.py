"""The memory write lock across the two implementations (Task 12a1 of the Rust port plan).

Python's `core/write_lock.py` and the binary's `platform/write_lock.rs` must lock the same file: the state folder
`jobs.state_dir` names, from `MEM_DATA`, `XDG_STATE_HOME`, `LOCALAPPDATA`, `HOME` or, with no `HOME`, the account's
home. A lock held by one excludes a writer of the other, an unusable state folder runs unlocked in both, and
mixed writers lose no update. The hidden `mem __state-dir`, `mem __hold-write-lock` and `mem __update` are the
binary's side (`mem/src/update_records.rs`).
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
from contextlib import contextmanager
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import write_lock
from parity.records_world import Step, run_rust
from support.paths import ENGINE

if TYPE_CHECKING:
    from collections.abc import Generator
    from pathlib import Path

pytestmark = pytest.mark.slow

WINDOWS = sys.platform == "win32"
RECORD = "---\nkind: lesson\nclaim: A lock test\nobserved: 1\nstatus: active\n---\nBody.\n"
HOLDER = """import sys
from memory_cli.core import write_lock
with write_lock.held():
    print("held", flush=True)
    sys.stdin.readline()
"""
CONTENDER = """import sys
from memory_cli.core import write_lock
try:
    with write_lock.held(wait=0.3):
        print("ran")
except write_lock.BusyError:
    print("busy")
"""
STATE = "from memory_cli.core import jobs\nprint(jobs.state_dir())"
WORKER = """import sys
from pathlib import Path
from memory_cli.core import write_lock
from memory_cli.memories import parse, write
import datetime
path = Path(sys.argv[1])
for _ in range(int(sys.argv[2])):
    with write_lock.held(wait=30):
        memory = parse._parse(path, "global")
        write.update(memory, datetime.date(2026, 12, 6), observed=memory.observed + 1)
"""
# The variables the resolution reads; each combination sets some and the rest are dropped.
COMBINATIONS = {
    "mem-data": lambda base: {"MEM_DATA": str(base / "data")},
    "xdg-state": lambda base: {"XDG_STATE_HOME": str(base / "xdg")},
    "home": lambda base: {"HOME": str(base / "home"), "USERPROFILE": str(base / "home")},
    "local-app-data": lambda base: {"LOCALAPPDATA": str(base / "local")},
    # a relative folder is resolved against the working directory, which every process of a test shares
    "relative-mem-data": lambda _base: {"MEM_DATA": "relative-data"},
    "relative-xdg-state": lambda _base: {"XDG_STATE_HOME": "relative-xdg"},
}
if WINDOWS:
    del COMBINATIONS["xdg-state"]  # the Windows rules put `LOCALAPPDATA` first for a plain machine
    del COMBINATIONS["relative-xdg-state"]
    # `LOCALAPPDATA` unset: the home is `HOMEDRIVE` + `HOMEPATH`
    COMBINATIONS["home-drive-and-path"] = lambda base: dict(
        zip(("HOMEDRIVE", "HOMEPATH"), os.path.splitdrive(str(base / "home")), strict=True)
    )
    # `os.environ` upper-cases its keys on Windows, so a variable in any case is the same one
    COMBINATIONS["mixed-case-local-app-data"] = lambda base: {"LocalAppData": str(base / "local")}
DROPPED = (
    "MEM_DATA",
    "XDG_STATE_HOME",
    "LOCALAPPDATA",
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
)


def environment(extra: dict[str, str]) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_") and k not in DROPPED}
    env["PYTHONPATH"] = str(ENGINE)
    env["PYTHONUTF8"] = "1"
    return env | extra


def python(
    code: str, env: dict[str, str], *args: str, cwd: Path | None = None
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-c", code, *args],
        capture_output=True,
        text=True,
        env=env,
        check=False,
        timeout=60,
        cwd=cwd,
    )


@contextmanager
def holding(command: list[str], env: dict[str, str], cwd: Path) -> Generator[None]:
    """A process that holds the write lock until the block ends."""
    held = subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env, cwd=cwd
    )
    try:
        assert held.stdout is not None
        assert held.stdout.readline().strip() == "held"
        yield
    finally:
        assert held.stdin is not None
        held.stdin.write("\n")
        held.stdin.close()
        held.wait(timeout=30)


@pytest.fixture
def record(tmp_path) -> Path:
    path = tmp_path / "records" / "m.md"
    path.parent.mkdir()
    path.write_bytes(RECORD.encode())
    return path


@pytest.mark.parametrize("combination", COMBINATIONS)
def test_both_implementations_name_the_same_state_folder(combination, mem_binary, tmp_path):
    env = environment(COMBINATIONS[combination](tmp_path))
    rust = subprocess.run(
        [str(mem_binary), "__state-dir"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
        cwd=tmp_path,
    )
    folder = python(STATE, env, cwd=tmp_path).stdout.strip()
    assert folder
    assert rust.stdout.strip() == folder


@pytest.mark.skipif(WINDOWS, reason="Windows has no HOME-less account lookup the test can pin")
def test_without_home_both_take_the_home_of_the_account(mem_binary):
    env = environment({})
    rust = subprocess.run(
        [str(mem_binary), "__state-dir"], capture_output=True, text=True, env=env, check=False
    )
    python_folder = python(STATE, env).stdout.strip()
    assert python_folder.endswith("/.local/state/agent-memory")
    assert rust.stdout.strip() == python_folder


@pytest.mark.parametrize("combination", COMBINATIONS)
def test_a_lock_held_by_python_excludes_a_rust_writer(combination, mem_binary, tmp_path, record):
    env = environment(COMBINATIONS[combination](tmp_path))
    with holding([sys.executable, "-c", HOLDER], env, tmp_path):
        busy = subprocess.run(
            [str(mem_binary), "__update", str(record)],
            input=json.dumps([{"today": "2026-12-06", "changes": [["observed", ["int", "2"]]]}]),
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=60,
            cwd=tmp_path,
        )
        assert busy.returncode == write_lock.BUSY_EXIT, busy.stderr
        assert "another mem command is writing memories" in busy.stderr
        assert record.read_bytes() == RECORD.encode()
    done = subprocess.run(
        [str(mem_binary), "__update", str(record)],
        input=json.dumps([{"today": "2026-12-06", "changes": [["observed", ["int", "2"]]]}]),
        capture_output=True,
        text=True,
        env=env,
        check=False,
        timeout=60,
        cwd=tmp_path,
    )
    assert done.returncode == 0, done.stderr
    assert "observed: 2" in record.read_text(encoding="utf-8")


@pytest.mark.parametrize("combination", COMBINATIONS)
def test_a_lock_held_by_rust_excludes_a_python_writer(combination, mem_binary, tmp_path):
    env = environment(COMBINATIONS[combination](tmp_path))
    with holding([str(mem_binary), "__hold-write-lock"], env, tmp_path):
        assert python(CONTENDER, env, cwd=tmp_path).stdout.strip() == "busy"
    assert python(CONTENDER, env, cwd=tmp_path).stdout.strip() == "ran"


@pytest.mark.skipif(not WINDOWS, reason="only a Windows account can lack every home variable")
def test_with_no_home_at_all_python_crashes_and_rust_writes_nothing(mem_binary, tmp_path, record):
    """`Path.home()` raises `RuntimeError` outside the "unusable folder" handling: the port must not write there."""
    env = environment({})
    crashed = python(CONTENDER, env)
    assert crashed.returncode != 0
    assert "RuntimeError" in crashed.stderr
    refused = subprocess.run(
        [str(mem_binary), "__update", str(record)],
        input=json.dumps([{"today": "2026-12-06", "changes": [["observed", ["int", "2"]]]}]),
        capture_output=True,
        text=True,
        env=env,
        check=False,
        timeout=60,
    )
    assert refused.returncode == 3, refused.stderr
    assert record.read_bytes() == RECORD.encode()
    holder = subprocess.run(
        [str(mem_binary), "__hold-write-lock"],
        input="\n",
        capture_output=True,
        text=True,
        env=env,
        check=False,
        timeout=60,
    )
    assert holder.returncode == 3, holder.stderr
    assert "held" not in holder.stdout


def test_an_unusable_state_folder_runs_unlocked_in_both(mem_binary, tmp_path, record):
    blocker = tmp_path / "blocker"
    blocker.write_text("a file, so nothing can be made below it", encoding="utf-8")
    env = environment({"MEM_DATA": str(blocker / "state")})
    assert python(CONTENDER, env).stdout.strip() == "ran"
    done = run_rust(mem_binary, record, [Step({"observed": 2})], blocker / "state")
    assert done.returncode == 0, done.stderr.decode()
    assert "observed: 2" in record.read_text(encoding="utf-8")


def rust_bumps(mem_binary: Path, record: Path, env: dict[str, str], rounds: int) -> list[str]:
    """Raise `observed` `rounds` times through the binary; what went wrong, by exit code."""
    step = json.dumps([{"today": "2026-12-06", "bump": "observed", "changes": []}])
    failures = []
    for _ in range(rounds):
        done = bump_until_free(mem_binary, record, env, step)
        if done.returncode != 0:
            failures.append(f"{done.returncode}: {done.stderr}")
    return failures


def bump_until_free(
    mem_binary: Path, record: Path, env: dict[str, str], step: str
) -> subprocess.CompletedProcess[str]:
    """One bump, run again while the lock stays busy past the binary's 2 s wait (exit 6 writes nothing): the Python
    workers wait 30 s, and on a loaded runner four writers can hold the lock longer than 2 s between them."""

    def bump() -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(mem_binary), "__update", str(record)],
            input=step,
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=120,
        )

    done = bump()
    for _ in range(14):
        if done.returncode != write_lock.BUSY_EXIT:
            break
        done = bump()
    return done
    return done


def test_python_and_rust_writers_together_lose_no_update(mem_binary, tmp_path, record):
    env = environment({"MEM_DATA": str(tmp_path / "data")})
    rounds, python_workers, rust_workers = 12, 2, 2
    failures: list[str] = []
    threads = [
        threading.Thread(
            target=lambda: failures.extend(rust_bumps(mem_binary, record, env, rounds))
        )
        for _ in range(rust_workers)
    ]
    children = [
        subprocess.Popen([sys.executable, "-c", WORKER, str(record), str(rounds)], env=env)
        for _ in range(python_workers)
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert all(child.wait(timeout=120) == 0 for child in children)
    assert not failures
    total = 1 + rounds * (python_workers + rust_workers)
    assert f"observed: {total}\n" in record.read_text(encoding="utf-8")
