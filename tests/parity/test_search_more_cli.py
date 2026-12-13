"""`mem search --deep` and unreadable memory files, natively (Task 10h of the Rust port plan).

Each case runs the Rust binary with no `mem-py` beside it (a deferral fails) and `mem-py`, on one deterministic
machine with a data folder of its own, and compares exit code, stdout, stderr and the usage-log line (time left out).
The cases that must be handed over (a YAML error, a synthesis that does not load) run a binary with `mem-py` beside
it, and the lone binary shows the hand-over is the cause. Skipped when the Rust binary or `mem-py` is missing.
"""

from __future__ import annotations

import dataclasses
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
QUERIES = ["cache queue", "retry token", "vault shard index", "zzzz nothing", "lifetime probe"]
SYNTHESES = {
    "cache-notes": (
        "Cache notes",
        (
            "## Summary\n\nHow the cache and the queue fit together.\n\n"
            "## Retry queue\n\nA retry token guards the queue.\n\nSecond paragraph about vault.\n\n"
            "## Vault shard\n\nSources: [a](../knowledge/cache/a.md)\n\nindex of the shard vault\n"
        ),
    ),
    "another": (
        "Another",
        "## Summary\n\nnothing here\n\n## Queue\n\ncache queue retry words\n\n## Index\n\nvault\n",
    ),
}
DEEP_FLAGS = [
    ["--deep"],
    ["--deep", "--scope", "notes"],
    ["--deep", "--scope", "memories"],
    ["--deep", "--detail", "paths"],
    ["--deep", "--detail", "titles"],
    ["--deep", "--offset", "1"],
    ["--deep", "--limit", "1"],
    ["--deep", "--type", "knowledge"],
    ["--deep", "--topic", "cache"],
    ["--deep", "--links"],
    ["--deep", "--all-notes", "--all-memories"],
    ["--deep", "--also", "retry", "--also", "vault index"],
    ["--deep", "--handles"],
]
BAD_MEMORIES = {
    "bad-status": "---\nkind: lesson\nclaim: Probe has a bad status\nobserved: 1\nstatus: bogus\n---\n",
    "no-claim": "---\nkind: lesson\nobserved: 1\n---\n",
    "not-a-mapping": "---\n- a\n- b\n---\n",
    "no-frontmatter": "just text\n",
}


def synthesis_text(title: str, body: str) -> str:
    return f"---\ntitle: {title}\ntopics: [cache]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n{body}"


def write_syntheses(store: Path) -> None:
    folder = store / "syntheses"
    folder.mkdir(exist_ok=True)
    for handle, (title, body) in SYNTHESES.items():
        (folder / f"{handle}.md").write_text(
            synthesis_text(title, body), encoding="utf-8", newline="\n"
        )


@pytest.fixture(scope="module")
def deep_machine(tmp_path_factory):
    built = memory_search_store.build(
        tmp_path_factory.mktemp("search-more") / "machine", user_settings=True, broken=False
    )
    search_store.build(built.store, extra=30)
    write_syntheses(built.store)
    return built


@pytest.fixture(scope="module")
def bad_machine(tmp_path_factory):
    """Every memory folder holds the readable-but-invalid files of `BAD_MEMORIES` (a ValueError each)."""
    built = memory_search_store.build(
        tmp_path_factory.mktemp("search-more-bad") / "machine", user_settings=True, broken=False
    )
    search_store.build(built.store, extra=30)
    folders = [
        built.project / ".memory",
        built.home / "ws" / ".memory",
        built.home / "main-repo" / ".memory",
        built.store / "memories",
    ]
    for folder in folders:
        for handle, text in BAD_MEMORIES.items():
            (folder / f"zz-{handle}.md").write_text(text, encoding="utf-8", newline="\n")
    return built


@pytest.fixture(scope="module")
def yaml_machine(tmp_path_factory):
    """A YAML error in a memory file, and a synthesis that does not load: PyYAML words the first (an alias nothing anchors, which libyaml does not vouch for), Python the second."""
    built = memory_search_store.build(
        tmp_path_factory.mktemp("search-more-yaml") / "machine", user_settings=True, broken=False
    )
    search_store.build(built.store, extra=30)
    (built.project / ".memory" / "zz-yaml.md").write_text(
        "---\nclaim: *nothing\n---\n", encoding="utf-8", newline="\n"
    )
    return built


@pytest.fixture(scope="module")
def bad_synthesis_machine(tmp_path_factory):
    built = memory_search_store.build(
        tmp_path_factory.mktemp("search-more-synth") / "machine", user_settings=True, broken=False
    )
    search_store.build(built.store, extra=30)
    write_syntheses(built.store)
    (built.store / "syntheses" / "broken.md").write_text(
        "no frontmatter\n", encoding="utf-8", newline="\n"
    )
    return built


