"""Differential test of the "Curation due" count of the session start text (Task 10d2 of the Rust port plan).

The hidden `mem __session-due` entry prints the due counts by label, whether they are complete, and the line, for a
project folder and a global folder. The same come from `commands.hooks` (`_DueScan`, `_index_due_counts`,
`_index_due_line`), the real functions in this process, over the state files `curate.read_passes`, `read_marks` and
`common._fill_attempts` read. Both must agree on every store, state file and budget below, including the "no short
form" kind and the shared pair budget (`+` when it ran out).

Where Rust cannot read what Python reads it says `unsupported` and the caller defers to Python: a state file with `NaN`,
`Infinity`, a lone surrogate escape or a number out of range, a fill attempt count that is an integer beyond 64 bits
(Rust reads it as a float), a folder path that is not UTF-8, and each input that makes Python's count of a folder
raise (`_index_add_due` then leaves the folder out and marks the count incomplete, which Rust never prints): a file
write time outside the years 1 to 9999 and a day whose date arithmetic overflows. Both sides read a file's write day in the local zone, pinned to UTC. Skipped when the Rust binary
cannot be built or found (`MEM_RUST_BIN`).
"""

from __future__ import annotations

import datetime
import json
import os
import shutil
import subprocess
import time
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.commands import common, curate, hooks
from memory_cli.memories import records
from parity import corpus, due_store, matching_store

if TYPE_CHECKING:
    from collections.abc import Iterator
    from pathlib import Path

pytestmark = pytest.mark.slow

TODAY = matching_store.TODAY
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]
LABELS = list(curate._DECISION_LABELS.values())
NOON = 12 * 3_600


@dataclass(frozen=True)
class Machine:
    """A home with a project (its memory folder), a global folder and a data folder holding the state files."""

    root: Path
    project: Path | None
    global_: Path | None
    data: Path


def stamp_files(folder: Path) -> None:
    """A write day for every file: within 40 days before `TODAY`, so `since` limits the pairs."""
    for index, path in enumerate(sorted(folder.glob("*.md"))):
        written = datetime.datetime.combine(
            TODAY - datetime.timedelta(days=index % 40), datetime.time(), tzinfo=datetime.UTC
        )
        os.utime(path, (written.timestamp() + NOON, written.timestamp() + NOON))


@pytest.fixture(scope="module")
def stores(tmp_path_factory) -> dict[str, tuple[Path, Path]]:
    """Name -> (project memory folder, global folder), built once and copied per test."""
    root = tmp_path_factory.mktemp("due")
    found: dict[str, tuple[Path, Path]] = {}
    corpus.build(root / "corpus")
    found["corpus"] = (root / "corpus" / "memories", root / "corpus" / "memories")
    matching_store.build(root / "edges" / "p")
    matching_store.build(root / "edges" / "g")
    found["edges"] = (root / "edges" / "p", root / "edges" / "g")
    matching_store.build(root / "crowd" / "p", extra=300)
    matching_store.build(root / "crowd" / "g", extra=300)
    found["crowd"] = (root / "crowd" / "p", root / "crowd" / "g")
    due_store.nofill_store(root / "nofill" / "p", root / "nofill" / "g")
    found["nofill"] = (root / "nofill" / "p", root / "nofill" / "g")
    for project, global_ in found.values():
        stamp_files(project)
        stamp_files(global_)
    return found


def run_git(folder: Path, *args: str) -> None:
    subprocess.run([*GIT, "-C", str(folder), *args], check=True, capture_output=True)


def machine(
    root: Path, source: tuple[Path, Path], which: str, git: str, attempts: object
) -> Machine:
    """A copy of a store in `root`: the folders asked for (`project`, `global` or `both`), the git state of the
    project, and the fill attempts file (`None` for no file)."""
    project = global_ = None
    if which in {"both", "project"}:
        project = root / "proj" / ".memory"
        shutil.copytree(source[0], project)
        if git in {"tracked", "partial"}:
            run_git(project.parent, "init", "-q")
            files = sorted(project.glob("*.md"))
            step = 2 if git == "partial" else 1
            run_git(project.parent, "add", *[f".memory/{f.name}" for f in files[::step]])
    if which in {"both", "global"}:
        global_ = root / "memories"
        shutil.copytree(source[1], global_)
    data = root / "data"
    data.mkdir()
    if attempts is not None:
        due_store.write_json(data / "corroborate" / "fill-attempts.json", attempts)
    return Machine(root, project, global_, data)


