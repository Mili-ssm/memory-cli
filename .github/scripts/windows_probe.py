"""Measure Windows start time and detached-process survival; print markdown.

Runs on GitHub `windows-latest` (task 0a of the native Windows port plan).
Stdlib only. On other platforms it prints a note and exits 0.
"""

from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import tempfile
import time
from ctypes import wintypes
from pathlib import Path

RUNS = 20
START_TIMEOUT_S = 60
SLEEP_S = 3
WAIT_S = 5

CREATE_NEW_PROCESS_GROUP = 0x00000200
CREATE_NO_WINDOW = 0x08000000
CREATE_BREAKAWAY_FROM_JOB = 0x01000000

LIMIT_BREAKAWAY_OK = 0x00000800
LIMIT_SILENT_BREAKAWAY_OK = 0x00001000
LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
EXTENDED_LIMIT_INFORMATION_CLASS = 9

# Parent: waits for "go" on stdin (so the probe can assign it to the job first),
# spawns the grandchild with the given flags, reports, then stays alive until killed.
PARENT_CODE = """
import subprocess, sys, time
flags, marker = int(sys.argv[1]), sys.argv[2]
sys.stdin.readline()
child = "import time,sys;time.sleep(SLEEP);open(sys.argv[1],'w').write('x')"
try:
    subprocess.Popen(
        [sys.executable, "-c", child, marker],
        creationflags=flags,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        close_fds=True,
    )
    print("spawned", flush=True)
except Exception as exc:
    print("spawn-error: " + repr(exc), flush=True)
time.sleep(60)
""".replace("SLEEP", str(SLEEP_S))


def table(headers: list[str], rows: list[list[str]]) -> str:
    lines = ["| " + " | ".join(headers) + " |", "|" + "---|" * len(headers)]
    lines += ["| " + " | ".join(r) + " |" for r in rows]
    return "\n".join(lines)


def percentile(values: list[float], pct: float) -> float:
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, round(pct / 100 * (len(ordered) - 1))))
    return ordered[index]


def time_command(args: list[str]) -> tuple[list[float], int | None, str]:
    """Return durations in ms, last exit code and last stderr line."""
    durations: list[float] = []
    code: int | None = None
    last_err = ""
    for _ in range(RUNS):
        start = time.perf_counter()
        try:
            done = subprocess.run(
                args,
                capture_output=True,
                text=True,
                timeout=START_TIMEOUT_S,
                env=os.environ,
                check=False,
            )
        except (OSError, subprocess.SubprocessError) as exc:
            last_err = f"{type(exc).__name__}: {exc}"
            code = None
            break
        durations.append((time.perf_counter() - start) * 1000)
        code = done.returncode
        lines = done.stderr.strip().splitlines()
        last_err = lines[-1] if lines else ""
    return durations, code, last_err


def start_row(name: str, durations: list[float], code: int | None, err: str) -> list[str]:
    err = err.replace("|", "/")[:200]
    if not durations:
        return [name, "-", "-", "-", str(code), err]
    cold, p50, p95 = durations[0], percentile(durations, 50), percentile(durations, 95)
    return [name, f"{cold:.0f}", f"{p50:.0f}", f"{p95:.0f}", str(code), err]


def start_time_section() -> str:
    cases = [
        ("python -c pass", [sys.executable, "-c", "pass"]),
        ("python -c 'import memory_cli'", [sys.executable, "-c", "import memory_cli"]),
        ("python -m memory_cli protocol", [sys.executable, "-m", "memory_cli", "protocol"]),
    ]
    rows = [start_row(name, *time_command(args)) for name, args in cases]
    head = f"## Start time ({RUNS} runs, ms)\n\n"
    return head + table(["command", "cold", "p50", "p95", "exit", "last stderr line"], rows)


class BasicLimit(ctypes.Structure):
    _fields_ = [  # pyright: ignore[reportUnannotatedClassAttribute]
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", wintypes.DWORD),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", wintypes.DWORD),
        ("Affinity", ctypes.c_size_t),
        ("PriorityClass", wintypes.DWORD),
        ("SchedulingClass", wintypes.DWORD),
    ]


class IoCounters(ctypes.Structure):
    _fields_ = [  # pyright: ignore[reportUnannotatedClassAttribute]
        (name, ctypes.c_uint64)
        for name in (
            "ReadOperationCount",
            "WriteOperationCount",
            "OtherOperationCount",
            "ReadTransferCount",
            "WriteTransferCount",
            "OtherTransferCount",
        )
    ]


