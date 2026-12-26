"""Differential test of the rules block of the session start text (Task 10d1 of the Rust port plan).

The hidden `mem __session-rules` entry prints the block's lines, its numbers (`rules`, `rules_left`, `rules_chars`) and the
"Got worse" lines for a project and a global folder. The same come from `commands.hooks` (`_index_choose_rules`,
`_index_rules_block`, `_index_worse_line`), the real functions in this process, with the memories marked as session
start marks them (`records.tracked_memories(project)`, git failing marks nothing). Both must agree on every layout,
digest state, limit and git state below.

Where Rust cannot read what Python reads, the entry says `unsupported` and the caller defers to Python: a digest file
with `NaN`, `Infinity`, a lone surrogate escape, a number out of range or nesting deeper than 128 (see
`test_a_digest_only_python_reads_is_left_to_python`). Skipped when the Rust binary cannot be built or found
(`MEM_RUST_BIN`).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.commands import common, hooks
from memory_cli.memories import records
from parity import corpus, rules_store

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

TODAY = rules_store.TODAY
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]


@dataclass(frozen=True)
class Machine:
    """A home with a project, a global folder and a data folder holding the digest file."""

    root: Path
    project: Path | None
    global_: Path
    data: Path


def run_git(folder: Path, *args: str) -> None:
    subprocess.run([*GIT, "-C", str(folder), *args], check=True, capture_output=True)


@pytest.fixture(scope="module")
def stores(tmp_path_factory) -> dict[str, tuple[Path, Path]]:
    """Name -> (project root, global folder)."""
    root = tmp_path_factory.mktemp("rules")
    found = {}
    for name, builder in (("layouts", rules_store.layouts_store), ("big", rules_store.big_store)):
        project, global_ = root / name / "project", root / name / "memories"
        builder(project / ".memory", global_)
        found[name] = (project, global_)
    corpus.build(root / "corpus")
    found["corpus"] = (root / "none", root / "corpus" / "memories")
    return found


def machine(tmp_path: Path, stores, name: str, digest: str | None, git: str = "plain") -> Machine:
    """A copy of a store with its digest and the git state of the project."""
    source_project, source_global = stores[name]
    root = tmp_path / "m"
    project = root / "project" if source_project.is_dir() else None
    if project is not None:
        shutil.copytree(source_project, project)
        prepare_git(project, git)
    global_ = root / "memories"
    shutil.copytree(source_global, global_)
    data = root / "data"
    data.mkdir()
    if digest is not None:
        rules_store.write_digest(data, global_, digest)
    return Machine(root, project, global_, data)


def prepare_git(project: Path, mode: str) -> None:
    files = sorted((project / ".memory").glob("*.md"))
    if mode in {"partial", "untracked", "missing", "broken"}:
        run_git(project, "init", "-q")
    if mode in {"partial", "missing"}:
        run_git(project, "add", *[f".memory/{f.name}" for f in files[::2]])
    if mode == "gitlink":
        (project / ".memory" / ".git").mkdir()
    if mode == "broken":
        (project / ".git").unlink(missing_ok=True) if (
            project / ".git"
        ).is_file() else shutil.rmtree(project / ".git")
        (project / ".git").write_text("gitdir: /nowhere\n", encoding="utf-8")


def environment(m: Machine, layout: str | None, off: bool, path: str) -> dict[str, str]:
    env = {"PATH": path, "HOME": str(m.root / "home"), "MEM_DATA": str(m.data)}
    env |= {"MEM_TODAY": TODAY.isoformat(), "MEM_TEST_CLOCK": "1"}
    if layout is not None:
        env["MEM_RULES_LAYOUT"] = layout
    if off:
        env["MEM_LOADED_RULES"] = "off"
    return env


def python_rules(m: Machine, env: dict[str, str], monkeypatch) -> dict[str, Any]:
    """`session_index`'s rules steps, with the real hooks functions."""
    for name in list(os.environ):
        if name.startswith("MEM_") or name in {"XDG_STATE_HOME", "LOCALAPPDATA"}:
            monkeypatch.delenv(name)
    for name, value in env.items():
        monkeypatch.setenv(name, value)
    loaded_global = records.load_memories(m.global_, "global")
    loaded_project: list = []
    if m.project is not None:
        loaded_project = records.mark_repository(
            records.load_memories(m.project / ".memory", "project"),
            records.tracked_memories(m.project),
        )
    stats: dict[str, int] = {}
    rules_off = common._rules_off()
    choice = None if rules_off else hooks._index_choose_rules(loaded_project, loaded_global, TODAY)
    worse = hooks._index_worse_line(loaded_project, loaded_global, TODAY, choice)
    if rules_off:
        stats.update(rules=0, rules_left=0, rules_chars=0)
    lines = hooks._index_rules_block(choice, loaded_global, TODAY, stats)
    return {"unsupported": None, "lines": lines, "stats": stats, "worse": worse}