@pytest.fixture
def utc(monkeypatch) -> Iterator[None]:
    """Pin the local zone to UTC where `time.tzset` exists; on Windows both sides read the system zone."""
    if not hasattr(time, "tzset"):
        yield
        return
    monkeypatch.setenv("TZ", "UTC")
    time.tzset()
    yield
    monkeypatch.undo()
    time.tzset()


def environment(m: Machine, host: str | None, today: str = TODAY.isoformat()) -> dict[str, str]:
    env = {"PATH": os.environ["PATH"], "HOME": str(m.root / "home"), "MEM_DATA": str(m.data)}
    env |= {"MEM_TODAY": today, "MEM_TEST_CLOCK": "1", "TZ": "UTC"}
    if host is not None:
        env["MEM_HOST"] = host
    return env


def python_due(m: Machine, env: dict[str, str], monkeypatch, *, budget: int, passes: bool):
    """`session_index`'s due steps, with the real hooks functions."""
    for name in list(os.environ):
        if name.startswith("MEM_") or name in {"XDG_STATE_HOME", "LOCALAPPDATA"}:
            monkeypatch.delenv(name)
    for name, value in env.items():
        monkeypatch.setenv(name, value)
    loaded_global = records.load_memories(m.global_, "global") if m.global_ else []
    tracked = records.tracked_memories(m.project.parent) if m.project else frozenset()
    loaded_project = (
        records.mark_repository(records.load_memories(m.project, "project"), tracked)
        if m.project
        else []
    )
    scan = hooks._DueScan(
        datetime.date.fromisoformat(env["MEM_TODAY"]),
        curate.read_passes(os.environ) if passes else None,
        curate.read_marks(os.environ),
        tracked,
        records.Budget(budget),
    )
    counts, complete = hooks._index_due_counts(
        m.project, loaded_project, m.global_, loaded_global, scan
    )
    return {
        "unsupported": None,
        "due": counts,
        "complete": complete,
        "line": hooks._index_due_line(counts, complete),
    }


def rust_due(binary: Path, m: Machine, env: dict[str, str], *, budget: int, passes: bool):
    args = ["__session-due", "--budget", str(budget)]
    if m.project:
        args += ["--project", str(m.project)]
    if m.global_:
        args += ["--global", str(m.global_)]
    if not passes:
        args.append("--no-passes")
    done = subprocess.run(
        [str(binary), *args], env=env, capture_output=True, check=False, timeout=120
    )
    assert done.returncode == 0, done.stderr.decode()
    return json.loads(done.stdout)


class Due:
    """What a test needs to build a machine and compare the two engines on it."""

    def __init__(self, binary: Path, stores, tmp_path: Path, monkeypatch) -> None:
        self.binary, self.stores, self.tmp_path, self.monkeypatch = (
            binary,
            stores,
            tmp_path,
            monkeypatch,
        )

    def machine(self, name: str, *, which="both", git="plain", attempts="auto", sub="m") -> Machine:
        """The store `name` copied under `sub`; `attempts` is the store's own, none, or the text given."""
        root = self.tmp_path / sub
        if attempts == "auto":
            prefix = records.project_key(root / "proj")
            attempts = (
                {
                    "lessons": due_store.attempts_for(due_store.GLOBAL_LESSONS, "g")
                    | due_store.attempts_for(due_store.PROJECT_LESSONS, prefix)
                }
                if name == "nofill"
                else None
            )
        return machine(root, self.stores[name], which, git, attempts)

    def python(
        self, m: Machine, *, host=None, budget=150_000, passes=True, today=TODAY
    ) -> dict[str, Any]:
        return python_due(
            m,
            environment(m, host, today.isoformat()),
            self.monkeypatch,
            budget=budget,
            passes=passes,
        )

    def agree(self, m: Machine, *, host=None, budget=150_000, passes=True) -> dict[str, Any]:
        expected = self.python(m, host=host, budget=budget, passes=passes)
        found = rust_due(self.binary, m, environment(m, host), budget=budget, passes=passes)
        assert found["unsupported"] is None, found
        assert found == expected
        return found

    def unsupported(self, m: Machine, today: datetime.date = TODAY) -> str:
        env = environment(m, None, today.isoformat())
        found = rust_due(self.binary, m, env, budget=150_000, passes=True)
        assert found["unsupported"], found
        return found["unsupported"]


