"""The session start text names the parents and the children of the project with their memory counts, and a
session start makes the project known to the registry (ADR 0047)."""

import datetime
import os
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.memories import locations, records

TODAY = datetime.date(2026, 12, 3)


def put(folder: Path, claim: str, n: int = 1) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    for i in range(n):
        records.write_memory(
            folder, "project", kind="lesson", claim=f"{claim} number {i}.", body="", today=TODAY
        )


@pytest.fixture
def home(tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    return home


def start(capsys, project: Path, monkeypatch) -> list[str]:
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.chdir(project)
    assert mem.main(["session-index"]) == 0
    return capsys.readouterr().out.splitlines()


def lines_about(lines: list[str], *starts: str) -> list[str]:
    return [x for x in lines if any(start in x[:30] for start in starts)]


PARENTS = ("Parent projects:",)
CHILDREN = ("Child projects:", " child projects with")


def test_one_parent_is_named_with_its_memory_count(home, capsys, monkeypatch):
    put(home / "ws" / ".memory", "Workspace rule", 3)
    project = home / "ws" / "app"
    put(project / ".memory", "Own rule")
    out = start(capsys, project, monkeypatch)
    assert lines_about(out, *PARENTS) == [
        "Parent projects: ws (3 memories); mem search includes them."
    ]
    assert "Workspace rule" not in "\n".join(out)


def test_two_parents_are_named_nearest_first(home, capsys, monkeypatch):
    put(home / "org" / ".memory", "Org rule", 2)
    put(home / "org" / "ws" / ".memory", "Workspace rule", 3)
    project = home / "org" / "ws" / "app"
    put(project / ".memory", "Own rule")
    assert lines_about(start(capsys, project, monkeypatch), *PARENTS) == [
        "Parent projects: ws (3 memories), org (2 memories); mem search includes them."
    ]


def test_parents_false_leaves_the_parents_line_out(home, capsys, monkeypatch):
    put(home / "ws" / ".memory", "Workspace rule")
    project = home / "ws" / "app"
    put(project / ".memory", "Own rule")
    (project / ".memory" / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    assert lines_about(start(capsys, project, monkeypatch), *PARENTS) == []


def test_no_relatives_add_no_line(home, capsys, monkeypatch):
    project = home / "app"
    put(project / ".memory", "Own rule")
    out = start(capsys, project, monkeypatch)
    assert lines_about(out, *PARENTS, *CHILDREN) == []


def register(*paths: Path) -> None:
    data = Path(os.environ["MEM_DATA"])
    for path in paths:
        locations.register_project(data, path, TODAY)


def test_up_to_five_children_are_listed_with_their_counts(home, capsys, monkeypatch):
    project = home / "ws"
    put(project / ".memory", "Own rule")
    kids = [project / "b-api", project / "a-web"]
    put(kids[0] / ".memory", "Api rule", 2)
    put(kids[1] / ".memory", "Web rule", 1)
    (project / "no-memory").mkdir()
    register(*kids, project / "no-memory")
    assert lines_about(start(capsys, project, monkeypatch), *CHILDREN) == [
        "Child projects: a-web (1 memories), b-api (2 memories); mem search --children <query> reads them."
    ]


def test_more_than_five_children_are_summarized(home, capsys, monkeypatch):
    project = home / "ws"
    put(project / ".memory", "Own rule")
    kids = [project / f"k{i}" for i in range(6)]
    for kid in kids:
        put(kid / ".memory", "Kid rule", 2)
    register(*kids)
    assert lines_about(start(capsys, project, monkeypatch), *CHILDREN) == [
        "6 child projects with 12 memories in all; mem projects children lists them."
    ]


def test_a_session_start_registers_the_project_so_its_parent_finds_it(home, capsys, monkeypatch):
    parent = home / "ws"
    put(parent / ".memory", "Workspace rule")
    child = parent / "app"
    put(child / ".memory", "App rule", 2)
    assert lines_about(start(capsys, parent, monkeypatch), *CHILDREN) == []  # unknown so far
    start(capsys, child, monkeypatch)
    assert lines_about(start(capsys, parent, monkeypatch), *CHILDREN) == [
        "Child projects: app (2 memories); mem search --children <query> reads them."
    ]


def test_a_sandboxed_session_start_does_not_write_the_registry(home, capsys, monkeypatch):
    project = home / "ws"
    put(project / ".memory", "Own rule")
    monkeypatch.setenv("MEM_SANDBOX", "1")
    start(capsys, project, monkeypatch)
    assert not (Path(os.environ["MEM_DATA"]) / "projects.json").exists()
