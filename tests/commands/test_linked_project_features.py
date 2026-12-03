"""Inside a linked project: curation, parents and project syntheses work on the linked folder."""

import json
import subprocess

from memory_cli import mem
from memory_cli.memories import locations, parents
from memory_cli.syntheses import project as ps
from support.linked import linked_project
from support.store import put

OFTEN = 4  # `observed` high enough for a memory to be offered as a global lesson


def commit_all(project):
    subprocess.run(["git", "-C", str(project), "add", "-A"], check=True, capture_output=True)
    subprocess.run(
        [
            "git",
            "-C",
            str(project),
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.org",
            "commit",
            "-q",
            "-m",
            "first",
        ],
        check=True,
        capture_output=True,
    )


def test_curate_queues_a_linked_memory_and_done_marks_the_linked_folder(
    tmp_path, monkeypatch, capsys
):
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    monkeypatch.setenv("MEM_DATA", str(tmp_path / "mem-data"))
    put(folder, "often", "Zebra crossing lights flicker", observed=OFTEN)
    assert mem.main(["curate", "--project"]) == 0
    assert "m:often" in capsys.readouterr().out
    assert mem.main(["curate", "--project", "--done"]) == 0
    capsys.readouterr()
    passes = json.loads((tmp_path / "mem-data" / "curated.json").read_text())
    assert list(passes) == [str(folder.resolve())]
    assert not (project / ".memory").exists()


def test_curation_log_lives_in_the_linked_folder(tmp_path, monkeypatch, capsys):
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    put(folder, "keep", "Retries need idempotency keys on payment calls")
    put(folder, "drop", "Retries need idempotency keys on payment calls too")
    assert mem.main(["merge", "m:keep", "m:drop"]) == 0
    capsys.readouterr()
    log = [json.loads(x) for x in (folder / ".curation-log").read_text().splitlines()]
    assert {entry["handle"] for entry in log} == {"keep", "drop"}
    assert not (project / ".memory").exists()


def test_a_linked_project_still_loads_an_unlinked_parent(tmp_path, monkeypatch):
    project, _, _ = linked_project(tmp_path, monkeypatch)
    parent = tmp_path / "work"
    put(parent / ".memory", "shared", "The workspace uses one lint config")
    subprocess.run(["git", "-C", str(parent), "init", "-q"], check=True)
    env = {"HOME": str(tmp_path), "MEM_PROJECT": str(project), "MEM_STORE": str(tmp_path / "store")}
    locations.forget_resolution()
    assert parents.find_parents(project, env).paths == (parent,)
    loaded, messages = parents.load_parent_memories(project, env)
    assert messages == ()
    assert [m.handle for p in loaded for m in p.memories] == ["shared"]


def test_a_linked_projects_workspace_file_is_read_from_the_linked_folder(tmp_path, monkeypatch):
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    parent = tmp_path / "work"
    put(parent / ".memory", "shared", "The workspace uses one lint config")
    env = {"HOME": str(tmp_path), "MEM_PROJECT": str(project), "MEM_STORE": str(tmp_path / "store")}
    assert parents.find_parents(project, env).paths == (parent,)
    (folder / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    assert parents.find_parents(project, env).paths == ()


def test_a_child_finds_a_linked_parent_through_its_store_folder(tmp_path, monkeypatch):
    parent, folder, _ = linked_project(tmp_path, monkeypatch)
    put(folder, "shared", "The workspace uses one lint config")
    child = parent / "pkg"
    child.mkdir()
    subprocess.run(["git", "-C", str(child), "init", "-q"], check=True)
    env = {"HOME": str(tmp_path), "MEM_PROJECT": str(child), "MEM_STORE": str(tmp_path / "store")}
    loaded, _ = parents.load_parent_memories(child, env)
    assert [m.handle for p in loaded for m in p.memories] == ["shared"]


def test_project_synthesis_is_written_and_read_in_the_linked_folder(tmp_path, monkeypatch, capsys):
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    (project / "src").mkdir()
    (project / "src" / "a.py").write_text("a = 1\n")
    commit_all(project)
    monkeypatch.chdir(project)
    body = tmp_path / "body.txt"
    body.write_text("The engine lives in src.", encoding="utf-8")
    argv = ["project-synthesis", "add", "organization", "Where", "--paths", "src/"]
    assert mem.main([*argv, "--body-file", str(body)]) == 0
    capsys.readouterr()
    assert (folder / "syntheses" / "organization.md").is_file()
    assert not (project / ".memory").exists()
    assert ps.load(folder)["organization"][0].body == "The engine lives in src."
    assert mem.main(["project-synthesis", "list"]) == 0
    assert capsys.readouterr().out == "p:organization#where\tfresh\tWhere\n"
