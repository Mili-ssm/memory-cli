"""`core/platform/processes.py`: the seam is tested with fakes on every system; the real detach and tree kill run
only on Windows, where the stage 0 findings (ADR 0059) say they differ."""

import os
import signal
import subprocess
import sys
from pathlib import Path

import pytest
from memory_cli.core.platform import processes
from support.waiting import wait_until

WINDOWS = sys.platform == "win32"


def test_detached_kwargs_on_posix_is_a_new_session(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)
    assert processes.detached_kwargs() == {"start_new_session": True}


def test_detached_kwargs_on_windows_breaks_away_unless_told_not_to(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", True)
    for name, value in (
        ("CREATE_NEW_PROCESS_GROUP", 0x200),
        ("CREATE_NO_WINDOW", 0x08000000),
        ("CREATE_BREAKAWAY_FROM_JOB", 0x01000000),
    ):
        monkeypatch.setattr(subprocess, name, value, raising=False)
    assert processes.detached_kwargs() == {"creationflags": 0x200 | 0x08000000 | 0x01000000}
    assert processes.detached_kwargs(breakaway=False) == {"creationflags": 0x200 | 0x08000000}


def _fake_popen(monkeypatch, refuse_first):
    calls = []

    def popen(cmd, **kwargs):
        calls.append(kwargs)
        if refuse_first and len(calls) == 1:
            err = OSError(13, "denied")
            err.winerror = 5  # pyright: ignore[reportAttributeAccessIssue]
            raise err
        return "process"

    monkeypatch.setattr(subprocess, "Popen", popen)
    monkeypatch.setattr(processes, "detached_kwargs", lambda *, breakaway=True: {"b": breakaway})
    return calls


def test_popen_detached_retries_once_without_breakaway_when_the_job_denies_it(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", True)
    calls = _fake_popen(monkeypatch, refuse_first=True)
    assert processes.popen_detached(["x"], env={}) == "process"
    assert [c["b"] for c in calls] == [True, False]


def test_popen_detached_does_not_retry_other_errors_or_other_systems(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)
    calls = _fake_popen(monkeypatch, refuse_first=True)
    with pytest.raises(OSError):
        processes.popen_detached(["x"])
    assert len(calls) == 1


@pytest.mark.skipif(WINDOWS, reason="signal.SIGKILL does not exist on Windows")
def test_kill_tree_on_posix_kills_the_group_and_ignores_a_gone_one(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)
    seen = []
    monkeypatch.setattr(os, "killpg", lambda pid, sig: seen.append((pid, sig)), raising=False)
    process = type("P", (), {"pid": 42})()
    processes.kill_tree(process)  # pyright: ignore[reportArgumentType]

    def gone(pid, sig):
        raise ProcessLookupError

    monkeypatch.setattr(os, "killpg", gone, raising=False)
    processes.kill_tree(process)  # pyright: ignore[reportArgumentType]
    assert seen == [(42, signal.SIGKILL)]


@pytest.mark.skipif(WINDOWS, reason="signal.SIGKILL does not exist on Windows")
def test_kill_tree_on_posix_ignores_permission_errors_only_when_asked(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)

    def denied(pid, sig):
        raise PermissionError

    monkeypatch.setattr(os, "killpg", denied, raising=False)
    process = type("P", (), {"pid": 42})()
    processes.kill_tree(process)  # pyright: ignore[reportArgumentType]
    with pytest.raises(PermissionError):
        processes.kill_tree(process, ignore_permission=False)  # pyright: ignore[reportArgumentType]


def test_kill_tree_on_windows_runs_taskkill_then_kills_the_process_itself(monkeypatch, tmp_path):
    monkeypatch.setattr(processes, "WINDOWS", True)
    monkeypatch.setenv("SYSTEMROOT", "C:/Windows")
    ran = []

    def run(cmd, **kwargs):
        ran.append((cmd, kwargs["timeout"], kwargs["stdout"]))
        raise subprocess.TimeoutExpired(cmd, kwargs["timeout"])

    monkeypatch.setattr(subprocess, "run", run)
    killed = []
    process = type("P", (), {"pid": 7, "kill": lambda self: killed.append(True)})()
    monkeypatch.chdir(tmp_path)  # a planted `taskkill.exe` here must not be the one run
    (tmp_path / "taskkill.exe").write_text("x", encoding="utf-8")
    processes.kill_tree(process)  # pyright: ignore[reportArgumentType]
    system = str(Path("C:/Windows") / "System32" / "taskkill.exe")
    assert ran == [([system, "/T", "/F", "/PID", "7"], 10, subprocess.DEVNULL)]
    assert killed == [True]


def test_catchable_signals_keeps_only_defined_and_unignored_ones(monkeypatch):
    monkeypatch.setattr(processes, "_WANTED_SIGNALS", ("SIGTERM", "SIGNOPE", "SIGINT"))
    monkeypatch.setattr(
        signal, "getsignal", lambda s: signal.SIG_IGN if s == signal.SIGINT else None
    )
    assert processes.catchable_signals() == [signal.SIGTERM]


@pytest.mark.skipif(not WINDOWS, reason="creation flags and taskkill exist only on Windows")
def test_a_detached_child_outlives_its_parent_and_kill_tree_takes_its_grandchild(tmp_path: Path):
    marker = tmp_path / "pids"
    grand = "import time; time.sleep(60)"
    child = (
        "import subprocess, sys, time, pathlib;"
        f"g = subprocess.Popen([sys.executable, '-c', {grand!r}]);"
        f"pathlib.Path({str(marker)!r}).write_text(str(g.pid));"
        "time.sleep(60)"
    )
    parent = processes.popen_detached([sys.executable, "-c", child], stdout=subprocess.DEVNULL)
    wait_until(marker.exists, timeout=15, message="the child never started its grandchild")
    grandchild = int(marker.read_text())
    assert parent.poll() is None
    processes.kill_tree(parent)
    parent.wait(timeout=10)

    def gone():
        out = subprocess.run(
            ["tasklist", "/FI", f"PID eq {grandchild}"], capture_output=True, text=True, check=False
        ).stdout
        return str(grandchild) not in out

    # `taskkill /T /F` returns before a loaded runner has ended every process
    wait_until(gone, timeout=15, interval=0.5, message="the grandchild outlived kill_tree")


def test_parent_executable_reads_the_proc_link_on_linux(monkeypatch):
    monkeypatch.setattr(processes, "LINUX", True)
    monkeypatch.setattr(os, "getppid", lambda: 42)
    seen: list[str] = []
    monkeypatch.setattr(os, "readlink", lambda path: seen.append(path) or "/opt/bin/claude")
    assert processes.parent_executable() == "/opt/bin/claude"
    assert seen == ["/proc/42/exe"]


def test_parent_executable_is_none_when_the_link_is_unreadable(monkeypatch):
    monkeypatch.setattr(processes, "LINUX", True)

    def gone(path):
        raise OSError("gone")

    monkeypatch.setattr(os, "readlink", gone)
    assert processes.parent_executable() is None


def test_parent_executable_is_none_off_linux_without_reading_proc(monkeypatch):
    monkeypatch.setattr(processes, "LINUX", False)
    monkeypatch.setattr(os, "readlink", lambda path: pytest.fail("no /proc here"))
    assert processes.parent_executable() is None


def test_hand_over_execs_the_binary_on_posix(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)
    seen: list[tuple[object, list[str]]] = []
    monkeypatch.setattr(os, "execv", lambda path, argv: seen.append((path, argv)))
    binary = Path("/b/mem-settle")
    processes.hand_over(binary, ["status"])
    assert seen == [(binary, [str(binary), "status"])]


def test_hand_over_returns_when_the_binary_cannot_start_on_posix(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", False)

    def refused(path, argv):
        raise PermissionError(13, "denied")

    monkeypatch.setattr(os, "execv", refused)
    assert processes.hand_over(Path("/b/mem-settle"), []) is None


def test_hand_over_returns_when_the_binary_cannot_start_on_windows(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", True)
    handlers: list[object] = []
    monkeypatch.setattr(signal, "signal", lambda signum, handler: handlers.append(handler) or "old")

    def refused(cmd):
        raise FileNotFoundError(2, "gone")

    monkeypatch.setattr(subprocess, "call", refused)
    assert processes.hand_over(Path("b.exe"), []) is None
    assert handlers == [signal.SIG_IGN, "old"]  # Ctrl+C is given back to Python


def test_hand_over_ends_with_the_exit_code_of_the_binary_on_windows(monkeypatch):
    monkeypatch.setattr(processes, "WINDOWS", True)
    monkeypatch.setattr(signal, "signal", lambda signum, handler: None)
    monkeypatch.setattr(subprocess, "call", lambda cmd: 7)
    with pytest.raises(SystemExit) as stop:
        processes.hand_over(Path("b.exe"), ["x"])
    assert stop.value.code == 7
