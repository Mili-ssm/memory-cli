"""Differential test of the native `mem-settle run`, `status` and `ack` against the Python entry (Task 14 R2).

`status` and `ack`: each case writes the same status file into two data folders, runs Python's entry
(`MEM_IMPL=python` through the same route) on one and the Rust binary on the other, then compares exit code, stdout,
stderr and the whole settle state folder (listing, bytes, POSIX modes) afterwards. The native cases run a lone copy of
the binary (no `mem-py` or `python` beside it), so an unexpected deferral fails.

`run` (second half of the file, `parity/driver_world.py` and `parity/settle_world.py`): a process-level world with a store, a fake `claude` and
both sides started as processes; the whole run folder, the store and what the fake recorded are compared with the
clock-dependent values masked. A run needs the installation (the brief, the sibling `mem`), which the binary reads
off `mem-py`: the interpreter off its shebang on POSIX, off the venv's `Scripts` folder on Windows
(`rust/mem/src/installation.rs`), where the world lays out a venv-shaped install. What must be handed to
Python is proven in an install whose Python only logs its arguments (exit 97): the exit code and an untouched world
show the decision came before the first side effect.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import stat
import subprocess
import time
import zoneinfo
from dataclasses import replace
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

import pytest
from memory_cli.core import jobs, resources
from memory_cli.core.platform import locks
from memory_cli.settle import state as settle_state
from parity import driver_world as dw
from parity import settle_world as rw
from support import process_mode
from support.executables import WINDOWS
from support.fakes import codex as codex_fake
from support.isolation import child_basics
from support.markers import posix_permissions

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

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


def sequence(
    tmp_path: Path,
    binary: Path,
    status: dict | None,
    *commands: str,
    zone: str = "UTC",
    pin: dict[str, str] | None = None,
):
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
                env={**env, **(pin or {}), **extra},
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


@pytest.mark.parametrize("command", ["status", "ack"])
def test_a_valid_clock_pin_is_answered_natively(tmp_path, binary, command):
    """`entry/settle.py` never reads the day: the lone binary answers a pinned session as Python does."""
    pin = {"MEM_TEST_CLOCK": "1", "MEM_TODAY": "2026-12-07"}
    python, rust = sequence(tmp_path, binary, STATUSES["failed"], command, pin=pin)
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
    nowhere = tmp_path / "cwd"  # a working folder no store is in or above
    nowhere.mkdir()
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
                cwd=nowhere,
            )
            outcomes.append((done.returncode, done.stdout, done.stderr))
        assert outcomes[0] == outcomes[1], command
        assert outcomes[1][0] == 2 and "no store" in outcomes[1][2], command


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


# --- `run`: the process-level world --------------------------------------------------------------------------------

DEFERRED = 97  # the exit code of the install whose Python only logs its arguments
REFUSED = 78  # `MEM_REQUIRE_PROTOCOL` names a revision `mem` does not speak
LONG = (
    "new-m-" + "x" * 244
)  # a file name the temporary file `replace_file` makes beside it cannot match


class Pair(NamedTuple):
    """The two sides of one case: each world, what each call printed, and the common snapshot."""

    py: rw.World
    rs: rw.World
    py_out: dw.Outcome
    rs_out: dw.Outcome
    shown: dict


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("settle-run-tools"))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


@pytest.fixture(scope="module")
def defers(tmp_path_factory) -> dw.Install:
    folder = tmp_path_factory.mktemp("settle-run-defers")
    return rw.deferral_install(folder / "install", folder / "python.log")


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    steps: Sequence[dict] = (),
    default: dict | None = None,
    build: Callable[..., tuple[rw.World, rw.World]] = rw.seeded,
    setup: Callable[[rw.World], None] | None = None,
    env: dict[str, str] | Callable[[rw.World], dict[str, str]] | None = None,
) -> Pair:
    """One `run` on two identical worlds; the whole snapshot of each must be equal, and the Rust side must not have
    been handed to Python (its `mem` children may be)."""
    py, rs = build(tmp_path, tools)
    outs = []
    for each in (py, rs):
        if setup is not None:
            setup(each)
        each.fake.plan(*steps, default=default)
        outs.append(each.start(*args, env=env(each) if callable(env) else env))
    py_snap, rs_snap = dw.snapshot(py, outs[0]), dw.snapshot(rs, outs[1])
    for where, (a, b) in differences(py_snap, rs_snap).items():
        assert a == b, where  # the first entry that differs, whole
    assert not rs.deferred_to_python
    return Pair(py, rs, outs[0], outs[1], rs_snap)


def differences(python: dict, rust: dict) -> dict:
    """What differs, entry by entry, as `{where: (python's, rust's)}`: the readable form of a failed comparison."""
    found = {}
    for part, a in python.items():
        b = rust[part]
        if isinstance(a, dict) and isinstance(b, dict):
            found |= {
                f"{part}:{name}": (a.get(name), b.get(name))
                for name in sorted(a.keys() | b.keys())
                if a.get(name) != b.get(name)
            }
        elif a != b:
            found[part] = (a, b)
    return found


def failed(pair: Pair) -> str:
    """The reason the run recorded, after proving the status is a failure with the same text in its failure."""
    status = rw.status(pair.rs)
    assert status["state"] == "failed" and status["failure"]["reason"] == status["reason"]
    return status["reason"]


def test_the_start_log_tells_the_rust_run_from_the_python_one(tmp_path, tools):
    """What a flip proves: the Rust side started the binary and no Python driver; the same assertion fails for the
    Python side, whose driver is in the log of Python starts."""
    py, rs = rw.seeded(tmp_path, tools)
    for each in (py, rs):
        each.fake.plan(default=rw.verdicts())
        assert each.start().code == 0
    assert dw.ran_natively(rs) and rs.native_drivers == [rs.commands[0]]
    assert rs.python_drivers == [] and not rs.deferred_to_python
    assert not dw.ran_natively(py)
    assert py.native_drivers == [] and len(py.python_drivers) == 1


def test_a_native_run_needs_a_log_that_works_to_be_proved_native(tmp_path, tools):
    """Without the hook the log is empty whatever ran, so a binary that handed over to Python would look native: the
    proof then fails instead of passing. A run that starts no Python (nothing to ask) fails the same way."""
    _, rs = rw.seeded(tmp_path / "no-hook", replace(tools, hook=tmp_path / "nothing"))
    rs.fake.plan(default=rw.verdicts())
    assert rs.start().code == 0 and rs.native_drivers and rs.starts == []
    with pytest.raises(AssertionError, match="log of Python starts is empty"):
        dw.ran_natively(rs)
    _, quiet = rw.seeded(tmp_path / "quiet", tools, pair=False)
    assert quiet.start().code == 0 and quiet.starts == []
    with pytest.raises(AssertionError, match="log of Python starts is empty"):
        dw.ran_natively(quiet)


def test_a_launcher_that_names_no_python_does_not_stop_a_run(tmp_path, tools):
    """`uv tool install` on Windows copies `mem-py.exe` to `~/.local/bin`, away from the venv that would name its
    Python: a run handed over there never happens."""
    copied = tmp_path / "copied"
    copied.mkdir()
    for name in ("mem", "mem-settle"):
        shutil.copy2(tools.binary(name), copied)
    (copied / dw.LAUNCHER).write_bytes(b"names no Python")
    _, rs = rw.seeded(tmp_path, replace(tools, bin=copied))
    rs.fake.plan(default=rw.verdicts())
    out = rs.start()
    assert out.code == 0, out.err
    assert dw.ran_natively(rs) and rw.status(rs)["state"] == "ok"


def test_a_run_with_nothing_new_starts_nothing_and_leaves_no_status(tmp_path, tools):
    def settled(tmp: Path, tools: dw.Install):
        both = rw.seeded(tmp, tools, pair=False)
        for each in both:
            state = json.loads((each.memories / ".settle-state.json").read_text(encoding="utf-8"))
            state["judged"] = ["old-one", "new-one"]
            (each.memories / ".settle-state.json").write_text(json.dumps(state), encoding="utf-8")
        return both

    pair = compare(tmp_path, tools, build=settled, default={"never": True})
    assert pair.rs.fake.calls == [] and not (pair.rs.state / "status.json").exists()
    assert (pair.rs_out.code, pair.rs_out.out, pair.rs_out.err) == (0, "", "")


def test_a_run_without_pairs_ends_without_a_session(tmp_path, tools):
    pair = compare(tmp_path, tools, build=lambda t, k: rw.seeded(t, k, pair=False))
    status = rw.status(pair.rs)
    assert pair.rs.fake.calls == [] and status["state"] == "ok" and status["pairs"] == 0
    assert rw.recent(status["started"]) and rw.recent(status["finished"])


@pytest.mark.parametrize("decision", ["supersede", "distinct", "nothing", "merge"])
def test_a_run_with_pairs_asks_one_session_and_applies_its_verdicts(tmp_path, tools, decision):
    pair = compare(tmp_path, tools, default=rw.verdicts(decision))
    status = rw.status(pair.rs)
    assert len(pair.rs.fake.calls) == 1 and status["state"] == "ok" and status["pairs"] == 1
    assert status["cost"] == pytest.approx(0.03) and status["runner"] == "claude"
    assert rw.recent(status["started"]) and status["finished"] >= status["started"]
    assert status["summary"] == "1 applied"
    old = (pair.rs.memories / "old-one.md").read_text(encoding="utf-8")
    new = (pair.rs.memories / "new-one.md").read_text(encoding="utf-8")
    if decision == "nothing":  # judged, and nothing changed: the records are as they were seeded
        assert old == rw.record(rw.OLD) and not (pair.rs.memories / ".curation-log").exists()
    elif decision == "distinct":
        assert "distinct_from:\n- new-one" in old and "distinct_from:\n- old-one" in new
    else:  # the older record is the one superseded; a merge also counts one more sighting on the newer
        assert "status: superseded\nsuperseded_by: new-one" in old
        assert ("observed: 2" in new) == (decision == "merge")


def test_the_session_is_started_as_python_starts_it(tmp_path, tools):
    """The argv, environment, working folder and files the fake saw are part of the snapshot; pin what they show."""
    pair = compare(tmp_path, tools, default=rw.verdicts(), env={"CLAUDE_PLUGIN_ROOT": "/x"})
    (call,) = pair.shown["calls"]
    argv = call["argv"]
    assert argv[argv.index("--model") + 1] == "haiku" and "--max-budget-usd" in argv
    assert dw.ends_with(call["cwd"], "work") and call["files"] == ["pairs.json"]
    assert "disableAllHooks" in call["settings"] and "CLAUDE_PLUGIN_ROOT" not in call["env"]


@pytest.mark.skipif(
    WINDOWS,
    reason="the 250-character file name makes a path over the 260 of Windows without long paths",
)
def test_a_failed_row_is_a_partly_done_settling(tmp_path, tools):
    def long_named(tmp: Path, tools: dw.Install):
        records = {"old-one": rw.record(rw.OLD), LONG: rw.record(rw.NEW, "2026-11-16")}
        return rw.both(tmp, tools, records, ["old-one"])

    pair = compare(tmp_path, tools, build=long_named, default=rw.verdicts("distinct"))
    assert failed(pair) == "a settling was only partly done: see the log"
    assert "failed\trow 1" in (next((pair.rs.state / "runs").iterdir()) / "log.txt").read_text(
        encoding="utf-8"
    )


SESSIONS = {
    "no-result": ({"silent": True}, "a session ended without a cost report"),
    "exit-without-result": ({"exit": 3}, "a session ended without a cost report"),
    "error": ({"error": True, "result": "boom", "cost": 0.02}, "settling session failed"),
    "over-budget": (
        {**rw.verdicts(), "cost": 0.3},
        "cost 0.30 USD is over the budget 0.25",
    ),
    "no-verdicts-file": ({"result": "2"}, "the session wrote no verdicts file"),
    "bad-json": ({"write": {"verdicts.json": "not json"}, "result": "2"}, "not valid JSON"),
    "not-a-list": ({"write": {"verdicts.json": '{"a": 1}'}, "result": "2"}, "not a JSON list"),
    "trailing-comma": ({"write": {"verdicts.json": "[1,]"}, "result": "2"}, "not valid JSON"),
    "bom": (  # the bytes of a UTF-8 BOM, written raw: the fake's text mode would encode them in the Windows code page
        {"py": "open('verdicts.json', 'wb').write(b'\\xef\\xbb\\xbf[]')", "result": "2"},
        "not valid JSON",
    ),
    "binary-verdicts": (
        {"py": "open('verdicts.json', 'wb').write(b'[\\xff]')", "result": "2"},
        "not valid JSON",
    ),
    "nan-list": ({"write": {"verdicts.json": "[NaN]"}, "result": "2"}, None),
    "empty-list": ({"write": {"verdicts.json": "[]"}, "result": "2"}, None),
    "long-integer": (
        {"write": {"verdicts.json": "[" + "9" * 4301 + "]"}, "result": "2"},
        "not valid JSON",
    ),
    "binary-answer": (
        {"py": "sys.stdout.buffer.write(b'\\xff\\n')", "result": "2"},
        "UnicodeDecodeError",
    ),
    "binary-answer-multibyte": (
        {"py": "sys.stdout.buffer.write(b'\\xe2\\x82A\\n')", "result": "2"},
        "'utf-8' codec can't decode bytes in position 0-1: invalid continuation byte",
    ),
    "answer-not-text": ({**rw.verdicts(), "result": 7}, "AttributeError"),
    "answer-list": ({**rw.verdicts(), "result": ["a"]}, "AttributeError"),
    "event-not-an-object": ({**rw.verdicts(), "events": [[1]]}, "AttributeError"),
    "long-answer": ({**rw.verdicts(), "result": "word " * 200}, None),
}


ENDED_WELL = {  # the sessions that are no failure: what the run recorded
    "nan-list": "1 refused",  # a row that is no object is refused, not an error
    "empty-list": "",
    "long-answer": "1 applied",  # the answer only reaches the log, cut to 200 characters
}


@pytest.mark.parametrize("name", SESSIONS)
def test_a_session_that_goes_wrong_is_recorded_exactly_as_python_does(tmp_path, tools, name):
    step, why = SESSIONS[name]
    pair = compare(tmp_path, tools, default=step)
    assert pair.rs_out.code == 0  # a failed run is a status, not an exit code
    if why is None:
        status = rw.status(pair.rs)
        assert (status["state"], status["summary"]) == ("ok", ENDED_WELL[name])
    else:
        assert why in failed(pair)
        applied = "status: superseded" in (pair.rs.memories / "old-one.md").read_text(
            encoding="utf-8"
        )
        assert applied == (
            name == "over-budget"
        )  # only a session that judged and overspent has changed a record


def test_a_missing_claude_binary_fails_the_run_with_the_os_error(tmp_path, tools):
    py, rs = rw.seeded(tmp_path, tools)
    outs = [
        each.run("run", "--store", str(each.store), "--claude", str(each.root / "nope"))
        for each in (py, rs)
    ]
    assert dw.snapshot(rs, outs[1]) == dw.snapshot(py, outs[0])
    assert "FileNotFoundError" in failed(Pair(py, rs, outs[0], outs[1], {}))


@pytest.mark.parametrize("claude", ["", None])
def test_without_a_usable_claude_the_pairs_are_not_asked(tmp_path, tools, claude):
    """`--claude ""`, and no `--claude` with neither `CLAUDE_CODE_EXECPATH` nor a `claude` on `PATH`."""
    py, rs = rw.seeded(tmp_path, tools)
    outs = []
    for each in (py, rs):
        args = ["run", "--store", str(each.store)] + (
            [] if claude is None else ["--claude", claude]
        )
        outs.append(each.run(*args, env={"PATH": str(each.root)}))
    assert dw.snapshot(rs, outs[1]) == dw.snapshot(py, outs[0])
    assert "no claude binary" in failed(Pair(py, rs, outs[0], outs[1], {}))


def test_the_claude_of_the_environment_is_the_default(tmp_path, tools):
    py, rs = rw.seeded(tmp_path, tools)
    outs = []
    for each in (py, rs):
        each.fake.plan(default=rw.verdicts())
        env = {"CLAUDE_CODE_EXECPATH": str(each.fake.binary)}
        outs.append(each.run("run", "--store", str(each.store), env=env))
    assert dw.snapshot(rs, outs[1]) == dw.snapshot(py, outs[0])
    assert len(rs.fake.calls) == 1 and rw.status(rs)["state"] == "ok"


@pytest.mark.parametrize(
    "args",
    [
        ["--budget", "0.6"],
        ["--minutes", "0"],
        ["--minutes", "5"],
    ],
)
def test_the_budget_and_the_minutes_reach_the_session_and_the_gate(tmp_path, tools, args):
    def settled_two_minutes_ago(each: rw.World) -> None:
        state = json.loads((each.memories / ".settle-state.json").read_text(encoding="utf-8"))
        state["last_apply"] = time.time() - 120
        (each.memories / ".settle-state.json").write_text(json.dumps(state), encoding="utf-8")

    minutes = args[0] == "--minutes"
    pair = compare(
        tmp_path,
        tools,
        *args,
        default=rw.verdicts(),
        setup=settled_two_minutes_ago if minutes else None,
    )
    if minutes:  # the last apply ended 2 minutes ago: 5 minutes still wait, 0 do not
        assert len(pair.rs.fake.calls) == (1 if args[1] == "0" else 0)
        return
    (call,) = pair.shown["calls"]
    budget = call["argv"][call["argv"].index("--max-budget-usd") + 1]
    assert budget == "0.6000"


@pytest.mark.parametrize("flags", [["--budget", "0"], ["--budget=-1"], ["--budget", "x"]])
def test_a_budget_that_is_no_positive_number_is_refused(tmp_path, tools, flags):
    world = rw.seeded(tmp_path, tools)[1]
    before = dw.tree(world, world.root)
    out = world.start(*flags)
    assert out.code == 2 and repr(flags[-1].split("=")[-1])[1:-1] in out.err, out
    assert not world.fake.calls and not world.deferred_to_python
    assert dw.tree(world, world.root) == before


def test_a_configured_memories_folder_is_kept_for_the_session(tmp_path, tools):
    """The children read that folder, which holds nothing: the store's own pair is not looked at, so no session starts
    and no status is written (without the variable the same world asks one session)."""
    pair = compare(tmp_path, tools, default=rw.verdicts(), env={"MEM_MEMORIES": "/some/memories"})
    assert pair.rs.fake.calls == [] and not (pair.rs.state / "status.json").exists()
    assert (pair.rs_out.code, pair.rs_out.out, pair.rs_out.err) == (0, "", "")


def test_a_busy_settle_lock_ends_the_run_silently(tmp_path, tools):
    held = []

    def hold(each: rw.World) -> None:
        fd = jobs.take_run_lock(each.state)
        assert fd is not None
        held.append(fd)

    pair = compare(tmp_path, tools, default={"never": True}, setup=hold)
    try:
        assert (pair.rs_out.code, pair.rs_out.out, pair.rs_out.err) == (0, "", "")
        assert pair.rs.fake.calls == [] and not (pair.rs.state / "status.json").exists()
    finally:
        for fd in held:
            locks.release(fd)


SESSION_PID = "session.pid"
# The fake session records its own pid in its folder, then sleeps: only a kill from the driver ends it early.
SLEEPING_SESSION = {
    "py": f"import time\nopen({SESSION_PID!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)",
}


def session_pid(each: rw.World) -> int:
    """The pid the fake session recorded, or 0 before it did."""
    for found in each.state.glob(f"runs/*/work/{SESSION_PID}"):
        if text := found.read_text(encoding="utf-8"):
            return int(text)
    return 0


class Interrupted(NamedTuple):
    code: int
    session_gone: bool
    lock_free: bool
    left: dict


def interrupted_run(each: rw.World, sig: int) -> Interrupted:
    """Starts a run whose session sleeps, signals the driver once the session is up, and reports what is left."""
    each.fake.plan(default=SLEEPING_SESSION)
    args = ("run", "--store", str(each.store), "--claude", str(each.fake.binary))
    ended, cleanup = dw.signal_run(each, args, sig, lambda: session_pid(each))
    try:
        fd = jobs.take_run_lock(each.state)
        if fd is not None:
            locks.release(fd)
        status = rw.status(each)
        left = {
            "status": {key: status.get(key) for key in ("state", "finished", "cost", "reason")},
            "files": sorted(
                str(found.relative_to(each.state).parts[2:])
                for found in each.state.glob("runs/*/**/*")
                if found.is_file() and found.name != SESSION_PID
            ),
        }
        return Interrupted(ended.code, ended.session_gone, fd is not None, left)
    finally:
        cleanup()


@pytest.mark.skipif(
    WINDOWS, reason="a POSIX signal; the console events are covered by the unit tests"
)
def test_an_interrupted_run_kills_its_session_and_leaves_python_s_state(tmp_path, tools):
    """SIGINT: the session is gone, the lock is free, the status stays `running` (Python's `KeyboardInterrupt` is no
    `Exception`, so `cmd_run` writes no end status) and the run folder holds the same files; Python ends by the
    signal, Rust by exit code 130."""
    py, rs = rw.seeded(tmp_path, tools)
    ended_py = interrupted_run(py, signal.SIGINT)
    ended_rs = interrupted_run(rs, signal.SIGINT)
    assert not rs.deferred_to_python
    for ended in (ended_py, ended_rs):
        assert ended.session_gone and ended.lock_free
        assert ended.left["status"]["state"] == "running"
    assert ended_py.code in {130, -signal.SIGINT} and ended_rs.code == 130
    assert ended_rs.left == ended_py.left


@pytest.mark.skipif(WINDOWS, reason="a POSIX signal")
@pytest.mark.parametrize(("name", "code"), [("SIGINT", 130), ("SIGTERM", 143), ("SIGHUP", 129)])
def test_the_rust_driver_ends_its_session_on_each_signal(tmp_path, tools, name, code):
    """Python dies at once on SIGTERM and SIGHUP and leaves the session running; the Rust driver ends it."""
    _, rs = rw.seeded(tmp_path, tools)
    # by name: Windows has no SIGHUP, and a parametrize list is read at import
    ended = interrupted_run(rs, getattr(signal, name))
    assert (ended.code, ended.session_gone, ended.lock_free) == (code, True, True)
    assert ended.left["status"]["state"] == "running"


def age(each: rw.World, seconds: float) -> None:
    """The last run ended `seconds` earlier than it says."""
    data = rw.status(each)
    data["finished"] -= seconds
    (each.state / "status.json").write_text(json.dumps(data), encoding="utf-8", newline="\n")


def test_a_failed_run_is_not_retried_within_the_minutes(tmp_path, tools):
    py, rs = rw.seeded(tmp_path, tools)
    shown = []
    for each in (py, rs):
        steps = [{"result": "2"}, rw.verdicts()]  # call 1 writes no verdicts, call 2 is good
        each.fake.plan(*steps)
        trail = [each.start("--minutes", "30")]
        trail += [each.start("--minutes", "30")]  # inside the wait: no session
        trail += [
            each.start("--minutes", "0")
        ]  # session end asks with 0 minutes: a failure still waits
        age(each, 3600)
        trail.append(each.start("--minutes", "0"))  # an hour later: runs, and settles
        shown.append([dw.snapshot(each, out) for out in trail])
    assert shown[1] == shown[0]
    assert len(rs.fake.calls) == 2 and rw.status(rs)["state"] == "ok"
    assert not rs.deferred_to_python


def test_a_stale_running_status_becomes_the_failure_of_the_next_run(tmp_path, tools):
    def killed(each: rw.World) -> None:
        each.state.mkdir(parents=True)
        status = {"state": "running", "started": 1_700_000_000.0, "log": "/old/log.txt"}
        (each.state / "status.json").write_text(json.dumps(status), encoding="utf-8", newline="\n")

    pair = compare(tmp_path, tools, default=rw.verdicts(), setup=killed)
    status = rw.status(pair.rs)
    assert status["state"] == "ok" and status["failure"]["reason"] == "the run did not finish"


def test_an_unacknowledged_failure_is_kept(tmp_path, tools):
    def failing(each: rw.World) -> None:
        each.state.mkdir(parents=True)
        status = {
            "state": "ok",
            "finished": 1.0,
            "failure": {"at": 2.0, "reason": "old", "log": "l"},
        }
        (each.state / "status.json").write_text(json.dumps(status), encoding="utf-8", newline="\n")

    pair = compare(tmp_path, tools, default=rw.verdicts(), setup=failing)
    assert rw.status(pair.rs)["failure"] == {"at": 2.0, "reason": "old", "log": "l"}


def test_old_run_folders_are_pruned_and_the_rest_is_left(tmp_path, tools):
    def runs(each: rw.World) -> None:
        folder = each.state / "runs"
        for name, days in (("old-run", 40), ("new-run", 1)):
            (folder / name).mkdir(parents=True, exist_ok=True)
            (folder / name / "log.txt").write_text("x", encoding="utf-8")
            when = time.time() - days * 86400
            os.utime(folder / name, (when, when))
        old_file = folder / "old-file"
        old_file.write_text("x", encoding="utf-8")
        os.utime(old_file, (1.0, 1.0))
        if not WINDOWS:  # creating a link takes a privilege there
            (folder / "old-link").symlink_to(
                folder / "old-run"
            )  # a link to a folder, whose target is 40 days old

    pair = compare(tmp_path, tools, default=rw.verdicts(), setup=runs)
    left = sorted(p.name for p in (pair.rs.state / "runs").iterdir() if not p.name[0].isdigit())
    assert left == ["new-run", "old-file", *([] if WINDOWS else ["old-link"])]


def test_no_store_ends_a_run_in_silence(tmp_path, tools):
    outs = []
    for each in rw.both(tmp_path, tools):
        (each.store / "mem-store.yaml").unlink()
        outs.append(each.start())
    assert outs[0] == outs[1] == dw.Outcome(0, "", "")


def test_the_state_a_run_leaves_reads_the_same_in_the_other_implementation(tmp_path, tools):
    """Python's `status` and `ack` on a Rust run, and Rust's on a Python run, print what the writer's own do. Each
    reader starts from its own copy of the written world, because the first one's `ack` changes what the second reads."""
    py, rs = rw.seeded(tmp_path, tools)
    for each in (py, rs):
        each.fake.plan(
            default={"result": "2"}
        )  # a failed run: its status holds a failure to acknowledge
        each.start()
    assert dw.snapshot(py) == dw.snapshot(rs)
    for written in (py, rs):
        saved = tmp_path / f"saved-{written.impl}"
        shutil.copytree(written.root, saved, symlinks=True)
        results = {}
        for impl in dw.IMPLS:
            shutil.rmtree(written.root)
            shutil.copytree(saved, written.root, symlinks=True)
            reader = replace(written, impl=impl)
            trail = [reader.status_of(command) for command in ("status", "ack", "status")]
            results[impl] = (
                [(out.code, dw.norm(written, out.out), dw.norm(written, out.err)) for out in trail],
                dw.snapshot(reader),
            )
        assert results["py"] == results["rs"]
        assert results["py"][0][0][0] == 0 and "failed" in results["py"][0][0][1]


