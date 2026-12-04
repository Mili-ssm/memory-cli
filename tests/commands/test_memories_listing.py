"""`mem memories`: the handle list and the entry headings that scripts and the plugin read stay stable.

No engine pass runs `mem memories` through a subprocess (the passes in `entry/` and `synthesize/` parse
`curate --notes`, `search` and `show`); the source scan below keeps it so, because a pass that did would
parse a listing whose default form is compact.
"""

import re
import subprocess
from pathlib import Path

import pytest
from memory_cli import mem
from support.store import days_ago, put

PACKAGE = Path(__file__).resolve().parents[2] / "memory_cli"
SPAWNED_MEMORIES = re.compile(r"\bmem(?:_text)?\([^)]*\"memories\"")


@pytest.fixture
def project(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    return root / ".memory"


def run(capsys, *argv):
    code = mem.main(list(argv))
    return code, capsys.readouterr().out


def test_no_engine_pass_spawns_mem_memories():
    spawners = [
        str(path.relative_to(PACKAGE))
        for path in PACKAGE.rglob("*.py")
        if SPAWNED_MEMORIES.search(path.read_text(encoding="utf-8"))
    ]
    assert spawners == []


def test_names_are_one_handle_per_line_before_the_footer(project, capsys):
    put(project, "old", "Older lesson here", created=days_ago(5))
    put(project, "new", "Newer lesson here", created=days_ago(1))
    code, out = run(capsys, "memories", "--names")
    assert code == 0
    assert out == "m:new\nm:old\n\n2 memories · 0 topics (2 without topic)\n"


def test_every_listing_form_ends_with_the_count_line(project, capsys):
    put(project, "only", "A single lesson here")
    for flags in ([], ["--names"], ["--pretty"]):
        out = run(capsys, "memories", *flags)[1]
        assert out.endswith("1 memory · 0 topics (1 without topic)\n")
    assert "m:only" in out
