"""Differential test of the memory side of `search` against the engine's own (Task 10c2 of the Rust port plan).

The hidden `mem __search-memories` entry loads the lists a search sees from its working folder and prints, for each
query and scope, the hits in order, how many more match and how many forgotten matches search hides. The same shape
comes from `visible.search_lists`, the quarantine filter of `read._search_load_memories` and
`read._search_scope_hits` (the real functions, in this process). Both must agree on a deterministic machine (see
`memory_search_store`) and on the parity corpus as the global folder, across working folders, children, `--all-memories`,
caps, days and settings layers.

A project linked into the store or a broken `workspace.toml` is left to Python: the entry says `unsupported`, and the
test shows the engine had something to say there. Skipped when the Rust binary cannot be built or found
(`MEM_RUST_BIN`).
"""

from __future__ import annotations

import datetime
import json
import os
import subprocess
from dataclasses import dataclass
from types import SimpleNamespace
from typing import TYPE_CHECKING, Any, cast

import pytest
from memory_cli.commands import read
from memory_cli.memories import records, visible
from memory_cli.memories.locations import LinkUnreachableError
from parity import corpus, matching_store, memory_search_store

if TYPE_CHECKING:
    from pathlib import Path

    from parity.memory_search_store import Machine

pytestmark = pytest.mark.slow

TODAY = matching_store.TODAY
DAYS = [TODAY, TODAY + datetime.timedelta(days=40), TODAY - datetime.timedelta(days=20)]
QUERIES = [
    "lifetime probe",
    "lifetime probe alpha queue",
    "retries cache",
    "garcia cafe resume",
    "café résumé",
    "kiln glaze cooling ramp",
    "retries need idempotency keys",
    "the it is what",
    "2026 1999",
    "cache build retry queue",
    "pottery glaze firing",
    "zzzz nothing matches this",
    "",
]
CLAUDE_ENV = (
    "MEM_PROJECT",
    "MEM_DATA",
    "MEM_SANDBOX",
    "MEM_PROJECT_ID",
    "MEM_MEMORIES",
    "MEM_STORE",
)


@pytest.fixture(scope="module")
def machines(tmp_path_factory) -> dict[str, Machine]:
    root = tmp_path_factory.mktemp("search")
    corpus.build(root / "corpus")
    return {
        "plain": memory_search_store.build(root / "plain", user_settings=False),
        "user": memory_search_store.build(root / "user", user_settings=True),
        "corpus": memory_search_store.build(
            root / "with-corpus",
            user_settings=True,
            global_folder=root / "corpus" / "memories",
        ),
    }


def corpus_queries(folder: Path) -> list[str]:
    """Three leading words of every seventh corpus claim, and two of them with a word nobody wrote."""
    claims = [m.claim for m in records.load_memories(folder, "global") if m.error is None]
    found = []
    for claim in claims[::7]:
        words = claim.split()
        found += [" ".join(words[:3]), " ".join([*words[:2], "unwritten"])]
    return found


@dataclass(frozen=True)
class Case:
    machine: Machine
    cwd: Path
    flags: dict[str, Any]
    day: datetime.date


def python_hits(memories, store: Path | None, case: Case) -> list[dict[str, Any]]:
    """The hits of every query, through the engine's own `_search_scope_hits`."""
    args = SimpleNamespace(root=store, all_memories=case.flags["all_memories"])
    context = cast("Any", SimpleNamespace(args=args, today=case.day, memory_cap=case.flags["cap"]))
    answers = []
    for query in case.flags["queries"]:
        scopes, total = [], 0
        for scope, loaded in memories:
            if not loaded:
                continue
            hits, more, hidden, _ = read._search_scope_hits(
                context, loaded, records.tokenize(query)
            )
            total += hidden
            scopes.append({
                "label": scope,
                "hits": [m.handle for m in hits],
                "more": more,
                "forgotten": hidden,
            })
        answers.append({"query": query, "scopes": scopes, "forgotten": total})
    return answers