def runner_file(name: str) -> Callable[[rw.World], None]:
    def write(each: rw.World) -> None:
        folder = each.root / "cfg" / "agent-memory"
        folder.mkdir(parents=True)
        (folder / "runner").write_text(f"{name}\n", encoding="utf-8", newline="\n")

    return write


def handed_to_python(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the call
    tmp_path: Path,
    tools: dw.Install,
    defers: dw.Install,
    *flags: str,
    command: str = "run",
    env: dict[str, str] | None = None,
    setup: Callable[[rw.World], None] | None = None,
    build: Callable[..., tuple[rw.World, rw.World]] = rw.seeded,
) -> dw.Outcome:
    """The call is Python's. In the install whose Python only logs, it ends as 97 with the world as it was and its
    argv reaching Python word for word; in the real install its outcome is Python's own, and the driver was started
    in Python."""

    def call(each: rw.World) -> list[str]:
        return [command, "--store", str(each.store), "--claude", str(each.fake.binary), *flags]

    assert defers.python_log is not None
    defers.python_log.unlink(missing_ok=True)
    handed = build(tmp_path / "defers", defers)[1]
    if setup is not None:
        setup(handed)
    handed.fake.plan(default={"never": True})
    before = dw.tree(handed, handed.root)
    out = handed.run(*call(handed), env=env)
    assert out.code == DEFERRED and dw.tree(handed, handed.root) == before and not handed.fake.calls
    sent = defers.python_log.read_text(encoding="utf-8").splitlines()
    assert sent == [" ".join(["-P -m memory_cli --bin mem-settle", *call(handed)])]
    py, rs = build(tmp_path / "real", tools)
    outs = []
    for each in (py, rs):
        if setup is not None:
            setup(each)
        each.fake.plan(default=rw.verdicts())
        outs.append(each.run(*call(each), env=env))
    assert dw.snapshot(rs, outs[1]) == dw.snapshot(py, outs[0])
    assert rs.deferred_to_python
    return outs[1]


