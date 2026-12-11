"""Differential test of the native `mem search` against the Python launcher (Task 10c3 of the Rust port plan).

Each case runs the Rust binary (with `mem-py` beside it, for what it hands over) and `mem-py` itself on one
deterministic machine (`memory_search_store`, plus the notes of `search_store` in its store), with a data folder of
its own, and compares exit code, stdout, stderr and the usage-log line it appended (the time left out). The matrix
crosses queries with the flags the binary answers by itself; one case per flag or condition it leaves to Python
shows the binary's output is Python's. A second, clean machine (no broken memory file, which makes the binary defer)
runs the matrix against a binary with no `mem-py` beside it, so a deferral there fails. Skipped when the Rust binary
or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sysconfig
from pathlib import Path
from typing import Any

import pytest
from parity import matching_store, memory_search_store, search_store
from parity.write_cli_world import place_launcher

pytestmark = pytest.mark.slow

LAUNCHER = Path(sysconfig.get_path("scripts")) / ("mem-py.exe" if os.name == "nt" else "mem-py")
QUERIES = ["cache queue", "lifetime probe", "retry token", "garcia cafe", "zzzz nothing", "the"]
NATIVE_FLAGS = [
    [],
    ["--limit", "2"],
    ["--limit", "1", "--offset", "1"],
    ["--offset", "50"],
    ["--scope", "notes"],
    ["--scope", "memories"],
    ["--scope", "memories", "--limit", "2"],
    ["--detail", "paths"],
    ["--detail", "snippet"],
    ["--detail", "titles"],
    ["--detail", "facts"],
    ["--detail", "summary"],
    ["--handles"],
    ["--all-notes"],
    ["--all-memories"],
    ["--all-memories", "--scope", "memories", "--handles"],
    ["--children"],
    ["--links"],
    ["--links", "--detail", "paths", "--all-notes"],
    ["--also", "vault shard"],
    ["--also", "retry", "--also", "index lock", "--limit", "3"],
    ["--type", "knowledge"],
    ["--topic", "cache"],
    ["--kind", "paper", "--level", "basic"],
    ["--status", "active", "--confidence", "high"],
    ["--superseded"],
]
DEFERRED = {
    "project": ["--project", "kid-a"],
    "all-projects": ["--all-projects"],
    "deep": ["--deep"],
    "abbreviation": ["--lim", "2"],
    "dashes-alone": ["--"],
    "dashes-then-limit": ["--", "--limit", "3"],
    "second-dashes": ["--", "--", "retry"],
    "dashes-after-value-option": ["--also", "--", "retry"],
    "query-before-dashes": ["retry", "--", "cache"],
    "bad-limit": ["--limit", "0"],
    "bad-offset": ["--offset", "x"],
    "links-with-offset": ["--links", "--offset", "1"],
    "bad-scope": ["--scope", "bogus"],
    "empty-word-also": ["--also", "!!!"],
}


@pytest.fixture(scope="module")
def machine(tmp_path_factory):
    root = tmp_path_factory.mktemp("search-cli")
    built = memory_search_store.build(root / "machine", user_settings=True)
    search_store.build(built.store, extra=30)
    return built


@pytest.fixture(scope="module")
def clean_machine(tmp_path_factory):
    """The same machine without its unreadable memory files: nothing is left for the binary to hand to Python."""
    root = tmp_path_factory.mktemp("search-cli-clean")
    built = memory_search_store.build(root / "machine", user_settings=True, broken=False)
    search_store.build(built.store, extra=30)
    return built


@pytest.fixture(scope="module")
def lone_commands(mem_binary, tmp_path_factory):
    """The binary with no `mem-py` beside it: a search it defers fails, so a passing case ran natively."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("lone-bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    return {"python": [str(LAUNCHER)], "rust": [str(bin_dir / "mem")]}


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    bin_dir = tmp_path_factory.mktemp("bin")
    shutil.copy2(mem_binary, bin_dir / "mem")
    place_launcher(bin_dir)
    return {"python": [str(LAUNCHER)], "rust": [str(bin_dir / "mem")]}