@pytest.fixture(scope="module")
def commands(mem_binary, tmp_path_factory):
    """`rust` is the binary alone, `handed` has `mem-py` beside it, `python` is the launcher."""
    if not LAUNCHER.is_file():
        pytest.skip("no mem-py launcher in this environment")
    lone = tmp_path_factory.mktemp("more-lone")
    shutil.copy2(mem_binary, lone / "mem")
    handed = tmp_path_factory.mktemp("more-handed")
    shutil.copy2(mem_binary, handed / "mem")
    place_launcher(handed)
    return {"python": [str(LAUNCHER)], "rust": [str(lone / "mem")], "handed": [str(handed / "mem")]}


def run(command: list[str], data: Path, args: list[str], machine, cwd: Path | None = None):
    environment = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    environment |= machine.env | {
        "MEM_TODAY": matching_store.TODAY.isoformat(),
        "MEM_TEST_CLOCK": "1",
        "MEM_TEST_PARENT_BUDGET_MS": "60000",
        "PYTHONUTF8": "1",
        "MEM_DATA": str(data),
    }
    done = subprocess.run(
        [*command, "search", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=environment,
        cwd=cwd or machine.project,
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


def agree(commands, machine, tmp_path, args, names=("rust", "python"), **where: Any):
    results = {name: run(commands[name], tmp_path / name, args, machine, **where) for name in names}
    assert results[names[0]] == results[names[1]]
    return results["python"]


@pytest.mark.parametrize("flags", DEEP_FLAGS, ids=[" ".join(f) for f in DEEP_FLAGS])
@pytest.mark.parametrize("query", QUERIES)
def test_deep_search_runs_natively(query, flags, commands, deep_machine, tmp_path):
    code, _, _, entries = agree(commands, deep_machine, tmp_path, [query, *flags])
    assert code == 0
    assert all(entry.get("deep") is True for entry in entries)


def test_deep_search_lists_the_syntheses_that_match(commands, deep_machine, tmp_path):
    _, out, _, entries = agree(commands, deep_machine, tmp_path, ["retry queue", "--deep"])
    assert "-- syntheses (extended versions) --\ns:" in out
    assert entries[0]["syntheses"]


@pytest.mark.parametrize("scope", ["all", "notes", "memories"])
@pytest.mark.parametrize("query", ["lifetime probe", "cache queue"])
def test_unreadable_memory_files_are_named_on_stderr_natively(
    query, scope, commands, bad_machine, tmp_path
):
    args = [query, "--scope", scope, "--all-memories", "--children"]
    _, _, err, _ = agree(commands, bad_machine, tmp_path, args)
    # a notes-only search reads no memory file
    assert ("mem: skipped .memory/zz-bad-status.md: " in err) == (scope != "notes")


@pytest.mark.parametrize("where", ["project", "home"])
def test_skipped_paths_follow_the_working_folder(where, commands, bad_machine, tmp_path):
    cwd = bad_machine.project if where == "project" else bad_machine.home
    agree(commands, bad_machine, tmp_path, ["lifetime probe"], cwd=cwd)


def test_a_yaml_error_in_a_memory_file_is_left_to_python(commands, yaml_machine, tmp_path):
    args = ["lifetime probe", "--scope", "memories"]
    agree(commands, yaml_machine, tmp_path / "handed", args, names=("handed", "python"))
    code, _, err, _ = run(commands["rust"], tmp_path / "lone", args, yaml_machine)
    assert (code != 0, "mem-py" in err) == (True, True)


def test_a_synthesis_that_does_not_load_is_left_to_python(
    commands, bad_synthesis_machine, tmp_path
):
    args = ["retry queue", "--deep"]
    agree(commands, bad_synthesis_machine, tmp_path / "handed", args, names=("handed", "python"))
    code, _, err, _ = run(commands["rust"], tmp_path / "lone", args, bad_synthesis_machine)
    assert (code != 0, "mem-py" in err) == (True, True)
    # without --deep the same store answers natively
    agree(commands, bad_synthesis_machine, tmp_path / "plain", ["retry queue"])


@pytest.mark.parametrize("which", ["unset", "missing"])
def test_deep_memories_search_needs_no_store(which, commands, deep_machine, tmp_path):
    """The memories-only search that runs without a store (Task 10f) takes `--deep` too."""
    env = dict(deep_machine.env)
    if which == "unset":
        env.pop("MEM_STORE")
    else:
        env["MEM_STORE"] = str(tmp_path / "no-such-store")
    stored = dataclasses.replace(deep_machine, env=env)
    code, _, _, entries = agree(
        commands, stored, tmp_path, ["cache", "--deep", "--scope", "memories"]
    )
    assert code == 0
    assert entries[0]["deep"] is True