def python_search(case: Case, monkeypatch) -> dict[str, Any]:
    machine, flags = case.machine, case.flags
    for name in CLAUDE_ENV:
        monkeypatch.delenv(name, raising=False)
    for name, value in machine.env.items():
        monkeypatch.setenv(name, value)
    monkeypatch.chdir(case.cwd)
    store = machine.store if flags["root"] else None
    asked = {p.resolve() for p in flags["exclude"]}
    scoped, messages = visible.search_lists(
        visible.working_folder(), os.environ, store, children=flags["children"], exclude=asked
    )
    memories = [
        (scope, [m for m in found if not records.quarantined(m)]) for scope, found in scoped
    ]
    answers = python_hits(memories, store, case)
    return {
        "unsupported": None,
        "scopes": [[scope, len(found)] for scope, found in memories],
        "skipped": [m.path.name for _, found in scoped for m in found if m.error is not None],
        "dropped": [],
        "queries": answers,
        "messages": list(messages),
    }


def rust_search(binary: Path, case: Case) -> dict[str, Any]:
    machine, flags, day = case.machine, case.flags, case.day
    args = ["__search-memories", "--today", day.isoformat(), "--cap", str(flags["cap"])]
    args += ["--all-memories"] * flags["all_memories"] + ["--children"] * flags["children"]
    args += ["--root", str(machine.store)] * flags["root"]
    for path in flags["exclude"]:
        args += ["--exclude", str(path.resolve())]
    for query in flags["queries"]:
        args += ["--query", query]
    done = subprocess.run(
        [str(binary), *args],
        cwd=case.cwd,
        env={"PATH": os.environ["PATH"], **machine.env},
        capture_output=True,
        check=False,
        timeout=120,
    )
    assert done.returncode == 0, done.stderr.decode()
    return json.loads(done.stdout)


def compare(binary, monkeypatch, case: Case) -> dict[str, Any]:
    expected = python_search(case, monkeypatch)
    found = rust_search(binary, case)
    assert found["unsupported"] is None, found
    assert expected.pop("messages") == []
    assert found == expected
    return found


def flags(**given: Any) -> dict[str, Any]:
    base = {
        "cap": 3,
        "all_memories": False,
        "children": False,
        "root": True,
        "exclude": [],
        "queries": QUERIES,
    }
    return base | given


# (name, working folder relative to the project, or None for a folder outside any project, flags)
SCENARIOS = [
    ("project", ".", flags()),
    ("project-children", ".", flags(children=True)),
    ("project-all", ".", flags(all_memories=True)),
    ("project-all-children-cap1", ".", flags(all_memories=True, children=True, cap=1)),
    ("project-cap-large", ".", flags(cap=500)),
    ("project-no-root", ".", flags(root=False)),
    ("subfolder", "src/deep", flags(children=True)),
    ("child", "libs/kid-a", flags(children=True, cap=2)),
    ("child-all", "libs/kid-b", flags(all_memories=True)),
    ("outside", None, flags(children=True)),
]


def folder_of(machine: Machine, relative: str | None) -> Path:
    cwd = machine.home / "plain" if relative is None else (machine.project / relative).resolve()
    cwd.mkdir(parents=True, exist_ok=True)
    return cwd


@pytest.mark.parametrize("day", DAYS, ids=lambda d: d.isoformat())
@pytest.mark.parametrize("scenario", SCENARIOS, ids=[s[0] for s in SCENARIOS])
def test_search_agrees(mem_binary, machines, monkeypatch, scenario, day):
    name, relative, given = scenario
    machine = machines["plain"]
    case = Case(machine, folder_of(machine, relative), given, day)
    labels = [s[0] for s in compare(mem_binary, monkeypatch, case)["scopes"]]
    assert (
        labels == ["project", "global"]
        if name == "outside"
        else labels[:: len(labels) - 1] == ["project", "global"]
    )