def run(command: list[str], data: Path, args: list[str], cwd: Path, environment: dict[str, str]):
    done = subprocess.run(
        [*command, "search", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=environment | {"MEM_DATA": str(data)},
        cwd=cwd,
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


def same_output(commands, machine, tmp_path, args, **where: Any):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        # A loaded runner must not drop a parent at the product budget (0.25 s) on one side only.
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        # Python on Windows crashes printing non-cp1252 text (U+FB01) to a pipe: a defect outside this port.
        "PYTHONUTF8": "1",
    }
    environment |= where.get("env") or {}
    results = {
        name: run(command, tmp_path / name, args, where.get("cwd") or machine.project, environment)
        for name, command in commands.items()
    }
    assert results["rust"] == results["python"]
    return results["python"]


@pytest.mark.parametrize("flags", NATIVE_FLAGS, ids=[" ".join(f) or "plain" for f in NATIVE_FLAGS])
@pytest.mark.parametrize("query", QUERIES)
def test_native_search_prints_what_python_prints(query, flags, commands, machine, tmp_path):
    code, _, _, entries = same_output(commands, machine, tmp_path, [query, *flags])
    assert code == 0
    assert len(entries) == 1 + flags.count("--also")


@pytest.mark.parametrize("flags", NATIVE_FLAGS, ids=[" ".join(f) or "plain" for f in NATIVE_FLAGS])
@pytest.mark.parametrize("query", QUERIES)
def test_memories_search_runs_natively(query, flags, lone_commands, clean_machine, tmp_path):
    code, _, _, entries = same_output(lone_commands, clean_machine, tmp_path, [query, *flags])
    assert code == 0
    assert len(entries) == 1 + flags.count("--also")


def test_search_links_count_reference_definitions(lone_commands, clean_machine, tmp_path):
    """`links.md` reaches `ref-only.md` only through a reference definition, which search (unlike `check`) follows."""
    _, out, _, _ = same_output(
        lone_commands,
        clean_machine,
        tmp_path,
        ["linking", "--links", "--detail", "paths", "--scope", "notes"],
    )
    assert "knowledge/cache/ref-only.md" in out


def test_a_skipped_memory_file_is_left_to_python(
    commands, machine, clean_machine, lone_commands, tmp_path
):
    """The one thing the clean machine cannot show: Python words the skipped-file lines, so the binary defers; the
    same call on the clean machine runs natively, so the skipped file, not the arguments, is the cause."""
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
    }
    lone = lone_commands["rust"]
    for scope in ("memories", "all"):
        args = ["lifetime probe", "--scope", scope, "--all-memories"]
        same_output(commands, machine, tmp_path / scope, args)
        broken = run(
            lone, tmp_path / scope / "lone", args, machine.project, environment | machine.env
        )
        assert (broken[0] != 0, "mem-py" in broken[2]) == (True, True)
        clean = run(
            lone,
            tmp_path / scope / "clean",
            args,
            clean_machine.project,
            environment | clean_machine.env,
        )
        assert (clean[0], "mem-py" in clean[2]) == (0, False)


def test_the_matrix_prints_something(commands, machine, tmp_path):
    _, out, _, _ = same_output(commands, machine, tmp_path, ["cache queue", "--all-memories"])
    assert "cache" in out


@pytest.mark.parametrize("where", ["project", "home"])
def test_working_folder_does_not_change_agreement(where, commands, machine, tmp_path):
    cwd = machine.project if where == "project" else machine.home
    same_output(commands, machine, tmp_path, ["lifetime probe", "--all-memories"], cwd=cwd)


@pytest.mark.parametrize(
    "args",
    [
        ["--", "cache queue"],
        ["--scope", "memories", "--limit", "3", "--", "cache"],
        ["--", "-dash-query"],
        ["--also", "retry", "--", "cache queue"],
        ["--", "cache", "--limit", "3"],
        ["--"],
    ],
    ids=["query", "options-before", "dash-query", "also", "limit-after", "alone"],
)
def test_double_dash_calls_print_pythons_output(args, commands, machine, tmp_path):
    same_output(commands, machine, tmp_path, args)


