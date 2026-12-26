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
from parity.write_cli_world import LAUNCHER, snapshot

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
    """`rust` is the binary alone, `python` is the launcher."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    lone = tmp_path_factory.mktemp("nostore-lone")
    shutil.copy2(mem_binary, lone / "mem")
    return {"python": [str(LAUNCHER)], "rust": [str(lone / "mem")]}


def run(  # ruff: ignore[too-many-arguments]
    command: list[str],
    data: Path,
    args: list[str],
    machine,
    store: str | None,
    *,
    verb: str = "search",
    via_root: bool = False,
    env_store: str | None = None,
):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
        "MEM_DATA": str(data),
    }
    root_option: list[str] = []
    if store is None:
        environment.pop("MEM_STORE")
    elif via_root:
        environment.pop("MEM_STORE")
        root_option = ["--root", store]
        if env_store is not None:
            environment["MEM_STORE"] = env_store
    else:
        environment["MEM_STORE"] = store
    done = subprocess.run(
        [*command, *root_option, verb, *args],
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
def test_other_calls_without_a_store_are_refused_natively(which, args, commands, machine, tmp_path):
    """Only a memories search skips the store; the rest is a refusal with the same bytes, worded natively for a
    store that is unset, a missing path or a file."""
    store = stores(machine, tmp_path)[which]
    python = run(commands["python"], tmp_path / "python", args, machine, store)
    lone = run(commands["rust"], tmp_path / "lone", args, machine, store)
    assert lone == python
    assert python[0] == 2 and python[2].startswith("mem: ")


def store_shapes(machine, tmp_path: Path) -> dict[str, str]:
    """Paths that are no store folder (and two that are one), as Python prints them back."""
    a_file = tmp_path / "a-file"
    a_file.write_text("x", encoding="utf-8")
    dangling = tmp_path / "dangling"
    if not dangling.is_symlink():
        dangling.symlink_to(tmp_path / "gone")
    a_link = tmp_path / "a-link"
    if not a_link.is_symlink():
        a_link.symlink_to(machine.store)
    return {
        "missing": str(tmp_path / "nope"),
        "file": str(a_file),
        "file-with-a-slash": f"{a_file}/",
        "dangling-symlink": str(dangling),
        "symlink-to-a-folder": str(a_link),
        "empty-root-non-utf8-env": "",
        "trailing-slash": f"{tmp_path / 'nope'}/",
        "doubled-slashes": f"{tmp_path}//nope/./x",
        "relative": "nope",
        "dot-parts": "./nope/../nope2",
        "empty": "",
        "non-utf8": f"{tmp_path}/\udcff",
    }


SHAPES = [
    "missing",
    "file",
    "file-with-a-slash",
    "dangling-symlink",
    "symlink-to-a-folder",
    "trailing-slash",
    "doubled-slashes",
    "relative",
    "dot-parts",
    "empty",
    "non-utf8",
]
# not refusals: the symlink is a folder the command runs on; the last is no shape of one store path
NOT_REFUSALS = {"symlink-to-a-folder", "empty-root-non-utf8-env"}


# every native command that needs a store folder, each with a call Python accepts
STORE_CALLS = {
    "index": ("index", []),
    "check": ("check", []),
    "stats": ("stats", []),
    "topics": ("topics", []),
    "review": ("review", []),
    "find": ("find", ["--type", "knowledge"]),
    "search": ("search", ["cache queue"]),
    "synthesis-list": ("synthesis", ["list"]),
    "synthesis-split-status": ("synthesis", ["split", "--status"]),
    "synthesis-integrate": ("synthesis", ["integrate", "--candidates"]),
    # a note path is no handle: without a store folder Python refuses it, as it does the others
    "show-a-note": ("show", ["knowledge/cache/x.md"]),
}
# on Windows pathlib rewrites a path with `/` in it (separators, doubled ones, dot parts); the port does not print
# such a path as Python does there and leaves it to Python
NOT_PRINTED = (
    {"file-with-a-slash", "trailing-slash", "doubled-slashes", "dot-parts"}
    if os.name == "nt"
    else set()
)
# Most calls read the store path in the one resolver (`resolve_store`, then `store_folder_refusing` in
# `rust/mem/src/cli.rs`), which never looks at the command: every shape on one of them (`index`). `search` and `show`
# of a note decide on `is_dir` themselves (`read/search.rs`, `read/show.rs`) and so meet every shape too; every
# call meets the two shapes it must tell apart (a path that is missing, a file).
CALLS_WITH_EVERY_SHAPE = {"index", "search", "show-a-note"}
SHAPES_OF_EVERY_CALL = {"missing", "file"}
CASES = [
    (c, s, r)
    for c in STORE_CALLS
    for s in SHAPES
    if s != "non-utf8" and s not in NOT_REFUSALS and s not in NOT_PRINTED
    if c in CALLS_WITH_EVERY_SHAPE or s in SHAPES_OF_EVERY_CALL
    for r in (False, True)
]
HAND_OVERS = [
    (c, s, r)
    for c, s in [
        *[(c, "non-utf8") for c in STORE_CALLS],
        *[(c, s) for c in STORE_CALLS for s in SHAPES if s in NOT_PRINTED],
    ]
    for r in (False, True)
] + [
    # an empty `--root` names no store, so a `MEM_STORE` that is no text still decides
    (c, "empty-root-non-utf8-env", True)
    for c in STORE_CALLS
]


def written(*roots: Path) -> dict:
    """Every file and folder with its bytes, as the write worlds snapshot them, less the Rust run's own data folder."""
    return {
        f"{i}/{path}": content
        for i, root in enumerate(roots)
        for path, content in snapshot(root).items()
        if not path.startswith("rust/")
    }