RUNNERS = {
    "flag": (["--runner", "codex"], {}, None),
    "MEM_RUNNER": ([], {"MEM_RUNNER": "codex"}, None),
    "MEM_RUNNER_OPTION": ([], {"MEM_RUNNER_OPTION": "codex"}, None),
    "config-file": ([], {}, runner_file("codex")),
    "padded": ([], {"MEM_RUNNER": " codex "}, None),
}
BAD_RUNNERS = {
    "invalid-MEM_RUNNER": ({"MEM_RUNNER": "bogus"}, None, "MEM_RUNNER: runner 'bogus'"),
    "invalid-MEM_RUNNER_OPTION": (
        {"MEM_RUNNER_OPTION": " bogus "},
        None,
        "MEM_RUNNER_OPTION: runner 'bogus'",
    ),
    "invalid-config-file": ({}, runner_file("bogus"), "the runner config file: runner 'bogus'"),
}
TOKENS = 1234


def codex_world(steps: Sequence[dict], extra: dict[str, str] | None = None):
    """What one world needs for `codex`: its own fake binary and plan (the paths differ per world)."""

    def env(each: rw.World) -> dict[str, str]:
        (each.root / "fake-codex").mkdir()
        fake = codex_fake.FakeCodex(each.root / "fake-codex")
        fake.plan(*steps)
        each.codex = fake  # pyright: ignore[reportAttributeAccessIssue]
        return {
            "MEM_CODEX": str(fake.binary),
            "FAKE_CODEX_PLAN": str(fake.plan_file),
            "FAKE_CODEX_COUNT": str(fake.count_file),
            "FAKE_CODEX_LOG": str(fake.log_file),
            **(extra or {}),
        }

    return env