@pytest.mark.parametrize("name", list(DEFERRED))
def test_deferred_calls_print_pythons_output(name, commands, machine, tmp_path):
    same_output(commands, machine, tmp_path, ["cache queue", *DEFERRED[name]])


@pytest.mark.parametrize(
    ("args", "env"),
    [
        ([""], None),
        (["!!!"], None),
        (["cache"], {"MEM_SANDBOX": "1"}),
        (["cache"], {"MEM_TODAY": "not-a-day"}),
        (["cache"], {"MEM_STORE": "/nonexistent-store-folder"}),
    ],
    ids=["empty-query", "no-words", "sandbox", "bad-clock-pin", "store-missing"],
)
def test_other_conditions_print_pythons_output(args, env, commands, machine, tmp_path):
    same_output(commands, machine, tmp_path, args, env=env)


@pytest.mark.skipif(os.name == "nt", reason="the stand-in for git is a shell script")
@pytest.mark.parametrize("git", ["working", "failing"])
def test_a_parent_marks_follow_git_and_every_record_when_git_cannot_say(git, commands, tmp_path):
    """Python's `marked_tracked(failed=None)` marks every record of a parent `from repository` when `git ls-files`
    fails, and only the tracked ones when it answers. (`machine` holds unreadable files, which Python answers.)"""
    home = tmp_path / "home"
    parent = home / "repo"
    project = parent / "proj"
    for folder in (parent, project):
        (folder / ".memory").mkdir(parents=True)
        matching_store.write_memory(
            folder / ".memory", "tracked-one", {"claim": "Probe alpha routes retries"}
        )
        matching_store.write_memory(
            folder / ".memory",
            "loose-two",
            {
                "claim": "Probe beta routes retries",
                "origin": "transcript",
                "owner_confirmed": "2026-11-01",
            },
        )
    subprocess.run(["git", "-C", str(parent), "init", "-q"], check=True, capture_output=True)
    subprocess.run(["git", "-C", str(parent), "add", ".memory/tracked-one.md"], check=True)
    subprocess.run(["git", "-C", str(project), "init", "-q"], check=True, capture_output=True)
    store = home / "store"
    (store / "memories").mkdir(parents=True)
    shim = tmp_path / "shim"
    shim.mkdir()
    real = shutil.which("git")
    (shim / "git").write_text(
        f'#!/bin/sh\ncase "$*" in *ls-files*) exit 1;; esac\nexec "{real}" "$@"\n',
        encoding="utf-8",
    )
    (shim / "git").chmod(0o755)
    path = os.environ["PATH"] if git == "working" else f"{shim}{os.pathsep}{os.environ['PATH']}"
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= {
        "PATH": path,
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_DATA_HOME": str(home / "share"),
        "MEM_STORE": str(store),
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
    }
    results = {
        name: run(command, tmp_path / name, ["probe", "--scope", "memories"], project, environment)
        for name, command in commands.items()
    }
    assert results["rust"] == results["python"]
    out = results["python"][1]
    assert "-- memories (parent: repo) --" in out
    parent_lines = out.split("-- memories (parent: repo) --")[1].splitlines()[1:3]
    marked = {line.split("\t")[0]: "from repository" in line for line in parent_lines}
    assert marked == {"m:tracked-one": True, "m:loose-two": git == "failing"}


def test_the_usage_log_time_is_pinned_by_the_test_clock_in_both(commands, machine, tmp_path):
    """`MEM_TEST_NOW` with `MEM_TEST_CLOCK=1` sets the `t` of the usage line, in Python and in the binary."""
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_NOW": "1796544000",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
    }
    for name, command in commands.items():
        data = tmp_path / name
        done = subprocess.run(
            [*command, "search", QUERIES[0]],
            capture_output=True,
            env=environment | {"MEM_DATA": str(data)},
            cwd=machine.project,
            check=False,
            timeout=120,
        )
        assert done.returncode == 0, done.stderr
        lines = (data / "usage" / "log.jsonl").read_text("utf-8").splitlines()
        assert json.loads(lines[0])["t"] == "2026-12-06T08:00:00Z", name
