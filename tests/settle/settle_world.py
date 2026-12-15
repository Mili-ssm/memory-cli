"""A settle store with a fake `claude`, and the calls both settle test files share: the run in-process through
`settle.main` (the `mem` calls dispatched in-process too) or as a real `bin/mem-settle` process."""

import json
import os
import subprocess
from pathlib import Path
from types import SimpleNamespace

import pytest
from memory_cli import mem
from memory_cli.core import mem_child, resources
from memory_cli.entry import settle
from memory_cli.settle import state as settle_state
from support.fakes import claude as claude_fake
from support.launch import inprocess_mem, run_entry, unique_run_folders
from support.waiting import wait_until

SETTLE = resources.mem_command("mem-settle")
OLD, NEW = (
    "Use the build cache for every release build.",
    "Use the build cache for every release build today.",
)


def supersede_all(reason):
    """The step of a session that judges every pair in `pairs.json` as superseded, as the real one writes `verdicts.json`."""
    py = (
        'pairs = json.load(open("pairs.json"))\n'
        'json.dump([{"a": p["a"], "b": p["b"], "decision": "supersede", "reason": %r} for p in pairs],'
        ' open("verdicts.json", "w"))'
    )
    return py % reason


MODES = {  # what `settle_run` and `settle_process` ask of the session
    "good": {"py": supersede_all("the newer one corrects it"), "result": "2"},
    "nofile": {"result": "2"},
    "badjson": {"write": {"verdicts.json": "not json"}, "result": "2"},
    "error": {"error": True, "result": "boom", "cost": 0.02},
}


def put(folder, handle, claim, created):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / f"{handle}.md").write_text(
        f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: 1\nstatus: active\n---\n",
        encoding="utf-8",
    )


@pytest.fixture
def world(tmp_path, monkeypatch):
    monkeypatch.setattr(
        mem_child, "mem", inprocess_mem
    )  # what `settle` looks up as `mem_child.mem`
    unique_run_folders(monkeypatch)
    store = tmp_path / "store"
    assert mem.main(["init", str(store)]) == 0
    folder = store / "memories"
    folder.mkdir(exist_ok=True)
    claude = claude_fake.install(tmp_path, monkeypatch)
    claude.plan(default=MODES["good"])
    monkeypatch.setenv("MEM_STORE", str(store))
    monkeypatch.setenv("HOME", str(tmp_path))

    w = SimpleNamespace()
    w.store, w.folder, w.claude, w.fake, w.tmp = store, folder, claude, claude.binary, tmp_path
    w.state = settle_state.settle_dir(Path(os.environ["MEM_DATA"]), store)
    w.monkeypatch = monkeypatch
    return w


def seed(w, new=True):
    """An old memory judged by the first use, then (optionally) a new look-alike."""
    put(w.folder, "old-one", OLD, "2026-11-01")
    assert mem.main(["--root", str(w.store), "settle", "log"]) == 0
    if new:
        put(w.folder, "new-one", NEW, "2026-11-16")


def settle_main(*argv):
    """`settle.main(argv)` in-process; `--runner` pins `MEM_RUNNER` on purpose, so it may differ afterwards."""
    return run_entry(settle.main, list(argv), sets=("MEM_RUNNER",) if "--runner" in argv else ())


def settle_run(w, *args, mode="good", env=None):
    w.claude.plan(default=MODES[mode])
    for name, value in (env or {}).items():
        w.monkeypatch.setenv(name, value)
    return settle_main("run", "--store", str(w.store), "--claude", str(w.fake), *args)


def settle_process(w, *args, mode="good", env=None):
    """The same call as a real `bin/mem-settle` process."""
    w.claude.plan(default=MODES[mode])
    return subprocess.run(
        [*SETTLE, *args],
        env={**os.environ, **(env or {})},
        capture_output=True,
        text=True,
        check=False,
    )


def calls(w):
    return len(w.claude.calls)


def status(w):
    return json.loads((w.state / "status.json").read_text())


def wait_status(w, seconds=30):
    refusals = 0

    def done():
        nonlocal refusals
        try:
            if not (w.state / "status.json").exists():
                return False
            state = status(w).get("state")
        except PermissionError:
            # Windows refuses a read while the run replaces the file: read it again on the next tick;
            # a refusal lasting 50 ticks in a row is a real fault and surfaces with its cause
            refusals += 1
            if refusals >= 50:
                raise
            return False
        refusals = 0
        return state in {"ok", "failed"}

    return wait_until(done, timeout=seconds, interval=0.1, message="the settle run never finished")


def text_of(w, capsys):
    capsys.readouterr()
    assert mem.main(["--root", str(w.store), "session-index"]) == 0
    return capsys.readouterr().out


@pytest.fixture
def on(monkeypatch, world):
    monkeypatch.setenv(settle_state.ENV_FLAG, "1")
    monkeypatch.setenv(settle_state.ENV_MINUTES, "30")
    monkeypatch.setenv(settle_state.ENV_CLAUDE, str(world.fake))


def remember(w, *extra, claim=NEW):
    return mem.main([
        "--root",
        str(w.store),
        "remember",
        "--global",
        "--kind",
        "lesson",
        "--claim",
        claim,
        *extra,
    ])