def codex_calls(each: rw.World) -> list[dict]:
    """What the fake `codex` saw: the argv, the folder, the prompt and the variables that name where it lives."""
    seen = []
    for call in each.codex.calls:  # pyright: ignore[reportAttributeAccessIssue]
        env = {
            name: call["env"].get(name)
            for name in ("HOME", "CODEX_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "MEM_STORE")
        }
        env["names"] = sorted(n for n in call["env"] if n.startswith(("MEM_", "CLAUDE_")))
        seen.append(dw.mask_value(each, {**call, "env": env}))
    return seen


def codex_pair(tmp_path, tools, *args, steps, extra=None, setup=None) -> Pair:
    """`compare` on the Codex runner, and what the fake `codex` saw must be equal too."""
    pair = compare(
        tmp_path,
        tools,
        *args,
        default={"never": True},
        env=codex_world(steps, extra),
        setup=setup,
    )
    assert codex_calls(pair.py) == codex_calls(pair.rs)
    return pair


def test_a_run_handed_to_python_has_made_nothing_first(tmp_path, defers):
    """On Windows every `run` is Python's (the binary cannot read the installation), elsewhere an argv form only
    Python reads is: either way the binary decides before its first side effect, with no lock, status or run folder
    made."""
    handed = rw.seeded(tmp_path, defers)[1]
    handed.fake.plan(default={"never": True})
    before = dw.tree(handed, handed.root)
    out = handed.start("--minutes=0")
    assert out.code == DEFERRED and not handed.fake.calls
    assert dw.tree(handed, handed.root) == before and not handed.state.exists()


GOOD_STEP = {**rw.verdicts(), "answer": "1", "tokens": TOKENS}


@pytest.mark.parametrize("name", RUNNERS)
def test_the_codex_runner_from_any_source_runs_natively(tmp_path, tools, name):
    flags, env, setup = RUNNERS[name]
    pair = codex_pair(tmp_path, tools, *flags, steps=[GOOD_STEP], extra=env, setup=setup)
    status = rw.status(pair.rs)
    assert status["state"] == "ok" and status["runner"] == "codex" and status["tokens"] == TOKENS
    assert status["cost"] == 0 and status["summary"] == "1 applied"
    (call,) = codex_calls(pair.rs)
    assert call["argv"][call["argv"].index("-s") + 1] == "workspace-write"
    assert "MEM_STORE" not in call["env"]["names"] and dw.ends_with(
        call["env"]["HOME"], "work", "home"
    )
    assert "Codex rule for the `merge` decision" in call["prompt"]
    assert not pair.rs.fake.calls and not list(pair.rs.state.glob("runs/*/work/codex-home"))


@pytest.mark.parametrize(
    ("step", "shown"),
    [
        ({"silent": True, "exit": 1}, "the session did not complete; exit 1"),
        ({"answer": None}, "no final message"),
        ({"answer": "1", "exit": 3}, "no final message; exit 3"),
        ({"failed": "model overloaded", "exit": 1}, "turn.failed; exit 1"),
        (
            {"error": "quota exceeded", "stderr": "rate limited", "exit": 3},
            "error; exit 3; stderr present",
        ),
    ],
    ids=["silent", "no-answer", "exit-3", "turn-failed", "error-and-stderr"],
)
def test_a_codex_session_without_a_result_is_a_failure_that_applies_nothing(
    tmp_path, tools, step, shown
):
    pair = codex_pair(tmp_path, tools, "--runner", "codex", steps=[{**rw.verdicts(), **step}])
    assert failed(pair) == f"the session ended without a result: {shown}"
    assert "status: superseded" not in (pair.rs.memories / "old-one.md").read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("cap", "reason"),
    [
        ("100", f"{TOKENS} tokens exceeded the cap 100; {TOKENS} tokens reached the cap 100"),
        (str(TOKENS), f"{TOKENS} tokens reached the cap {TOKENS}"),
        ("1_235", ""),
        ("-5", ""),
        ("x", ""),
    ],
    ids=["over", "at", "grouped-digits", "negative", "not-a-number"],
)
def test_the_codex_token_cap_fails_the_run_as_python_does(tmp_path, tools, cap, reason):
    pair = codex_pair(
        tmp_path, tools, "--runner", "codex", steps=[GOOD_STEP], extra={"MEM_CODEX_TOKENS": cap}
    )
    assert rw.status(pair.rs)["reason"] == reason


