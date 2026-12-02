"""A project and the project below it count as one when a general lesson needs two (ADR 0047, point 3)."""

import datetime
import json
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.memories import records
from memory_cli.memories.parents import edge_entries

TODAY = datetime.date(2026, 12, 2)


class Tree:
    """home/ws (P) holds home/ws/a (A) and home/ws/b (B), each with a `.memory/`; all registered."""

    def __init__(self, home: Path, data: Path) -> None:
        self.home, self.data = home, data
        self.folders = {n: home / "ws" / sub for n, sub in (("P", ""), ("A", "a"), ("B", "b"))}
        for folder in self.folders.values():
            (folder / ".memory").mkdir(parents=True, exist_ok=True)
        data.mkdir(parents=True, exist_ok=True)
        (data / "projects.json").write_text(
            json.dumps({n: {"path": str(f), "seen": "2026-12-02"} for n, f in self.folders.items()})
        )

    def key(self, name: str) -> str:
        return records.project_key(self.folders[name])

    def sources(self, *names: str) -> list[str]:
        return [f"session s{i} project {self.key(n)}" for i, n in enumerate(names, 1)]

    def write(self, *names: str, scope: str = "global", weight: str = "light", **kw):
        return records.write_memory(
            self.home / f"mem-{scope}",
            scope,
            kind="lesson",
            claim="Retries need idempotency keys.",
            body="",
            today=TODAY,
            origin="transcript",
            reach="general",
            weight=weight,
            sources=self.sources(*names),
            **kw,
        )

    def edge(self, child: str, ancestor: str) -> str:
        return f"project {self.key(child)} under {self.key(ancestor)}"


@pytest.fixture
def tree(tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    tree = Tree(home, tmp_path / "mem-data")
    monkeypatch.setenv("MEM_PROJECT", str(tree.folders["A"]))
    return tree


def reload(m):
    return records._parse(m.path, m.scope)


@pytest.mark.parametrize(
    ("names", "count", "edges"),
    [
        (("P", "A"), 1, [("A", "P")]),
        (("A", "B"), 2, []),
        (("P", "A", "B"), 2, [("A", "P"), ("B", "P")]),
    ],
)
def test_parent_and_child_count_one_project_siblings_two(tree, names, count, edges):
    m = tree.write(*names)
    assert len(records.projects(m)) == count
    assert [s for s in m.sources if s.startswith("project ")] == [tree.edge(*e) for e in edges]


def test_the_sighting_entry_keeps_its_format_and_the_edge_is_no_sighting(tree):
    m = tree.write("P", "A")
    assert m.sources[:2] == tree.sources("P", "A")  # byte for byte what an older engine wrote
    edge = tree.edge("A", "P")
    assert records.sighting(edge) is None and records.session_key(edge) is None
    assert records.sessions(m) == [
        "session s1",
        "session s2",
    ]  # an older engine reads the same sessions
    assert records.normalized_sources(m.sources) == m.sources


def test_a_merge_of_a_parent_and_a_child_record_counts_one_project(tree, monkeypatch):
    keep = tree.write("P")
    drop = records.write_memory(
        tree.home / "mem-global",
        "global",
        kind="lesson",
        claim="Retries must carry an idempotency key.",
        body="",
        today=TODAY,
        origin="transcript",
        reach="general",
        weight="light",
        sources=[f"session s9 project {tree.key('A')}"],
    )
    monkeypatch.setenv("MEM_MEMORIES", str(tree.home / "mem-global"))
    argv = ["merge", f"m:{keep.handle}", f"m:{drop.handle}", "--global", "--force"]
    assert mem.main(argv) == 0
    merged = next(
        m
        for m in records.load_memories(tree.home / "mem-global", "global")
        if m.handle == keep.handle
    )
    assert tree.edge("A", "P") in merged.sources
    assert len(records.projects(merged)) == 1 and records.standing(merged) == "unconfirmed"


def test_without_edges_nested_keys_count_two_as_before(tree):
    m = records.Memory(  # a record an older engine wrote: both keys, no edge
        "global",
        tree.home,
        "x",
        "lesson",
        "c",
        TODAY,
        1,
        "active",
        None,
        None,
        tree.sources("P", "A"),
        "",
        None,
    )
    assert len(records.projects(m)) == 2


def test_a_record_with_both_keys_gets_its_edge_when_sighted_again(tree):
    old = records.write_memory(  # an old record: both keys, no edge (a sandbox writes none)
        tree.home / "mem-global",
        "global",
        kind="lesson",
        claim="Retries need idempotency keys.",
        body="",
        today=TODAY,
        origin="transcript",
        reach="general",
        weight="light",
        sources=[],
    )
    old = records.update(old, TODAY, sources=tree.sources("P", "A"))
    assert tree.edge("A", "P") not in old.sources
    done, added = records.add_sighting(old, f"session s9 project {tree.key('B')}", TODAY)
    assert added and tree.edge("A", "P") in done.sources and tree.edge("B", "P") in done.sources
    assert len(records.projects(reload(done))) == 2


def test_a_general_lesson_seen_in_a_parent_and_a_child_is_not_established(tree):
    m = tree.write("P", "A", weight="medium")
    assert records.standing(m) == "unconfirmed" and records.quarantined(m)
    assert tree.write("A", "B", weight="medium").released is not None


def test_a_later_edge_demotes_an_established_record(tree, monkeypatch):
    monkeypatch.setenv("MEM_SANDBOX", "1")  # the record was counted before the edge existed
    m = tree.write("P", "A", weight="medium")
    assert records.standing(m) == "established" and m.released is not None
    monkeypatch.delenv("MEM_SANDBOX")
    done, _ = records.add_sighting(
        m, "session s9", TODAY
    )  # no new project; the edge is derived on the write
    assert tree.edge("A", "P") in done.sources
    assert records.standing(done) == "unconfirmed" and done.valid_until is not None


def test_parents_false_gives_no_edge(tree):
    (tree.folders["A"] / ".memory" / "workspace.toml").write_text("parents = false\n")
    m = tree.write("P", "A")
    assert not any(s.startswith("project ") for s in m.sources) and len(records.projects(m)) == 2


def test_no_edge_in_a_sandbox_or_for_a_plain_record(tree, monkeypatch):
    monkeypatch.setenv("MEM_SANDBOX", "1")
    assert edge_entries(tree.sources("P", "A"), {"HOME": str(tree.home), "MEM_SANDBOX": "1"}) == []
    monkeypatch.delenv("MEM_SANDBOX")
    plain = records.write_memory(
        tree.home / "mem-project",
        "project",
        kind="finding",
        claim="x",
        body="",
        today=TODAY,
        sources=tree.sources("P", "A"),
    )
    assert not any(s.startswith("project ") for s in plain.sources)
