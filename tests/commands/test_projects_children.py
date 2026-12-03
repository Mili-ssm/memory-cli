"""`mem projects children`: every project registered inside this project's root that has a memory folder."""

import pytest
from children_world import World
from memory_cli import mem
from memory_cli.memories import locations


@pytest.fixture
def world(tmp_path, monkeypatch):
    w = World(tmp_path)
    w.activate(monkeypatch)
    return w


def run(capsys, *argv):
    code = mem.main(list(argv))
    out = capsys.readouterr()
    return code, out.out.splitlines(), out.err


def test_children_are_listed_by_path_with_stages_link_and_date(world, capsys):
    code, rows, err = run(capsys, "projects", "children")
    assert code == 0 and not err
    assert rows == [
        "app\tapp\tlive 2, cold 1, forgotten 1\tlocal\tmodified 2026-12-01",
        "core\tapp/libs/core\tlive 1, cold 0, forgotten 0\tlocal\tmodified 2026-12-01",
        "svc\tsvc\tlive 1, cold 0, forgotten 0\tlinked svc\tmodified 2026-12-01",
        "total\t3 children\t6 memories (live 4, cold 1, forgotten 1)",
    ]


def test_one_child_with_one_memory_is_singular(world, capsys, monkeypatch):
    monkeypatch.setenv("MEM_PROJECT", str(world.app))
    code, rows, _ = run(capsys, "projects", "children")
    assert code == 0 and rows[-1] == "total\t1 child\t1 memory (live 1, cold 0, forgotten 0)"


def test_a_project_without_children_says_so(world, capsys, monkeypatch):
    monkeypatch.setenv("MEM_PROJECT", str(world.app / "libs" / "core"))
    code, rows, _ = run(capsys, "projects", "children")
    assert code == 0 and rows == ["no child projects"]


def test_a_child_whose_link_cannot_be_reached_is_listed_as_unreachable(
    tmp_path, monkeypatch, capsys
):
    world = World(tmp_path, ghost=True)
    world.activate(monkeypatch)
    code, rows, _ = run(capsys, "projects", "children")
    assert code == 0
    assert rows[2].startswith("ghost\tghost\tunreachable: ")
    assert rows[-1] == "total\t4 children\t6 memories (live 4, cold 1, forgotten 1)"
    locations.forget_resolution()


def test_the_session_start_and_the_children_list_count_the_same_memories(
    tmp_path, monkeypatch, capsys
):
    world = World(tmp_path, ghost=True)  # a linked child and one whose link cannot be reached
    world.activate(monkeypatch)
    _, rows, _ = run(capsys, "projects", "children")
    assert rows[-1] == "total\t4 children\t6 memories (live 4, cold 1, forgotten 1)"
    assert mem.main(["session-index"]) == 0
    line = next(x for x in capsys.readouterr().out.splitlines() if x.startswith("Child projects:"))
    assert line == (
        "Child projects: app (4 memories), core (1 memory), svc (1 memory); "
        "mem search --children <query> reads them."
    )
    locations.forget_resolution()