def test_no_codex_binary_is_a_failure_before_any_session(tmp_path, tools):
    env = {"MEM_CODEX": "/nonexistent/codex", "PATH": str(Path(os.__file__).parent)}
    pair = compare(tmp_path, tools, "--runner", "codex", default={"never": True}, env=env)
    assert failed(pair) == "no codex binary (MEM_CODEX, PATH or the VS Code extension)"
    assert not pair.rs.fake.calls


@pytest.mark.parametrize("name", BAD_RUNNERS)
def test_a_runner_that_is_no_runner_is_a_failed_status_and_nothing_else(tmp_path, tools, name):
    env, setup, shown = BAD_RUNNERS[name]
    pair = compare(tmp_path, tools, default={"never": True}, env=env, setup=setup)
    status = rw.status(pair.rs)
    assert status["failure"]["reason"] == f"ValueError: {shown} is not one of claude, codex"
    assert (
        "state" not in status and not pair.rs.fake.calls and not (pair.rs.state / "runs").exists()
    )


@pytest.mark.parametrize("case", ["would-start", "nothing-new", "recent-failure"])
def test_a_dry_run_says_whether_a_run_would_start_and_changes_nothing(tmp_path, tools, case):
    def settled(tmp: Path, tools: dw.Install):
        both = rw.seeded(tmp, tools, pair=False)
        for each in both:
            state = json.loads((each.memories / ".settle-state.json").read_text(encoding="utf-8"))
            state["judged"] = ["old-one", "new-one"]
            (each.memories / ".settle-state.json").write_text(json.dumps(state), encoding="utf-8")
        return both

    def failing(each: rw.World) -> None:
        each.state.mkdir(parents=True)
        status = {"state": "failed", "started": time.time() - 5, "finished": time.time() - 1}
        (each.state / "status.json").write_text(json.dumps(status), encoding="utf-8", newline="\n")

    pair = compare(
        tmp_path,
        tools,
        "--dry-run",
        "--minutes",
        "5",
        default={"never": True},
        build=settled if case == "nothing-new" else rw.seeded,
        setup=failing if case == "recent-failure" else None,
    )
    shown = {
        "would-start": "would start",
        "nothing-new": "would not start: no new memories wait, or the last apply is recent",
        "recent-failure": "would not start: the last run failed less than the minutes ago",
    }[case]
    assert pair.rs_out.out.endswith(f"{shown}\n") and pair.rs_out.code == 0
    assert "minutes: 5.0; budget: 0.25 USD; claude: " in pair.rs_out.out
    assert not pair.rs.fake.calls and not (pair.rs.state / "runs").exists()


