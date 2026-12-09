"""Differential test of the native `mem-settle status` and `ack` against the Python entry (Task 14 R2).

Each case writes the same status file into two data folders, runs Python's entry (`MEM_IMPL=python` through the same
route) on one and the Rust binary on the other, then compares exit code, stdout, stderr and the whole settle state
folder (listing, bytes, POSIX modes) afterwards. The native cases run a lone copy of the binary (no `mem-py` or
`python` beside it), so an unexpected deferral fails. `mem-settle run` always defers for now (it ships later with its
own parity world): here it only has to defer before writing anything.
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import time
import zoneinfo
from pathlib import Path

import pytest
from memory_cli.core import resources
from memory_cli.settle import state as settle_state
from support import process_mode
from support.isolation import child_basics

pytestmark = pytest.mark.slow

LONG_AGO = 1_700_000_000
STATUSES = {
    "none": None,
    "ok": {
        "state": "ok",
        "started": LONG_AGO,
        "finished": LONG_AGO + 5,
        "cost": 0.0123456,
        "tokens": 0,
        "runner": "claude",
        "reason": "",
        "pairs": 2,
        "summary": "1 applied",
        "log": "/some/log.txt",
    },
    "failed": {
        "state": "failed",
        "started": LONG_AGO,
        "finished": LONG_AGO + 9,
        "cost": 1e-05,
        "pairs": 1,
        "reason": "cost 0.30 USD is over the budget 0.25",
        "summary": "",
        "log": "/l.txt",
        "failure": {"at": LONG_AGO + 9.5, "reason": "cost over", "log": "/l.txt"},
    },
    "stale-running": {
        "state": "running",
        "started": LONG_AGO,
        "finished": None,
        "cost": 0.0,
        "log": "/r.txt",
    },
    "never": {"state": "ok", "cost": 0, "pairs": 0},
    "text-state-number": {
        "state": 7,
        "started": True,
        "pairs": 3.5,
        "summary": 12,
        "reason": "x\ty",
        "log": "",
    },
}
LEFT_TO_PYTHON = {
    "list-state": {"state": ["a"], "started": LONG_AGO},
    "text-time": {"state": "ok", "started": "soon"},
    "time-out-of-range": {"state": "ok", "started": 1e18},
}
POSIX_ZONES = pytest.mark.skipif(
    not hasattr(time, "tzset"), reason="the zone of a process is set by TZ only on POSIX"
)
ZONES = ["UTC", "Pacific/Kiritimati", "Pacific/Pago_Pago"]


@pytest.fixture(scope="module")
def binary(tmp_path_factory) -> Path:
    try:
        built = process_mode._build_rust_binaries()["mem-settle"]
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary is not available: {exc}")
    folder = tmp_path_factory.mktemp("settle-lone")
    return folder / Path(shutil.copy2(built, folder / built.name)).name


def world(root: Path, status: dict | None, zone: str = "UTC") -> tuple[Path, Path, dict[str, str]]:
    """(store, status file, environment) with `status` written for the store."""
    store = root.parent / "store"
    store.mkdir(parents=True, exist_ok=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    data = root / "data"
    folder = settle_state.settle_dir(data, store)
    file = folder / "status.json"
    if status is not None:
        folder.mkdir(parents=True)
        file.write_text(json.dumps(status), encoding="utf-8", newline="\n")
    env = {
        **child_basics(),
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(root),
        "MEM_DATA": str(data),
        "XDG_CONFIG_HOME": str(root / "cfg"),
        "TZ": zone,
    }
    return store, file, env


def snapshot(folder: Path) -> dict[str, tuple[str, bytes | None, int | None]]:
    """Every entry under `folder`: kind, bytes and (POSIX) permission bits, by relative path."""
    out: dict[str, tuple[str, bytes | None, int | None]] = {}
    if not folder.exists():
        return out
    for path in [folder, *sorted(folder.rglob("*"))]:
        mode = stat.S_IMODE(path.lstat().st_mode) if os.name == "posix" else None
        kind = "dir" if path.is_dir() else "file"
        out[path.relative_to(folder).as_posix()] = (
            kind,
            path.read_bytes() if kind == "file" else None,
            mode,
        )
    return out


def sequence(tmp_path: Path, binary: Path, status: dict | None, *commands: str, zone: str = "UTC"):
    """The outcomes of Python's entry and of the binary on two identical worlds, `commands` run one after another
    on the same world: each one's (exit code, stdout, stderr), then the whole settle state folder."""
    out = []
    for name, command, extra in (
        ("py", resources.mem_command("mem-settle"), {"MEM_IMPL": "python"}),
        ("rs", [str(binary)], {}),
    ):
        store, file, env = world(tmp_path / name, status, zone)
        runs = []
        for each in commands:
            done = subprocess.run(
                [*command, each, "--store", str(store)],
                env={**env, **extra},
                capture_output=True,
                text=True,
                check=False,
                timeout=120,
            )
            runs.append((done.returncode, done.stdout, done.stderr))
        out.append((runs, snapshot(file.parent)))
    return out