@pytest.fixture
def due(mem_binary, stores, tmp_path, monkeypatch, utc) -> Due:
    return Due(mem_binary, stores, tmp_path, monkeypatch)


def keys_of(m: Machine) -> dict[str, list[str]]:
    """The decision keys of each folder, as `_decisions` finds them with the attempts of the machine."""
    attempts = common._fill_attempts({"MEM_DATA": str(m.data)})
    tracked = records.tracked_memories(m.project.parent) if m.project else frozenset()
    found = {}
    for scope, folder in (("project", m.project), ("global", m.global_)):
        if folder is None:
            continue
        root = folder.parent if scope == "project" else None
        loaded = records.load_memories(folder, scope)
        if root:
            loaded = records.mark_repository(loaded, tracked)
        decisions = curate._decisions(loaded, TODAY, attempts=attempts, root=root, tracked=tracked)
        found[scope] = sorted(decisions.keys())
    return found


def write_passes(m: Machine, days: int) -> None:
    """`curated.json`: the folders' last pass `days` before `TODAY`."""
    when = (TODAY - datetime.timedelta(days=days)).isoformat()
    folders = [f for f in (m.project, m.global_) if f]
    due_store.write_json(m.data / "curated.json", {str(f.resolve()): when for f in folders})


def write_marks(m: Machine, every: int) -> None:
    """`curated-items.json`: every `every`th key of each folder, as a pass would have recorded them."""
    found = keys_of(m)
    marks = {
        str(folder.resolve()): found[scope][::every]
        for scope, folder in (("project", m.project), ("global", m.global_))
        if folder is not None
    }
    due_store.write_json(m.data / "curated-items.json", marks)


# --- the stores --------------------------------------------------------------------------------------------


@pytest.mark.parametrize("marks", [None, 2])
@pytest.mark.parametrize("since", [None, 3, 30])
@pytest.mark.parametrize("which", ["both", "project", "global"])
@pytest.mark.parametrize("name", ["corpus", "edges", "nofill", "crowd"])
def test_stores_agree(due, name, which, since, marks):
    m = due.machine(name, which=which)
    if since is not None:
        write_passes(m, since)
    if marks is not None:
        write_marks(m, marks)
    found = due.agree(m)
    assert found["complete"]
    assert found["due"]


@pytest.mark.parametrize("git", ["plain", "tracked", "partial"])
def test_the_no_short_form_kind_agrees(due, git):
    m = due.machine("nofill", git=git)
    found = due.agree(m)
    assert found["due"]["no short form"] == len([
        k for keys in keys_of(m).values() for k in keys if k.startswith("nofill:")
    ])


def test_every_branch_of_the_fill_rules_decides(due):
    plain = keys_of(due.machine("nofill"))
    assert [k for k in plain["project"] if k.startswith("nofill:")] == [
        "nofill:p-gave-up",
        "nofill:p-strong",
    ]  # gave up; strong and not confirmed by the owner
    assert [k for k in plain["global"] if k.startswith("nofill:")] == [
        "nofill:g-accents",
        "nofill:g-bad-short",
        "nofill:g-gave-up",
        "nofill:g-long-short",
        "nofill:g-padded-short",
        "nofill:g-three",
    ]
    tracked = keys_of(due.machine("nofill", git="tracked", sub="t"))
    assert [k for k in tracked["project"] if k.startswith("nofill:")] == [
        "nofill:p-confirmed",
        "nofill:p-gave-up",
        "nofill:p-plain",
        "nofill:p-strong",
        "nofill:p-strong-confirmed",
        "nofill:p-under",
    ]  # a repository tracks them, so the fill never tries


def test_every_kind_is_counted(due):
    labels = set()
    for name in ("edges", "nofill"):
        labels |= set(due.agree(due.machine(name, git="tracked", sub=name))["due"])
    assert labels == set(LABELS)


# --- the state files ---------------------------------------------------------------------------------------


def test_without_passes_nothing_is_counted(due):
    found = due.agree(due.machine("edges"), passes=False)
    assert found == {"unsupported": None, "due": {}, "complete": True, "line": []}


@pytest.mark.parametrize("budget", [0, 1, 5, 30, 400])
@pytest.mark.parametrize("which", ["both", "project"])
def test_one_budget_is_shared_and_a_short_one_marks_the_count_incomplete(due, budget, which):
    found = due.agree(due.machine("crowd", which=which), budget=budget)
    if budget < 5:
        assert not found["complete"]
        assert "+ item" in found["line"][0]