@pytest.mark.parametrize(
    "flags",
    [
        ["--minutes=0"],
        ["--min", "0"],
        ["--runner=claude"],
        ["--minutes", "nan"],
    ],
)
def test_an_argv_form_only_python_reads_is_left_to_it(tmp_path, tools, defers, flags):
    handed_to_python(tmp_path, tools, defers, *flags)


@pytest.mark.parametrize(
    "form", [["--self-check"], ["run", "--self-check"], ["status", "--self-check"]]
)
def test_the_self_check_runs_natively_and_leaves_nothing_behind(tmp_path, tools, form):
    leftovers = tmp_path / "tmp"
    leftovers.mkdir()
    py, rs = rw.seeded(tmp_path, tools)
    outs = [
        each.run(*form, env={name: str(leftovers) for name in ("TMPDIR", "TMP", "TEMP")})
        for each in (py, rs)
    ]
    assert outs[1] == outs[0] == dw.Outcome(0, "self-check passed\n", "")
    assert dw.snapshot(rs, outs[1]) == dw.snapshot(py, outs[0])
    assert not rs.deferred_to_python and not list(leftovers.iterdir())


@pytest.mark.parametrize(
    "name", ["claude-flag", "MEM_RUNNER", "empty", "blank-MEM_RUNNER", "config-file"]
)
def test_the_claude_runner_from_any_source_runs_natively(tmp_path, tools, name):
    flags, env, setup = {
        "claude-flag": (["--runner", "claude"], {"MEM_RUNNER": "codex"}, None),
        "MEM_RUNNER": ([], {"MEM_RUNNER": "claude"}, None),
        "empty": ([], {"MEM_RUNNER": "", "MEM_RUNNER_OPTION": "  "}, None),
        "blank-MEM_RUNNER": ([], {"MEM_RUNNER": "   ", "MEM_RUNNER_OPTION": "claude"}, None),
        "config-file": ([], {}, runner_file("claude")),
    }[name]
    pair = compare(tmp_path, tools, *flags, default=rw.verdicts(), env=env, setup=setup)
    assert rw.status(pair.rs)["runner"] == "claude"


