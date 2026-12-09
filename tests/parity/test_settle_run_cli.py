"""Differential test of the native `mem-settle status` and `ack` against the Python entry (Task 14 R2).

Each case writes the same status file into two data folders, runs Python's entry (`MEM_IMPL=python` through the same
route) on one and the Rust binary on the other, then compares exit code, stdout, stderr and the status file's bytes.
The native cases run a lone copy of the binary (no `mem-py` or `python` beside it), so an unexpected deferral fails.
`mem-settle run` is not covered here: it still defers (see `RUN_NATIVE` in `rust/mem/src/driver/settle.rs`).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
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
}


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


def world(root: Path, status: dict | None) -> tuple[Path, Path, dict[str, str]]:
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
        "TZ": "UTC",
    }
    return store, file, env


def both(tmp_path: Path, binary: Path, status: dict | None, *args: str):
    """The outcome of Python's entry and of the binary on two identical worlds."""
    out = []
    for name, command, extra in (
        ("py", resources.mem_command("mem-settle"), {"MEM_IMPL": "python"}),
        ("rs", [str(binary)], {}),
    ):
        store, file, env = world(tmp_path / name, status)
        done = subprocess.run(
            [*command, *args, "--store", str(store)],
            env={**env, **extra},
            capture_output=True,
            text=True,
            check=False,
            timeout=120,
        )
        out.append((
            done.returncode,
            done.stdout,
            done.stderr,
            file.read_bytes() if file.exists() else None,
        ))
    return out


@pytest.mark.parametrize("name", STATUSES)
@pytest.mark.parametrize("command", ["status", "ack"])
def test_status_and_ack_match_python(tmp_path, binary, name, command):
    python, rust = both(tmp_path, binary, STATUSES[name], command)
    assert rust == python


def test_no_store_matches_python(tmp_path, binary):
    for command in ("status", "ack", "run"):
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
def test_a_status_python_alone_reads_is_not_answered_natively(tmp_path, binary, name):
    """The lone binary cannot reach Python, so it fails to defer; the status file is as it was."""
    store, file, env = world(tmp_path / "rs", LEFT_TO_PYTHON[name])
    before = file.read_bytes()
    done = subprocess.run(
        [str(binary), "status", "--store", str(store)],
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    assert done.returncode != 0 and "cannot find the Python" in done.stderr
    assert file.read_bytes() == before