class ExtendedLimit(ctypes.Structure):
    _fields_ = [  # pyright: ignore[reportUnannotatedClassAttribute]
        ("BasicLimitInformation", BasicLimit),
        ("IoInfo", IoCounters),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


def load_kernel32() -> ctypes.WinDLL:
    if sys.platform != "win32":
        raise OSError("Windows only")
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateJobObjectW.restype = wintypes.HANDLE
    k.CreateJobObjectW.argtypes = [wintypes.LPVOID, wintypes.LPCWSTR]
    k.SetInformationJobObject.restype = wintypes.BOOL
    k.SetInformationJobObject.argtypes = [
        wintypes.HANDLE,
        ctypes.c_int,
        wintypes.LPVOID,
        wintypes.DWORD,
    ]
    k.AssignProcessToJobObject.restype = wintypes.BOOL
    k.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    k.CloseHandle.restype = wintypes.BOOL
    k.CloseHandle.argtypes = [wintypes.HANDLE]
    k.IsProcessInJob.restype = wintypes.BOOL
    k.IsProcessInJob.argtypes = [
        wintypes.HANDLE,
        wintypes.HANDLE,
        ctypes.POINTER(wintypes.BOOL),
    ]
    k.GetCurrentProcess.restype = wintypes.HANDLE
    k.GetCurrentProcess.argtypes = []
    return k


def last_error() -> str:
    return f"error {ctypes.get_last_error()}"  # pyright: ignore[reportAttributeAccessIssue]


def in_job(k: ctypes.WinDLL) -> str:
    result = wintypes.BOOL(0)
    if not k.IsProcessInJob(k.GetCurrentProcess(), None, ctypes.byref(result)):
        return f"IsProcessInJob failed ({last_error()})"
    return "yes" if result.value else "no"


def create_job(k: ctypes.WinDLL, job_flags: int) -> int:
    """Create a kill-on-close job with extra limit flags; raise OSError on failure."""
    job = k.CreateJobObjectW(None, None)
    if not job:
        raise OSError(f"CreateJobObjectW failed ({last_error()})")
    info = ExtendedLimit()
    info.BasicLimitInformation.LimitFlags = LIMIT_KILL_ON_JOB_CLOSE | job_flags
    ok = k.SetInformationJobObject(
        job, EXTENDED_LIMIT_INFORMATION_CLASS, ctypes.byref(info), ctypes.sizeof(info)
    )
    if not ok:
        error = last_error()
        k.CloseHandle(job)
        raise OSError(f"SetInformationJobObject failed ({error})")
    return job


def drive_parent(k: ctypes.WinDLL, job: int, parent: subprocess.Popen[str]) -> str:
    """Assign the parent to the job, let it spawn, close the job; return its report."""
    handle = int(parent._handle)  # Popen exposes no public handle
    if not k.AssignProcessToJobObject(job, handle):
        raise OSError(f"AssignProcessToJobObject failed ({last_error()})")
    if parent.stdin is None or parent.stdout is None:
        raise OSError("parent pipes missing")
    parent.stdin.write("go\n")
    parent.stdin.flush()
    return parent.stdout.readline().strip() or "no report"


def run_case(k: ctypes.WinDLL, parent_flags: int, job_flags: int, marker: Path) -> str:
    job = create_job(k, job_flags)
    parent = subprocess.Popen(
        [sys.executable, "-c", PARENT_CODE, str(parent_flags), str(marker)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    try:
        spawn = drive_parent(k, job, parent)
        k.CloseHandle(job)
        job = 0
        time.sleep(SLEEP_S + WAIT_S)
        return f"{spawn}; marker written: {'yes' if marker.exists() else 'no'}"
    finally:
        parent.kill()
        parent.wait(timeout=10)
        if job:
            k.CloseHandle(job)


def survival_section() -> str:
    k = load_kernel32()
    detached = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
    breakaway = detached | CREATE_BREAKAWAY_FROM_JOB
    cases = [
        ("a: detached flags, no breakaway permission", detached, 0),
        ("b: CREATE_BREAKAWAY_FROM_JOB, job BREAKAWAY_OK", breakaway, LIMIT_BREAKAWAY_OK),
        ("c: CREATE_BREAKAWAY_FROM_JOB, job without BREAKAWAY_OK", breakaway, 0),
        ("d: plain flags, job SILENT_BREAKAWAY_OK", 0, LIMIT_SILENT_BREAKAWAY_OK),
    ]
    rows: list[list[str]] = []
    with tempfile.TemporaryDirectory(prefix="winprobe-") as tmp:
        for index, (name, flags, job_flags) in enumerate(cases):
            marker = Path(tmp) / f"marker-{index}.txt"
            try:
                outcome = run_case(k, flags, job_flags, marker)
            except (OSError, subprocess.SubprocessError, ValueError) as exc:
                outcome = f"probe error: {exc!r}"
            rows.append([name, outcome.replace("|", "/")])
    head = "## Detached survival after job close\n\n"
    head += f"Probe process already in a job: {in_job(k)}\n\n"
    return head + table(["case", "result"], rows)


def main() -> int:
    if sys.platform != "win32":
        print("windows_probe: not Windows, nothing to measure.")
        return 0
    print("# Windows probe\n")
    print(f"Python {sys.version.split()[0]}, {sys.platform}\n")
    for section in (start_time_section, survival_section):
        try:
            print(section() + "\n")
        except (OSError, subprocess.SubprocessError, ValueError) as exc:
            print(f"## {section.__name__}\n\nerror: {exc!r}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