def test_the_project_spends_the_budget_before_the_global_folder(due):
    both = due.agree(due.machine("crowd"), budget=1_000)
    assert not both["complete"]
    assert (
        both["due"] != due.agree(due.machine("crowd", which="global", sub="g"), budget=1_000)["due"]
    )


@pytest.mark.parametrize("host", [None, "claude", "codex", "other"])
def test_the_host_words_the_action(due, host):
    found = due.agree(due.machine("edges"), host=host)
    assert ("memory-curation skill" in found["line"][0]) == (host == "codex")


PASSES = [
    "",
    "[]",
    "null",
    "3",
    '"text"',
    "{",
    '{"{project}": 5}',
    '{"{project}": "2026-13-01"}',
    '{"{project}": "2026-12-01", "other": null}',
    '{"{project}": "20261201", "{global}": "2026-W49-1"}',
    # ISO forms `date.fromisoformat` rejects (Python 3.12 to 3.15 agree): a whole file of them reads as none
    '{"{project}": "2026-02-30", "{global}": "2026-12-04"}',
    '{"{project}": "0000-01-01", "{global}": "2026-12-04"}',
    '{"{project}": "2025-W53-1", "{global}": "2026-12-04"}',
    '{"{project}": "2026-12-01T00:00", "{global}": "2026-12-04"}',
    '{"{project}": "2026-12-01 ", "{global}": "2026-12-04"}',
    # and forms it accepts: the basic format and week dates
    '{"{project}": "20261201", "{global}": "2026-12-04"}',
    '{"{project}": "2026-W53-1", "{global}": "2026-12-04"}',
    '{"{project}": "2026W491", "{global}": "2026-12-04"}',
    '{"{project}": "2026-W49", "{global}": "2026-12-04"}',
    '{"{project}": "2026-12-01", "{project}": "2026-12-04"}',
    '{"{global}": "2026-12-04"}',
]
MARKS = [
    "",
    "[]",
    "{",
    '{"{project}": "x"}',
    '{"{project}": [1]}',
    '{"{project}": ["pair:a-copy|a-longer", 4], "{global}": ["stale:z-91", "seen:f-three"]}',
    '{"{project}": ["pair:a-copy|a-longer", "stale:z-91"], "{global}": []}',
]
ATTEMPTS = [
    "",
    "[]",
    "{",
    '{"lessons": []}',
    '{"lessons": 3}',
    '{"other": {}}',
    '{"lessons": {"g:g-gave-up": 5, "g:g-three": {"count": 2}}}',
    '{"lessons": {"g:g-gave-up": {"digest": 1, "count": 2}}}',
]


def filled(text: str, m: Machine) -> str:
    assert m.project is not None
    assert m.global_ is not None
    return text.replace("{project}", str(m.project.resolve())).replace(
        "{global}", str(m.global_.resolve())
    )


@pytest.mark.parametrize("text", PASSES, ids=range(len(PASSES)))
def test_malformed_passes_read_as_none(due, text):
    m = due.machine("edges")
    due_store.write_json(m.data / "curated.json", filled(text, m))
    due.agree(m)


@pytest.mark.parametrize("text", MARKS, ids=range(len(MARKS)))
def test_malformed_marks_read_as_none(due, text):
    m = due.machine("edges")
    due_store.write_json(m.data / "curated-items.json", filled(text, m))
    due.agree(m)


@pytest.mark.parametrize("text", ATTEMPTS, ids=range(len(ATTEMPTS)))
def test_malformed_attempts_read_as_none(due, text):
    m = due.machine("nofill", attempts=text)
    found = due.agree(m)
    assert (
        found["due"]["no short form"] == 1
    )  # the one lesson the fill never tries (strong, not confirmed)


def test_a_valid_marks_file_hides_the_keys_it_names(due):
    m = due.machine("edges")
    before = due.agree(m)
    due_store.write_json(
        m.data / "curated-items.json",
        {str(m.project.resolve()): ["pair:a-copy|a-longer", "stale:z-91"]},
    )
    after = due.agree(m)
    assert after["due"]["same or opposite"] == before["due"]["same or opposite"] - 1
    assert after["due"]["not confirmed in 90 days"] == before["due"]["not confirmed in 90 days"] - 1


