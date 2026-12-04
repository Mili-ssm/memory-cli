"""The three parsers of `mem curate --notes` (the automatic runs and `mem-synthesize`) read its real output.

They return an empty list silently on a format they do not know, so each one is run here on the output of
`mem curate --notes` itself and must find the topic and the split candidate the store holds."""

import subprocess
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest
from memory_cli import mem
from memory_cli.core import mem_child
from memory_cli.entry import auto, split_auto
from memory_cli.synthesize import run as synthesize_run
from memory_cli.synthesize import topics

FIVE = 5
NOTES = 13


@pytest.fixture
def curate_store(hub_root: Path, capsys, monkeypatch) -> Path:
    """A store with a crowded topic and no synthesis (`loose`) and a split candidate (`child` in `parent`)."""
    (hub_root / "topics.yaml").write_text(
        "root: {}\nchild:\n  parent: root\nloose: {}\n", encoding="utf-8"
    )
    (hub_root / "syntheses").mkdir(exist_ok=True)
    (hub_root / "syntheses" / "parent.md").write_text(
        "---\ntitle: Parent\ntopics: [root]\ncreated: '2026-01-01'\nupdated: '2026-01-01'\n---\n\n## Summary\n\nSummary.\n\n## Part\n\nText.\n",
        encoding="utf-8",
    )
    folder = hub_root / "knowledge" / "test"
    folder.mkdir()
    for i in range(NOTES):
        topic = "child" if i < FIVE else "loose"
        part = "part_of: parent#part\n" if i < FIVE else ""
        (folder / f"n-{i}.md").write_text(
            f"---\ntopics: [{topic}]\nclaim: Unique {i}\n{part}---\n\nText.\n", encoding="utf-8"
        )

    def in_process(store: Path, env: dict, *args: str, stdin: str | None = None):
        assert mem.main(["--root", str(store), *args]) == 0
        return subprocess.CompletedProcess(args, 0, capsys.readouterr().out, "")

    monkeypatch.setattr(mem_child, "mem", in_process)
    return hub_root


def test_the_topic_parser_finds_the_topic_without_a_synthesis(curate_store, capsys):
    mem.main(["--root", str(curate_store), "curate", "--notes"])
    assert synthesize_run.topics_without_synthesis(capsys.readouterr().out) == ["loose"]
    state: Any = SimpleNamespace(store=curate_store)
    assert auto.topics_due(state, {}) == ["loose"]


def test_mem_synthesize_reads_the_topics_from_curate_notes(curate_store):
    said: list[str] = []
    assert topics.run(None, curate_store, [], 1.0, dry_run=True, out=said.append) == 0
    assert "1 topics: loose" in said[0]


def test_the_split_parser_finds_the_candidate(curate_store):
    run: Any = SimpleNamespace(store=curate_store, env={})
    assert split_auto.candidate_lines(run) == [("parent#part", "child")]
