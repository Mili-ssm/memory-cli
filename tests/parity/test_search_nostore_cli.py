"""A memories-only `mem search` runs without a store folder, natively (Task 10f of the Rust port plan).

Python's `_memories_need_no_store` lets `--scope memories` run when no store is set, the store folder is missing
or the store is a file; any other scope refuses. Each case runs the Rust binary with no `mem-py` beside it (a
deferral fails) and `mem-py`, and compares exit code, stdout, stderr and the usage-log line (time left out).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity import matching_store, memory_search_store
from parity.write_cli_world import LAUNCHER, place_launcher

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

QUERIES = ["cache queue", "lifetime probe", "zzzz nothing"]


@pytest.fixture(scope="module")
def machine(tmp_path_factory):
    return memory_search_store.build(
        tmp_path_factory.mktemp("search-nostore") / "machine", user_settings=True, broken=False
    )


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """`rust` is the binary alone, `handed` has `mem-py` beside it, `python` is the launcher."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    lone = tmp_path_factory.mktemp("nostore-lone")
    shutil.copy2(mem_binary, lone / "mem")
    handed = tmp_path_factory.mktemp("nostore-handed")
    shutil.copy2(mem_binary, handed / "mem")
    place_launcher(handed)
    return {"python": [str(LAUNCHER)], "rust": [str(lone / "mem")], "handed": [str(handed / "mem")]}


def run(command: list[str], data: Path, args: list[str], machine, store: str | None):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
        "MEM_DATA": str(data),
    }
    if store is None:
        environment.pop("MEM_STORE")
    else:
        environment["MEM_STORE"] = store
    done = subprocess.run(
        [*command, "search", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=environment,
        cwd=machine.project,
        check=False,
        timeout=120,
    )
    log = data / "usage" / "log.jsonl"
    entries = (
        [json.loads(line) for line in log.read_text("utf-8").splitlines()] if log.is_file() else []
    )
    for entry in entries:
        entry.pop("t", None)
    return done.returncode, done.stdout, done.stderr, entries


def stores(machine, tmp_path: Path) -> dict[str, str | None]:
    a_file = tmp_path / "a-file"
    a_file.write_text("x", encoding="utf-8")
    return {"unset": None, "missing": str(tmp_path / "nope"), "file": str(a_file)}


MEMORY_CALLS = [
    [query, "--scope", "memories", *flags]
    for query in QUERIES
    for flags in ([], ["--detail", "paths"], ["--all-memories", "--limit", "2"], ["--children"])
]


@pytest.mark.parametrize("which", ["unset", "missing", "file"])
@pytest.mark.parametrize("args", MEMORY_CALLS, ids=" ".join)
def test_memories_search_without_a_store_runs_natively(which, args, commands, machine, tmp_path):
    store = stores(machine, tmp_path)[which]
    results = {
        name: run(commands[name], tmp_path / name, args, machine, store)
        for name in ("python", "rust")
    }
    assert results["rust"] == results["python"]
    assert results["python"][0] == 0
    assert len(results["python"][3]) == 1


@pytest.mark.parametrize("which", ["unset", "missing", "file"])
@pytest.mark.parametrize(
    "args",
    [
        ["cache queue"],
        ["cache queue", "--scope", "notes"],
    ],
    ids=["all", "notes"],
)
def test_other_calls_without_a_store_are_refused_natively_or_left_to_python(
    which, args, commands, machine, tmp_path
):
    """Only a memories search skips the store; the rest is a refusal with the same bytes. A world that names no
    store at all is refused by the lone binary; a store that is a missing or non-folder path is Python's wording,
    which the lone binary cannot answer: it fails for want of `mem-py`."""
    store = stores(machine, tmp_path)[which]
    python = run(commands["python"], tmp_path / "python", args, machine, store)
    handed = run(commands["handed"], tmp_path / "handed", args, machine, store)
    assert handed == python
    lone = run(commands["rust"], tmp_path / "lone", args, machine, store)
    if which == "unset":
        assert lone == python
    else:
        assert (lone[0] != 0, "mem-py" in lone[2]) == (True, True)
