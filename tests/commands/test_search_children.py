"""`mem search --children` reads the memories of the child projects, labelled; plain search never does, and a
writer never changes a child's memory."""

import json
import os
from pathlib import Path

import pytest
from children_world import World
from memory_cli import mem

CHILD_HITS = 4


@pytest.fixture
def world(tmp_path, monkeypatch):
    w = World(tmp_path)
    w.activate(monkeypatch)
    return w


def run(capsys, *argv):
    code = mem.main(["--root", str(Path.cwd() / "no-store"), *argv])
    out = capsys.readouterr()
    return code, out.out.splitlines(), out.err


def test_children_flag_finds_each_childs_memory_and_labels_it(world, capsys):
    code, rows, err = run(capsys, "search", "--children", "--scope", "memories", "kiln retries")
    assert code == 0 and not err
    heads = [line for line in rows if line.startswith("--")]
    assert heads == [
        "-- memories (project) --",
        "-- memories (child: app) --",
        "-- memories (child: core) --",
        "-- memories (child: svc) --",
    ]
    assert any(line.startswith("m:svc-live\t") for line in rows)
    assert any(line.startswith("m:core-live\t") for line in rows)


def test_plain_search_never_reads_the_children(world, capsys):
    code, rows, err = run(capsys, "search", "--scope", "memories", "kiln retries")
    assert code == 0 and not err
    assert not any("child:" in line or line.startswith("m:svc-live") for line in rows)


def test_an_unreachable_child_is_skipped_with_one_line(tmp_path, monkeypatch, capsys):
    world = World(tmp_path, ghost=True)
    world.activate(monkeypatch)
    code, rows, err = run(capsys, "search", "--children", "--scope", "memories", "kiln retries")
    assert code == 0
    assert "-- memories (child: svc) --" in rows
    assert len(err.splitlines()) == 1 and err.startswith("mem: the child ghost is skipped: ")


def test_a_writer_refuses_a_childs_memory_and_leaves_it_untouched(world, capsys):
    target = world.app / ".memory" / "app-live.md"
    before = target.read_bytes()
    code, _, err = run(capsys, "observe", "m:app-live")
    assert code == 2
    assert (
        "mem: m:app-live belongs to the child project app (app): run the command there, or from there move it here: mem move m:app-live --to parent"
        in err
    )
    assert target.read_bytes() == before


def test_the_usage_log_counts_the_child_hits_only_when_asked(world, monkeypatch, capsys):
    monkeypatch.setenv("MEM_STORE", str(world.store))
    run(capsys, "search", "--children", "--scope", "memories", "kiln retries")
    log = Path(os.environ["MEM_DATA"]) / "usage" / "log.jsonl"
    entry = json.loads(log.read_text().splitlines()[-1])
    assert entry["children"] == CHILD_HITS  # two in app, one in core, one in svc
    run(capsys, "search", "--scope", "memories", "kiln retries")
    assert "children" not in json.loads(log.read_text().splitlines()[-1])
