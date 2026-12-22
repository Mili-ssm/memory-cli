"""The settle run a global `mem remember` or `mem memory edit` starts while the flag is on, against Python.

Each case runs the call through `mem-py` and then through a Rust `mem` that has no `mem-settle` beside it, so both
start `python -m memory_cli --bin mem-settle`. A `sitecustomize` records that start and ends it before it runs. The
ids `global-settle-flag`, `settle-flag-global` and `body-settle-flag-global` are the calls the binary used to hand
over.
"""

from __future__ import annotations

import json
import shutil
import sysconfig
import time
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from parity import driver_world
from parity.usage_parity import assert_same_outcome
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
)
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

# Record a start of `mem-settle` and end it there: the run itself is not under test.
HOOK = """import json, os, sys
log = os.environ.get('MEM_TEST_SETTLE_LOG')
if log and 'mem-settle' in sys.orig_argv:
    with open(log, 'a', encoding='utf-8') as f:
        f.write(json.dumps(sys.orig_argv[1:]) + '\\n')
    os._exit(0)
"""
START_LIMIT = 20.0  # seconds a detached start may take to be recorded
QUIET_WINDOW = 1.5  # as `tests/settle`: how long to wait before concluding that nothing was started
ENTRY = ["-P", "-m", "memory_cli", "--bin", "mem-settle"]