@pytest.mark.parametrize("which", ["user", "corpus"])
@pytest.mark.parametrize(
    "when", [(DAYS[0], False), (DAYS[0], True), (DAYS[1], False), (DAYS[1], True)]
)
def test_settings_layers_and_corpus_agree(mem_binary, machines, monkeypatch, which, when):
    day, all_memories = when
    machine = machines[which]
    queries = [*QUERIES, *corpus_queries(machines["corpus"].home.parent / "corpus" / "memories")]
    given = flags(children=True, all_memories=all_memories, queries=queries)
    compare(mem_binary, monkeypatch, Case(machine, machine.project, given, day))


def test_the_machine_holds_what_the_comparison_needs(mem_binary, machines, monkeypatch):
    machine = machines["user"]
    case = Case(machine, machine.project, flags(children=True), TODAY)
    found = compare(mem_binary, monkeypatch, case)
    assert [s[0] for s in found["scopes"]] == [
        "project",
        "parent: tree/ws",
        "parent: main-repo",
        "parent: home/ws",
        "child: kid-a",
        "child: kid-b",
        "global",
    ]
    assert len(found["skipped"]) == 7  # one broken file in each folder
    probe = found["queries"][0]
    assert all(s["more"] > 0 for s in probe["scopes"])  # the cap bites everywhere
    assert any(s["forgotten"] for s in probe["scopes"])
    shown = Case(machine, machine.project, flags(all_memories=True), TODAY)
    assert compare(mem_binary, monkeypatch, shown)["queries"][0]["forgotten"] == 0


def test_a_project_asked_by_name_is_left_out_of_the_parents_and_children(
    mem_binary, machines, monkeypatch
):
    machine = machines["user"]
    kid = machine.children / "kid-a" / ".memory" / f"probe-{5 + len('kid-a')}-03.md"
    for asked in (
        [
            machine.home / "ws" / ".memory" / "probe-2-00.md",
            machine.home / "main-repo" / ".memory" / "probe-1-00.md",
        ],
        [kid],
    ):
        given = flags(children=True, exclude=asked)
        compare(mem_binary, monkeypatch, Case(machine, machine.project, given, TODAY))


# --- what Python must answer ---------------------------------------------------------------------------------


def build_alone(tmp_path: Path) -> Machine:
    return memory_search_store.build(tmp_path, user_settings=False)


def case_of(machine: Machine) -> Case:
    return Case(machine, machine.project, flags(children=True, queries=["lifetime probe"]), TODAY)


def has_unsupported(binary, case: Case, monkeypatch, extra_env=None) -> tuple[str, list[str]]:
    """What Rust says about the case with `extra_env` added, and the messages or refusal Python gives for it."""
    saved = dict(case.machine.env)
    case.machine.env.update(extra_env or {})
    try:
        found = rust_search(binary, case)
        try:
            messages = python_search(case, monkeypatch)["messages"]
        except LinkUnreachableError as refusal:  # Python refuses the command with its own text
            messages = [str(refusal)]
    finally:
        case.machine.env.clear()
        case.machine.env.update(saved)
    return found["unsupported"], messages


@pytest.mark.parametrize(
    "text",
    ["parents = [\n", "parents = 3\n", "parents = 'yes'\n", "\x00"],
    ids=["open", "int", "string", "nul"],
)
def test_a_broken_workspace_file_is_left_to_python(mem_binary, tmp_path, monkeypatch, text):
    machine = build_alone(tmp_path)
    (machine.project / ".memory" / "workspace.toml").write_text(text, encoding="utf-8")
    why, messages = has_unsupported(mem_binary, case_of(machine), monkeypatch)
    assert why
    assert messages  # Python names the file in a message, which Rust does not reproduce


TOML_1_1_ONLY = [  # TOML 1.1 syntax: Python 3.15's tomllib reads it, 3.12 to 3.14 do not
    "parents = true\nt = {a = 1,\n b = 2}\n",
    "parents = true\nt = {a = 1, b = 2,}\n",
    'parents = true\ne = "\\e"\n',
    "parents = true\nt = 07:32\n",
]