def attempt(commands, name: str, case, machine, tmp_path: Path):
    call, shape, via_root = case
    verb, args = STORE_CALLS[call]
    store = store_shapes(machine, tmp_path)[shape]
    env_store = f"{tmp_path}/\udcff" if shape == "empty-root-non-utf8-env" else None
    return run(
        commands[name],
        tmp_path / name,
        args,
        machine,
        store,
        verb=verb,
        via_root=via_root,
        env_store=env_store,
    )


@pytest.mark.parametrize("case", CASES, ids=lambda c: f"{c[0]}-{c[1]}-{'root' if c[2] else 'env'}")
def test_a_store_path_that_is_no_folder_is_refused_as_python_refuses_it(
    case, commands, machine, tmp_path
):
    """Same stderr, exit code and usage log for every command that needs the store; nothing is written."""
    python = attempt(commands, "python", case, machine, tmp_path)
    store_shapes(machine, tmp_path)
    before = written(tmp_path, machine.home)
    assert attempt(commands, "rust", case, machine, tmp_path) == python
    assert written(tmp_path, machine.home) == before


@pytest.mark.parametrize(
    "case", HAND_OVERS, ids=lambda c: f"{c[0]}-{c[1]}-{'root' if c[2] else 'env'}"
)
def test_a_store_path_that_cannot_be_worded_is_answered_before_any_write(
    case, commands, machine, tmp_path
):
    """A `MEM_STORE` that is no text is refused by the binary; any other such path is Python's to word."""
    _, shape, via_root = case
    variable = shape == "empty-root-non-utf8-env" or (shape == "non-utf8" and not via_root)
    store_shapes(machine, tmp_path)
    before = written(tmp_path, machine.home)
    code, _, err, _ = attempt(commands, "rust", case, machine, tmp_path)
    if variable:
        assert code == 2 and "MEM_STORE is not UTF-8 text" in err and "mem-py" not in err, err
    else:
        assert code != 0 and "mem-py" in err, (code, err)
    assert written(tmp_path, machine.home) == before


@pytest.mark.parametrize("via_root", [False, True], ids=["env", "root"])
@pytest.mark.parametrize("call", STORE_CALLS)
def test_a_store_that_is_a_symlink_to_a_folder_runs_as_in_python(
    call, via_root, commands, machine, tmp_path
):
    """Not a refusal: the command runs on the linked store and answers as Python does."""
    case = (call, "symlink-to-a-folder", via_root)
    python = attempt(commands, "python", case, machine, tmp_path)
    assert attempt(commands, "rust", case, machine, tmp_path) == python
    assert python[0] != 2


@pytest.mark.parametrize("call", ["index", "search"])
@pytest.mark.parametrize("pair", ["root-missing-env-file", "root-file-env-missing"])
def test_the_root_wins_over_the_store_variable(call, pair, commands, machine, tmp_path):
    """Both set: `--root` decides, whichever way the variable points; refused as Python refuses it."""
    shapes = store_shapes(machine, tmp_path)
    root, env_store = (
        (shapes["missing"], shapes["file"])
        if pair == "root-missing-env-file"
        else (shapes["file"], shapes["missing"])
    )
    verb, args = STORE_CALLS[call]
    python, rust = (
        run(
            commands[name],
            tmp_path / name,
            args,
            machine,
            root,
            verb=verb,
            via_root=True,
            env_store=env_store,
        )
        for name in ("python", "rust")
    )
    assert rust == python
    assert python[0] == 2 and python[2].startswith("mem: ")
    assert ("is not a folder" in python[2]) == (pair == "root-file-env-missing")