def record(claim: str, *extra: str) -> bytes:
    lines = ["---", "kind: lesson", f"claim: {claim}", "created: 2026-11-16", "observed: 1"]
    return "\n".join([*lines, "status: active", *extra, "---", "Body line.", ""]).encode()


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    built = Machine(tmp_path_factory.mktemp("settle-start-cli"))
    built.env = pinned_env(built)
    init_project(built)
    project, shared = built.project / ".memory", built.store / "memories"
    project.mkdir()
    shared.mkdir(parents=True)
    (built.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    (project / "p-plain.md").write_bytes(record("A plain project lesson"))
    (shared / "g-plain.md").write_bytes(record("A plain global lesson"))
    (built.root / "home" / "plain.md").write_bytes(b"A new body line.\n")
    return built


@pytest.fixture(scope="module")
def hook(tmp_path_factory) -> Path:
    folder = tmp_path_factory.mktemp("settle-start-hook")
    (folder / "sitecustomize.py").write_text(HOOK, encoding="utf-8", newline="\n")
    return folder


@pytest.fixture(scope="module")
def installed(tmp_path_factory) -> list[str]:
    """`mem` with the launcher that names its Python, also under `MEM_IMPL=rust-only`, and no `mem-settle`."""
    tools = driver_world.install(tmp_path_factory.mktemp("settle-start-bin"), entries=())
    launcher = tools.bin / driver_world.LAUNCHER
    if not launcher.exists():
        shutil.copy2(Path(sysconfig.get_path("scripts")) / driver_world.LAUNCHER, launcher)
    return [str(tools.binary("mem"))]


@pytest.fixture(scope="module")
def alone(tmp_path_factory) -> list[str]:
    """`mem` with nothing beside it: no program to start."""
    found = process_mode._rust_binaries()["mem"]
    target = tmp_path_factory.mktemp("settle-start-alone") / found.name
    shutil.copy2(found, target)
    return [str(target)]


def settle_state(*, judged: tuple[str, ...] = (), last_apply: float | None = None, raw: str = ""):
    """Setup: the state of an earlier settle run, so the written memory counts as new."""

    def setup(work: Path) -> None:
        state = {"judged": list(judged), "last_apply": last_apply, "acked": 0, "offered": None}
        folder = work / "home" / "store" / "memories"
        (folder / ".settle-state.json").write_text(raw or json.dumps(state), encoding="utf-8")

    return setup


def pipeline_record(work: Path) -> None:
    settle_state()(work)
    path = work / "home" / "store" / "memories" / "g-pipe.md"
    path.write_bytes(record("A lesson from a pipeline", "origin: pipeline"))


def remember(*extra: str) -> list[str]:
    return ["remember", "--kind", "lesson", "--claim", "A settle start lesson", *extra]


GLOBAL = remember("--global")
EDIT = ["memory", "edit", "g-plain", "--claim", "Fine new claim words here"]
ON = {"MEM_SETTLE_AUTO": "1"}


def starts(log: Path, expected: int) -> list[list[str]]:
    """The recorded starts, once `expected` of them are there; for none, after the quiet window."""
    deadline = time.monotonic() + (START_LIMIT if expected else QUIET_WINDOW)
    found: list[list[str]] = []
    while True:
        if log.exists():
            found = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
        if (expected and len(found) >= expected) or time.monotonic() > deadline:
            return found
        time.sleep(0.05)


def hooked(hook: Path, log: Path, env: dict[str, str]) -> dict[str, str]:
    return {**env, "PYTHONPATH": str(hook), "MEM_TEST_SETTLE_LOG": str(log)}


STARTED: dict[str, tuple[list[str], dict[str, str], str, list[str]]] = {
    "global-settle-flag": (GLOBAL, ON, "30.0", []),
    "settle-flag-global": (EDIT, ON, "30.0", []),
    "body-settle-flag-global": (
        ["memory", "edit", "g-plain", "--body-file", "../plain.md"],
        ON,
        "30.0",
        [],
    ),
    "minutes-and-claude": (
        GLOBAL,
        {**ON, "MEM_SETTLE_MINUTES": " 1_0 ", "MEM_SETTLE_CLAUDE": "some claude"},
        "10.0",
        ["--claude", "some claude"],
    ),
    "minutes-refused": (EDIT, {**ON, "MEM_SETTLE_MINUTES": "-1"}, "30.0", []),
    "sandbox": (GLOBAL, {**ON, "MEM_SANDBOX": "1"}, "30.0", []),
}


@pytest.mark.parametrize("case", list(STARTED))
def test_a_global_write_starts_the_run_python_starts(case, installed, hook, machine, tmp_path):
    args, env, minutes, tail = STARTED[case]
    log = tmp_path / "starts.log"
    calls = [Call(args, env=hooked(hook, log, env))]
    [(code, _, err)] = compare(installed, machine, tmp_path, calls, settle_state())
    assert code == 0, err
    store = str(tmp_path / "m" / "home" / "store")  # where `compare` runs the call
    found = starts(log, 2)  # Python's, then the binary's
    assert len(found) == 2 and found[0] == found[1], found
    assert found[1] == [*ENTRY, "run", "--minutes", minutes, "--store", store, *tail]


QUIET: dict[str, tuple[list[str], dict[str, str], Callable[[Path], None]]] = {
    "flag-off": (GLOBAL, {"MEM_SETTLE_AUTO": "0"}, settle_state()),
    "project-write": (remember(), ON, settle_state()),
    "project-edit": (
        ["memory", "edit", "p-plain", "--claim", "A new project claim"],
        ON,
        settle_state(),
    ),
    "pipeline-write": (remember("--global", "--origin", "pipeline"), ON, settle_state()),
    "pipeline-edit": (
        ["memory", "edit", "g-pipe", "--claim", "Fine new claim words here"],
        ON,
        pipeline_record,
    ),
    "quarantined-write": (
        remember(
            "--global", "--origin", "transcript", "--source", "session abc123 project 0123456789ab"
        ),
        ON,
        settle_state(),
    ),
    "recent-apply": (GLOBAL, ON, settle_state(last_apply=4e9)),
    "first-use": (GLOBAL, ON, lambda _: None),
    "state-unreadable": (EDIT, ON, settle_state(raw="not json")),
}


@pytest.mark.parametrize("case", list(QUIET))
def test_a_write_that_starts_no_run_in_python_starts_none(case, installed, hook, machine, tmp_path):
    args, env, setup = QUIET[case]
    log = tmp_path / "starts.log"
    calls = [Call(args, env=hooked(hook, log, env))]
    [(code, _, err)] = compare(installed, machine, tmp_path, calls, setup)
    assert code == 0, err
    assert starts(log, 0) == []


REFUSED = {
    "claim-already-there": [
        "remember", "--kind", "lesson", "--claim", "A plain global lesson", "--global",
    ],
    "edit-with-a-secret": ["memory", "edit", "g-plain", "--claim", "The key is ghp_" + "a" * 36],
    "edit-of-nothing": ["memory", "edit", "g-missing", "--claim", "Fine new claim words here"],
}  # fmt: skip


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refused_global_write_starts_no_run(case, installed, hook, machine, tmp_path):
    """A run pays for model sessions: only a write that was made may start one."""
    log = tmp_path / "starts.log"
    calls = [Call(REFUSED[case], env=hooked(hook, log, ON))]
    [(code, _, _)] = compare(installed, machine, tmp_path, calls, settle_state())
    assert code != 0
    assert starts(log, 0) == []


@pytest.mark.parametrize("args", [GLOBAL, EDIT], ids=["remember", "edit"])
def test_a_run_that_cannot_start_leaves_the_answer_as_python_gives_it(
    args, alone, hook, machine, tmp_path
):
    log = tmp_path / "starts.log"
    call = Call(args, env=hooked(hook, log, ON))
    work = reset(machine, tmp_path / "work")
    settle_state()(work)
    [python] = execute([str(LAUNCHER)], machine, work, [call])
    assert len(starts(log, 1)) == 1
    work = reset(machine, tmp_path / "work")
    settle_state()(work)
    [rust] = execute(alone, machine, work, [call])
    assert rust[0] == 0, rust[2]
    assert_same_outcome(args, rust, python)
    assert len(starts(log, 0)) == 1