def rust_rules(binary: Path, m: Machine, env: dict[str, str]) -> dict[str, Any]:
    args = ["__session-rules", "--global", str(m.global_)]
    if m.project is not None:
        args += ["--project", str(m.project)]
    done = subprocess.run(
        [str(binary), *args], env=env, capture_output=True, check=False, timeout=120
    )
    assert done.returncode == 0, done.stderr.decode()
    return json.loads(done.stdout)


DIGESTS = [None, "fresh", "partial", "long-headings", "broken", "empty", "list", "bad-entries"]
LAYOUTS = [None, "flat", "grouped", "digest", "other"]


class Rules:
    """What a test needs to build a machine and compare the two engines on it."""

    def __init__(self, binary: Path, stores, tmp_path: Path, monkeypatch) -> None:
        self.binary, self.stores, self.tmp_path, self.monkeypatch = (
            binary,
            stores,
            tmp_path,
            monkeypatch,
        )

    def machine(self, name: str, digest: str | None, git: str = "plain", sub: str = "m") -> Machine:
        return machine(self.tmp_path / sub, self.stores, name, digest, git)

    def agree(self, m: Machine, *, layout=None, off=False, path=None) -> dict[str, Any]:
        env = environment(m, layout, off, os.environ["PATH"] if path is None else path)
        expected = python_rules(m, env, self.monkeypatch)
        found = rust_rules(self.binary, m, env)
        assert found["unsupported"] is None, found
        assert found == expected
        return found


@pytest.fixture
def rules(mem_binary, stores, tmp_path, monkeypatch) -> Rules:
    return Rules(mem_binary, stores, tmp_path, monkeypatch)


@pytest.mark.parametrize("digest", DIGESTS, ids=str)
@pytest.mark.parametrize("layout", LAYOUTS, ids=str)
@pytest.mark.parametrize("name", ["layouts", "big"])
def test_layouts_and_digests_agree(rules, name, layout, digest):
    rules.agree(rules.machine(name, digest), layout=layout)


@pytest.mark.parametrize("layout", ["flat", "digest"])
def test_the_parity_corpus_agrees(rules, layout):
    rules.agree(rules.machine("corpus", None), layout=layout)


@pytest.mark.parametrize("name", ["layouts", "big"])
def test_rules_off_prints_nothing(rules, name):
    found = rules.agree(rules.machine(name, "fresh"), layout="digest", off=True)
    assert found == {
        "unsupported": None,
        "lines": [],
        "stats": {"rules": 0, "rules_left": 0, "rules_chars": 0},
        "worse": [],
    }


@pytest.mark.parametrize("git", ["plain", "partial", "untracked", "gitlink", "missing", "broken"])
@pytest.mark.parametrize("layout", ["flat", "digest"])
def test_repository_marks_agree(rules, git, layout):
    path = str(rules.tmp_path / "nowhere") if git == "missing" else None
    found = rules.agree(rules.machine("layouts", "fresh", git), layout=layout, path=path)
    marked = sum("(from repository)" in line for line in found["lines"])
    assert marked > 0 if git == "gitlink" else marked == 0 or git == "partial"


def test_a_partly_tracked_repository_marks_some_lessons(rules):
    found = rules.agree(rules.machine("layouts", None, "partial"))
    assert any("(from repository)" in line for line in found["lines"])


def test_the_stores_hold_what_the_comparison_needs(rules):
    m = rules.machine("layouts", "fresh")
    found = rules.agree(m, layout="digest")
    text = "\n".join(found["lines"])
    assert found["worse"] == ["Got worse: 3 loaded lessons need a decision (mem curate)."]
    assert "More lessons" in text
    assert "Heading about" in text
    assert "(held in" in text
    assert "Short api 1: keep api design stable" in text or "Digest line for api-1" in text
    flat = "\n".join(rules.agree(m, layout="flat")["lines"])
    assert "- Pin the version. (held in" in flat  # a hedge goes where several sightings show
    assert "- Project two sessions rule. (held in 2 sessions" in flat
    assert "- ; seen once (held in" in flat  # nothing is left of it: the text stays
    big = rules.machine("big", "long-headings", sub="big")
    found = rules.agree(big, layout="digest")
    assert "more in" in "\n".join(found["lines"])  # the index limit cuts the topics
    assert found["stats"]["rules_left"] > 100
    assert found["stats"]["rules"] > 10  # the rules limit stops the fill


@pytest.mark.parametrize(
    "text",
    ['{"topics": {}, "x": NaN}', '{"topics": {}, "x": "\\ud800"}', '{"topics": {}, "x": 1e999}'],
)
def test_a_digest_only_python_reads_is_answered_here(rules, text):
    m = rules.machine("layouts", None)
    (m.data / "rules-digest.json").write_text(text, encoding="utf-8")
    env = environment(m, "digest", False, os.environ["PATH"])
    expected = python_rules(m, env, rules.monkeypatch)
    found = rust_rules(rules.binary, m, env)
    assert found["unsupported"] is None and found == expected, found
