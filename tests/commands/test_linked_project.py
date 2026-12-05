"""Inside a project linked to the store, commands work on the linked folder with no flag."""

import datetime
import logging
import shutil
import subprocess

import pytest
from memory_cli import mem
from memory_cli.capture import prompt as capture
from memory_cli.corroborate import decide
from memory_cli.memories import locations
from support.linked import linked_project

CLAIM = "Retries need idempotency keys."
HANDLE = "m:retries-need-idempotency-keys"


def remember():
    return mem.main(["remember", "--kind", "lesson", "--claim", CLAIM])


def test_remember_writes_into_the_linked_folder_and_prints_a_store_path(
    tmp_path, monkeypatch, capsys
):
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    assert remember() == 0
    assert (
        capsys.readouterr().out == f"{HANDLE}\tprojects/linked/retries-need-idempotency-keys.md\n"
    )
    assert (folder / "retries-need-idempotency-keys.md").is_file()
    assert not (project / ".memory").exists()


def test_read_commands_use_the_linked_folder(tmp_path, monkeypatch, capsys):
    linked_project(tmp_path, monkeypatch)
    remember()
    capsys.readouterr()
    for argv, text in (
        (["search", "idempotency", "--scope", "memories"], HANDLE),
        (["show", HANDLE], CLAIM),
        (["memories"], CLAIM),
        (["session-index"], "This project: 1 memory"),
    ):
        assert mem.main(argv) == 0
        assert text in capsys.readouterr().out


def test_search_from_another_folder_finds_none_of_them(tmp_path, monkeypatch, capsys):
    linked_project(tmp_path, monkeypatch)
    remember()
    other = tmp_path / "other"
    other.mkdir()
    subprocess.run(["git", "-C", str(other), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(other))
    locations.forget_resolution()
    capsys.readouterr()
    mem.main(["search", "idempotency", "--scope", "memories"])
    assert HANDLE not in capsys.readouterr().out


def test_lifetimes_read_the_linked_folders_project_file(tmp_path, monkeypatch, capsys):
    _, folder, _ = linked_project(tmp_path, monkeypatch)
    with (folder / "mem-project.yaml").open("a", encoding="utf-8") as f:
        f.write("lifetimes: {finding: 7}\n")
    assert mem.main(["lifetimes"]) == 0
    assert "finding\t7\t" in capsys.readouterr().out


def test_background_readers_use_the_linked_folder(tmp_path, monkeypatch):
    project, _, _ = linked_project(tmp_path, monkeypatch)
    monkeypatch.setenv("MEM_COUNT_TEMP_PROJECTS", "1")
    remember()
    lines, handles = capture.recorded_lines(project)
    assert f"{HANDLE}\t{CLAIM}" in lines and handles
    registry = {"p": {"path": str(project)}}
    assert decide.counted_projects(registry) == [project]
    assert [m.handle for m in decide.project_memories(project)] == [HANDLE[2:]]


def test_unreachable_store_is_one_stderr_line_in_a_command(tmp_path, monkeypatch, capsys):
    project, _, store = linked_project(tmp_path, monkeypatch)
    locations.set_registry_link({"MEM_DATA": str(tmp_path / "mem-data")}, project, "linked")
    shutil.rmtree(store / "projects")
    locations.forget_resolution()
    assert remember() == 1
    err = capsys.readouterr().err.splitlines()
    assert len(err) == 1 and err[0].startswith("mem: ")
    assert not (project / ".memory").exists()


def test_unreachable_store_skips_the_project_in_a_background_run(tmp_path, monkeypatch, caplog):
    project, _, store = linked_project(tmp_path, monkeypatch)
    monkeypatch.setenv("MEM_COUNT_TEMP_PROJECTS", "1")
    locations.set_registry_link({"MEM_DATA": str(tmp_path / "mem-data")}, project, "linked")
    shutil.rmtree(store / "projects")
    locations.forget_resolution()
    with caplog.at_level(logging.WARNING):
        assert decide.counted_projects({"p": {"path": str(project)}}) == []
    assert "project skipped" in caplog.text
    assert not (project / ".memory").exists()


@pytest.mark.inprocess_only
def test_a_store_setting_rules_a_linked_memory_without_its_own_project_file(
    tmp_path, monkeypatch, capsys
):
    _, folder, store = linked_project(tmp_path, monkeypatch)
    assert remember() == 0
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {forget_after: 10}\n")
    ended = (datetime.date.today() - datetime.timedelta(days=20)).isoformat()
    path = folder / "retries-need-idempotency-keys.md"
    text = path.read_text(encoding="utf-8")
    path.write_text(
        text.replace("status: active\n", f"status: active\nvalid_until: {ended}\n"),
        encoding="utf-8",
    )
    assert f"valid_until: {ended}" in path.read_text(encoding="utf-8")
    (folder / "mem-project.yaml").unlink()
    capsys.readouterr()
    assert mem.main(["search", "idempotency", "--scope", "memories"]) == 0
    assert HANDLE not in capsys.readouterr().out


def test_stderr_names_a_linked_memory_by_store_relative_path(tmp_path, monkeypatch, capsys):
    _, folder, _ = linked_project(tmp_path, monkeypatch)
    (folder / "broken.md").write_text("no front matter", encoding="utf-8")
    mem.main(["memories"])
    err = capsys.readouterr().err
    assert "projects/linked/broken.md" in err
    assert str(folder) not in err