@POSIX_ZONES
@pytest.mark.parametrize("zone", ZONES)
@pytest.mark.parametrize("name", STATUSES)
@pytest.mark.parametrize("command", ["status", "ack"])
def test_status_and_ack_match_python(tmp_path, binary, name, command, zone):
    try:
        zoneinfo.ZoneInfo(zone)
    except zoneinfo.ZoneInfoNotFoundError:
        pytest.skip("no time zone database")
    python, rust = sequence(tmp_path, binary, STATUSES[name], command, zone=zone)
    assert rust == python


@pytest.mark.parametrize("name", ["failed", "stale-running", "ok", "none"])
def test_status_after_ack_matches_python(tmp_path, binary, name):
    python, rust = sequence(tmp_path, binary, STATUSES[name], "status", "ack", "status", "ack")
    assert rust == python


def test_a_recent_running_status_is_left_running_by_ack(tmp_path, binary):
    started = (
        time.time() - 30
    )  # well inside the hour after which a `running` status counts as killed
    status = {"state": "running", "started": started, "cost": 0.0, "log": "/r.txt"}
    python, rust = sequence(tmp_path, binary, status, "status", "ack", "status")
    assert rust == python
    runs = rust[0]
    assert "state running" in runs[0][1] and "state running" in runs[2][1]


def test_no_store_matches_python(tmp_path, binary):
    for command in ("status", "ack"):
        outcomes = []
        for impl, argv, extra in (
            ("py", resources.mem_command("mem-settle"), {"MEM_IMPL": "python"}),
            ("rs", [str(binary)], {}),
        ):
            _, _, env = world(tmp_path / impl / command, None)
            env["XDG_DATA_HOME"] = str(tmp_path / "nowhere")
            done = subprocess.run(
                [*argv, command],
                env={**env, **extra},
                capture_output=True,
                text=True,
                check=False,
                timeout=120,
            )
            outcomes.append((done.returncode, done.stdout, done.stderr))
        assert outcomes[0] == outcomes[1], command


@pytest.mark.parametrize("name", LEFT_TO_PYTHON)
def test_ack_does_not_print_the_status_so_it_still_matches_python(tmp_path, binary, name):
    python, rust = sequence(tmp_path, binary, LEFT_TO_PYTHON[name], "ack")
    assert rust == python


@pytest.mark.parametrize("name", LEFT_TO_PYTHON)
def test_a_status_only_python_reads_is_deferred_and_nothing_is_written(tmp_path, binary, name):
    """The lone binary cannot reach Python, so it fails to defer; the state folder is as it was."""
    store, file, env = world(tmp_path / "rs", LEFT_TO_PYTHON[name])
    before = snapshot(file.parent)
    done = subprocess.run(
        [str(binary), "status", "--store", str(store)],
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    assert done.returncode != 0 and "cannot find the Python" in done.stderr
    assert snapshot(file.parent) == before


@pytest.mark.skipif(
    os.name != "posix" or (hasattr(os, "geteuid") and os.geteuid() == 0),
    reason="a folder that refuses writes needs POSIX modes and a user that obeys them",
)
def test_ack_in_a_folder_that_refuses_writes_is_left_to_python(tmp_path, binary):
    """Python's write raises (a traceback); the native `ack` defers before writing instead of printing its own error."""
    results = []
    for name, extra, argv in (
        ("py", {"MEM_IMPL": "python"}, resources.mem_command("mem-settle")),
        ("rs", {}, [str(binary)]),
    ):
        store, file, env = world(tmp_path / name, STATUSES["failed"])
        file.parent.chmod(0o500)
        try:
            before = snapshot(file.parent)
            done = subprocess.run(
                [*argv, "ack", "--store", str(store)],
                env={**env, **extra},
                capture_output=True,
                text=True,
                check=False,
                timeout=120,
            )
            results.append((done, before == snapshot(file.parent)))
        finally:
            file.parent.chmod(0o700)
    (python, python_kept), (rust, rust_kept) = results
    assert python.returncode != 0 and "PermissionError" in python.stderr and python_kept
    assert rust.returncode != 0 and "cannot find the Python" in rust.stderr and rust_kept


def test_run_always_defers_before_writing_anything(tmp_path, binary):
    store, file, env = world(tmp_path / "rs", None)
    before = snapshot(file.parent.parent)
    done = subprocess.run(
        [str(binary), "run", "--store", str(store)],
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    assert done.returncode != 0 and "cannot find the Python" in done.stderr
    assert snapshot(file.parent.parent) == before
