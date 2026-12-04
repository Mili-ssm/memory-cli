"""The `mem search` rows that the engine's own passes parse: a change to the printed rows must keep them readable.

Only `research/pipeline.py` runs `mem search` and parses it (`RESULT_LINE`, the handles it shows next); the
synthesize pass lets a model run it and parses nothing."""

import pytest
from memory_cli import mem
from memory_cli.research import pipeline
from memory_cli.research.pipeline import RESULT_LINE
from support.store import add

HANDLES = ["zebra-0-stripes", "zebra-1-stripes", "zebra-2-stripes"]


def search_out(root, capsys, *args):
    assert mem.main(["--root", str(root), "search", *args]) == 0
    return capsys.readouterr().out


@pytest.fixture
def notes(hub_root):
    for i, handle in enumerate(HANDLES):
        add(hub_root, handle, f"Zebra stripes {i}", "Zebra stripes " * (3 - i))
    return hub_root


def test_result_line_reads_every_note_row_as_the_pipeline_asks(notes, capsys):
    out = search_out(notes, capsys, "--limit", "20", "--", "zebra stripes")
    assert RESULT_LINE.findall(out) == HANDLES


def test_result_line_reads_the_page_a_limit_leaves(notes, capsys):
    out = search_out(notes, capsys, "--limit", "2", "--", "zebra stripes")
    assert RESULT_LINE.findall(out) == HANDLES[:2]


def test_result_line_reads_a_page_the_cutoff_trimmed(notes, capsys):
    add(notes, "zebra-weak", "Zebra", "Zebra. " + "Filler words about nothing. " * 40)
    cut = search_out(notes, capsys, "--", "zebra stripes")
    everything = search_out(notes, capsys, "--all-notes", "--", "zebra stripes")
    assert RESULT_LINE.findall(cut) == HANDLES
    assert RESULT_LINE.findall(everything) == [*HANDLES, "zebra-weak"]


def test_the_research_pass_asks_for_the_uncut_ranking(monkeypatch, tmp_path):
    asked = []
    monkeypatch.setattr(pipeline, "mem_text", lambda _store, *args: asked.append(args) or "")
    pipeline.search_block(tmp_path, "zebra", set())
    assert asked[0][:2] == ("search", "--all-notes")