@pytest.mark.parametrize("state", ["curated.json", "curated-items.json"])
@pytest.mark.parametrize("text", ['{"x": NaN}', '{"x": "\\ud800"}', '{"x": 1e999}'])
def test_a_state_file_only_python_reads_is_left_to_python(due, state, text):
    m = due.machine("edges")
    due_store.write_json(m.data / state, text)
    assert due.python(m)["due"]  # Python reads it
    assert "only Python" in due.unsupported(m)


def test_an_attempt_count_beyond_64_bits_is_left_to_python(due):
    claim = due_store.claim_of("g-gave-up")
    entry = f'{{"digest": "{due_store.digest_of(claim)}", "count": 1000000000000000000000}}'
    m = due.machine("nofill", attempts=f'{{"lessons": {{"g:g-gave-up": {entry}}}}}')
    assert "nofill:g-gave-up" in keys_of(m)["global"]  # Python reads an integer
    assert due.python(m)["due"]["no short form"]
    assert "64 bits" in due.unsupported(m)


def test_the_folders_are_keyed_by_their_resolved_path(due):
    m = due.machine("edges")
    write_passes(m, 3)
    write_marks(m, 2)
    plain = due.agree(m)
    # the same folders spelled with a `..` segment are found by the same keys (any platform)
    (m.root / "x").mkdir()
    assert m.global_ is not None
    assert m.project is not None
    dotted = Machine(m.root, m.project, m.root / "x" / ".." / m.global_.name, m.data)
    assert due.python(dotted) == plain
    assert due.agree(dotted) == plain


@pytest.mark.skipif(os.name == "nt", reason="a symbolic link needs a privilege on Windows")
def test_a_symbolic_link_to_a_folder_is_keyed_by_its_target(due):
    m = due.machine("edges")
    write_passes(m, 3)
    link = m.root / "link"
    link.symlink_to(m.global_, target_is_directory=True)
    linked = Machine(m.root, m.project, link, m.data)
    expected = due.python(m)
    assert due.python(linked) == expected  # the same folder, found by the same key
    due.agree(linked)


# --- what makes Python's count of a folder raise ---------------------------------------------------------


@pytest.mark.parametrize("seconds", [10**12, -(10**11)], ids=["year-33658", "year-1"])
def test_a_write_time_outside_the_years_1_to_9999_is_left_to_python(due, seconds):
    m = due.machine("edges", which="project")
    write_passes(m, 3)
    whole = due.python(m)
    victim = min(m.project.glob("*.md"))
    try:
        os.utime(victim, (seconds, seconds))
        written = os.stat(victim).st_mtime
    except (OSError, OverflowError):
        pytest.skip("the file system cannot hold the time")
    try:
        datetime.date.fromtimestamp(written)
    except (ValueError, OverflowError):
        pass
    else:  # ext4 clamps times to the years 1901-2446, so the time Python reads is valid there
        pytest.skip("the file system clamps the time into the valid years")
    dropped = due.python(m)
    assert not dropped["complete"]  # Python leaves the folder out of the count
    assert dropped["due"] != whole["due"]
    assert "write time" in due.unsupported(m)


@pytest.mark.parametrize("day", ["0001-02-01", "9999-12-31"])
def test_a_day_whose_date_arithmetic_overflows_is_left_to_python(due, day):
    today = datetime.date.fromisoformat(day)
    m = due.machine("edges", which="project")
    write_passes(m, 3)
    if day < "5":  # `today - 90 days` raises
        dropped = due.python(m, today=today)
        assert not dropped["complete"]
        assert dropped["due"] == {}
    assert "date arithmetic" in due.unsupported(m, today)


@pytest.mark.parametrize("budget", [20_000, 40_000])
def test_a_budget_that_runs_out_in_the_project_folder_agrees(due, budget):
    alone = due.agree(due.machine("crowd", which="project", sub="a"), budget=budget)
    both = due.agree(due.machine("crowd"), budget=budget)
    assert not alone["complete"]
    assert not both["complete"]
    assert both["line"][0].startswith("Curation due: ")
    assert "+ items" in both["line"][0]


@pytest.mark.parametrize("budget", [90_000, 100_000, 120_000])
def test_a_budget_that_runs_out_in_the_global_folder_agrees(due, budget):
    alone = due.agree(due.machine("crowd", which="project", sub="a"), budget=budget)
    both = due.agree(due.machine("crowd"), budget=budget)
    full = due.agree(due.machine("crowd", sub="f"))
    assert alone["complete"]
    assert not both["complete"]
    assert "+ items" in both["line"][0]
    assert sum(alone["due"].values()) < sum(both["due"].values()) < sum(full["due"].values())