PROTOCOLS = ["1", "2", " 2 ", "+2", "02", "1_0", "", "3", "0", "-1", "abc", "2.0"]


@pytest.mark.parametrize("value", PROTOCOLS)
def test_the_protocol_a_start_names_is_judged_as_python_judges_it(tmp_path, tools, value):
    env = {"MEM_REQUIRE_PROTOCOL": value}
    pair = compare(tmp_path, tools, default=rw.verdicts(), env=env)
    if value in {"1", "2", " 2 ", "+2", "02", ""}:
        assert rw.status(pair.rs)["state"] == "ok"
    else:
        assert pair.rs_out.code == REFUSED and "the plugin needs" in pair.rs_out.err


@posix_permissions
def test_a_state_folder_that_refuses_writes_is_left_to_python(tmp_path, tools, defers):
    """Python's `take_run_lock` raises (a traceback); the binary decides before it makes a folder."""
    if hasattr(os, "geteuid") and os.geteuid() == 0:
        pytest.skip("a user that obeys no mode cannot be refused a folder")
    made: list[Path] = []

    def locked(each: rw.World) -> None:
        data = each.root / "data"
        data.mkdir()
        data.chmod(0o500)
        made.append(data)

    try:
        out = handed_to_python(tmp_path, tools, defers, setup=locked)
    finally:
        for folder in made:
            folder.chmod(0o700)
    assert out.code == 1 and "PermissionError" in out.err


@pytest.mark.parametrize(
    "status",
    [
        {"state": "failed", "finished": "5"},
        {"state": "failed", "finished": [1]},
        {"state": "ok", "started": 10**400},
    ],
    ids=["text-time", "list-time", "huge-int"],
)
def test_a_status_python_reads_in_a_way_the_binary_does_not_is_left_to_python(
    tmp_path, tools, defers, status
):
    def written(each: rw.World) -> None:
        each.state.mkdir(parents=True)
        (each.state / "status.json").write_text(json.dumps(status), encoding="utf-8", newline="\n")

    handed_to_python(tmp_path, tools, defers, setup=written)


@pytest.mark.parametrize("content", ['{"started": NaN}', "{"], ids=["nan", "broken"])
def test_a_status_that_cannot_be_read_starts_no_run_and_is_kept(tmp_path, tools, content):
    each = rw.seeded(tmp_path / "w", tools)[1]
    each.state.mkdir(parents=True)
    (each.state / "status.json").write_text(content, encoding="utf-8", newline="\n")
    each.fake.plan(default={"never": True})
    out = each.start()
    assert "status.json cannot be read" in out.err and not each.fake.calls
    assert (each.state / "status.json").read_text(encoding="utf-8") == content


@posix_permissions
@pytest.mark.skipif(
    hasattr(os, "geteuid") and os.geteuid() == 0,
    reason="a user that obeys no mode lists any folder",
)
def test_a_run_folder_that_cannot_be_listed_is_left_to_python_before_anything_is_made(
    tmp_path, tools, defers
):
    """Python's pruning raises on it after the run folder is made and the status written; the binary decides first."""

    def unlistable(each: rw.World) -> None:
        (each.state / "runs").mkdir(parents=True)
        (each.state / "runs").chmod(0o300)

    def open_up(*worlds: rw.World) -> None:
        for each in worlds:
            (each.state / "runs").chmod(0o700)

    handed = rw.seeded(tmp_path / "defers", defers)[1]
    unlistable(handed)
    try:
        handed.fake.plan(default={"never": True})
        before = dw.tree(handed, handed.root)
        out = handed.start()
        assert out.code == DEFERRED and not handed.fake.calls
        assert dw.tree(handed, handed.root) == before
        assert not (handed.state / "status.json").exists()
    finally:
        open_up(handed)
    py, rs = rw.seeded(tmp_path / "real", tools)
    outs = []
    try:
        for each in (py, rs):
            unlistable(each)
            each.fake.plan(default=rw.verdicts())
            outs.append(each.start())
    finally:
        open_up(py, rs)
    # the reason is cut at 150 characters, in a long path inside the hash that names each world's state folder
    cut = re.compile(r"settle/[0-9a-f]+")
    assert cut.sub("settle/<H>", repr(dw.snapshot(rs, outs[1]))) == cut.sub(
        "settle/<H>", repr(dw.snapshot(py, outs[0]))
    )
    assert rs.deferred_to_python and "PermissionError" in rw.status(rs)["failure"]["reason"]