@pytest.mark.parametrize(
    "text", TOML_1_1_ONLY, ids=["multiline-inline", "trailing-comma", "escape-e", "short-time"]
)
def test_toml_1_1_syntax_is_left_to_python(mem_binary, tmp_path, monkeypatch, text):
    """Rust parses TOML 1.0 only, so what depends on the Python version (its tomllib) is Python's to answer."""
    machine = build_alone(tmp_path)
    (machine.project / ".memory" / "workspace.toml").write_text(text, encoding="utf-8")
    why, _ = has_unsupported(mem_binary, case_of(machine), monkeypatch)
    assert why


@pytest.mark.parametrize(
    "text", ["parents = false\n", "parents = true\n", "# nothing\n", "other = 1\n"]
)
def test_a_workspace_file_that_reads_is_answered_here(mem_binary, tmp_path, monkeypatch, text):
    machine = build_alone(tmp_path)
    (machine.project / ".memory" / "workspace.toml").write_text(text, encoding="utf-8")
    case = Case(machine, machine.project, flags(), TODAY)
    found = compare(mem_binary, monkeypatch, case)
    parents = [s[0] for s in found["scopes"] if s[0].startswith("parent")]
    assert bool(parents) == (text != "parents = false\n")


@pytest.mark.parametrize(
    "extra", [{"MEM_PROJECT_ID": "demo"}, {}], ids=["project-id", "projects-folder"]
)
def test_a_linked_project_is_left_to_python(mem_binary, tmp_path, monkeypatch, extra):
    machine = build_alone(tmp_path)
    (machine.store / "projects" / "demo").mkdir(parents=True)
    why, _ = has_unsupported(mem_binary, case_of(machine), monkeypatch, extra)
    assert why


@pytest.mark.parametrize("name", ["MEM_SANDBOX", "MEM_PROJECT"])
def test_a_sandbox_and_an_override_are_answered_here(mem_binary, tmp_path, monkeypatch, name):
    machine = build_alone(tmp_path)
    machine.env[name] = "1" if name == "MEM_SANDBOX" else str(machine.project)
    case = Case(machine, machine.project / "libs", flags(children=True), TODAY)
    compare(mem_binary, monkeypatch, case)


def test_a_folder_over_the_file_cap_is_dropped(mem_binary, tmp_path, monkeypatch, capsys):
    machine = build_alone(tmp_path)
    crowded = machine.home / "ws" / ".memory"
    for n in range(2001):
        (crowded / f"filler-{n:04}.md").write_text("---\nclaim: filler\n---\n", encoding="utf-8")
    case = case_of(machine)
    found = rust_search(mem_binary, case)
    expected = python_search(case, monkeypatch)
    lines = [ln for ln in capsys.readouterr().err.splitlines() if "is not loaded" in ln]
    assert len(found["dropped"]) == len(lines) == 1
    assert [s[0] for s in found["scopes"]] == [s[0] for s in expected["scopes"]]
    assert "parent: home/ws" not in [s[0] for s in found["scopes"]]


def test_a_parent_over_the_test_budget_is_dropped(mem_binary, tmp_path, monkeypatch, capsys):
    machine = build_alone(tmp_path)
    machine.env.update({"MEM_TEST_CLOCK": "1", "MEM_TEST_PARENT_BUDGET_MS": "0"})
    case = case_of(machine)
    found = rust_search(mem_binary, case)
    expected = python_search(case, monkeypatch)
    lines = [ln for ln in capsys.readouterr().err.splitlines() if "is not loaded" in ln]
    assert len(found["dropped"]) == len(lines) >= 1
    assert all(" 0 ms" in ln for ln in lines)
    assert found["scopes"] == expected["scopes"]
    assert not [s for s in found["scopes"] if s[0].startswith("parent")]


def test_the_budget_override_needs_the_clock_gate(mem_binary, tmp_path, monkeypatch):
    machine = build_alone(tmp_path)
    machine.env["MEM_TEST_PARENT_BUDGET_MS"] = "0"
    found = compare(mem_binary, monkeypatch, case_of(machine))
    assert [s for s in found["scopes"] if s[0].startswith("parent")]