# --- the masking of a Windows world, on any OS -----------------------------------------------------------------------

WIN_ROOT = "C:\\Users\\ci\\pytest\\run-1"
WIN_STATE = WIN_ROOT + "\\data\\settle\\ab12"


def windows_world() -> dw.World:
    return dw.World(
        Path(WIN_ROOT),
        "rs",
        "mem-settle",
        None,
        Path(WIN_ROOT + "\\store"),
        Path(WIN_STATE),
        None,  # pyright: ignore[reportArgumentType]  (no fake `claude`: masking never reads it)
        {},
    )


def test_a_windows_path_is_masked_in_every_spelling():
    """A JSON file doubles the backslashes, and some programs print the forward-slash form."""
    doubled = WIN_STATE.replace("\\", "\\\\")
    for spelled in (WIN_STATE, WIN_STATE.replace("\\", "/"), doubled):
        assert dw.mask_paths(f"at {spelled}\\runs", WIN_STATE, WIN_ROOT) == "at <STATE>\\runs"
    assert (
        dw.mask_paths(f"{WIN_ROOT}/store {WIN_ROOT}\\\\x", WIN_STATE, WIN_ROOT)
        == "<ROOT>/store <ROOT>\\\\x"
    )
    text = dw.masked(windows_world(), f'{{"log": "{doubled}\\\\log.txt", "at": 1.5}}'.encode())
    assert text == '{"log": "<STATE>\\\\log.txt", "at": <t>}'


def test_the_paths_in_a_decoded_record_are_masked_in_values_and_keys():
    world = windows_world()
    call = {
        "cwd": WIN_STATE + "\\runs\\20260101-000000-5\\work",
        "env": {WIN_ROOT + "\\k": [WIN_ROOT + "/x", 3]},
    }
    assert dw.mask_value(world, call) == {
        "cwd": "<STATE>\\runs\\<RUN>\\work",
        "env": {"<ROOT>\\k": ["<ROOT>/x", 3]},
    }


def test_the_end_of_a_path_is_compared_by_its_parts():
    assert dw.ends_with("<STATE>\\runs\\x\\work", "work") and dw.ends_with(
        "a/work/home", "work", "home"
    )
    assert dw.ends_with("a\\work\\home\\", "work", "home")
    assert not dw.ends_with("a/network", "work") and not dw.ends_with("home", "work", "home")


def test_a_permission_rule_names_the_world_path_in_its_own_spelling():
    """The fake `claude` records `Read(//c/Users/...)`: `//`, the drive in lower case, forward slashes."""
    rule = "Read(//c/Users/ci/pytest/run-1/data/settle/ab12/runs/20260101-000000-5/work/**)"
    assert (
        dw.mask_paths(rule, WIN_STATE, WIN_ROOT)
        == "Read(//drive/<STATE>/runs/20260101-000000-5/work/**)"
    )
    assert dw.mask_paths("Read(//c/Users/ci/pytest/run-1/store/x)", WIN_STATE, WIN_ROOT) == (
        "Read(//drive/<ROOT>/store/x)"
    )
    # a rule in the plain spelling does not work: it must not read as the right one
    assert dw.mask_paths("Read(C:/Users/ci/pytest/run-1/store/x)", WIN_STATE, WIN_ROOT) == (
        "Read(<ROOT>/store/x)"
    )
    assert (
        dw.mask_paths("Read(//c/Users/other/x)", WIN_STATE, WIN_ROOT) == "Read(//c/Users/other/x)"
    )
    # a POSIX path has no drive: no such spelling
    assert dw.rule_spelling("/tmp/w/data") is None


def tree_world(tmp_path: Path) -> dw.World:
    state = tmp_path / "data" / "settle" / "ab12"
    state.mkdir(parents=True)
    return dw.World(tmp_path, "rs", "mem-settle", None, tmp_path / "store", state, None, {})  # pyright: ignore[reportArgumentType]


@pytest.mark.parametrize("pids", [(5, 90), (90, 5)])
def test_run_folders_that_mask_alike_all_stay_in_the_tree(tmp_path, pids):
    """Two runs read `<RUN>` once masked: neither may hide the other, and the order of their pids is no matter."""
    world = tree_world(tmp_path)
    for stamp, pid in zip(("20260101-000000", "20260101-000001"), pids, strict=True):
        run = world.state / "runs" / f"{stamp}-{pid}"
        run.mkdir(parents=True)
        (run / "log.txt").write_text(
            f"run {stamp}-{pid}\nwhich: {'first' if stamp.endswith('0') else 'second'}\n"
        )
    found = dw.tree(world, world.state)
    assert [each[2] for each in found["runs/<RUN>/log.txt"]] == [
        "run <RUN>\nwhich: first\n",
        "run <RUN>\nwhich: second\n",
    ]
    assert found["runs/<RUN>"] == [("dir", found["runs/<RUN>"][0][1], None)] * 2
    assert found["runs"][0] == "dir"  # a name that is alone keeps its single form


def test_the_tree_shows_a_held_lock_by_a_marker_on_windows_only(tmp_path, monkeypatch):
    """A Windows lock is mandatory: its reader is refused. That one case reads as a marker; no other refusal does."""
    world = tree_world(tmp_path)
    lock, other = world.state / "run.lock", world.state / "status.json"
    for each in (lock, other):
        each.write_text("x")
        each.chmod(0)
    try:
        if os.access(lock, os.R_OK):
            pytest.skip("the file is readable despite its mode (root)")
        with pytest.raises(PermissionError):
            dw.entry(world, lock)  # not Windows: the refusal is a real one
        monkeypatch.setattr(dw, "WINDOWS", True)
        assert dw.entry(world, lock)[2] == dw.LOCKED
        with pytest.raises(PermissionError):
            dw.entry(world, other)
    finally:
        for each in (lock, other):
            each.chmod(0o600)
