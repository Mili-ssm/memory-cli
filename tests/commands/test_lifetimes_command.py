"""`mem remember` writes the dates the settings give; `mem lifetimes` shows what is in force and where it comes from."""

import datetime
import os
import subprocess

import pytest
from memory_cli import mem
from memory_cli.memories import records

EXIT_USAGE = 2


@pytest.fixture
def world(tmp_path, monkeypatch):
    project = tmp_path / "proj"
    project.mkdir()
    subprocess.run(["git", "-C", str(project), "init", "-q"], check=True)
    store = tmp_path / "store"
    store.mkdir()
    (store / "mem-store.yaml").write_text("format: 1\n")
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    monkeypatch.setenv("MEM_STORE", str(store))
    monkeypatch.chdir(project)
    return project, store


def remember(*extra, kind="finding", claim="Retries need keys."):
    return mem.main(["remember", "--kind", kind, "--claim", claim, *extra])


def loaded(folder, scope):
    (m,) = records.load_memories(folder, scope)
    return m


def test_remember_writes_the_store_lifetime(world, capsys):
    project, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {finding: 30, lesson: 365}\n")
    assert remember("--source", "session a") == 0
    assert remember(kind="lesson", claim="Lessons last.") == 0
    capsys.readouterr()
    by_kind = {m.kind: m for m in records.load_memories(project / ".memory", "project")}
    today = datetime.date.today()
    assert by_kind["finding"].valid_until == today + datetime.timedelta(days=30)
    assert by_kind["lesson"].valid_until == today + datetime.timedelta(days=365)


def test_a_project_file_applies_to_project_memories_and_not_to_global_ones(world):
    project, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {finding: 30}\n")
    (project / ".memory").mkdir()
    (project / ".memory" / "mem-project.yaml").write_text("lifetimes: {finding: 10}\n")
    today = datetime.date.today()
    assert remember("--source", "session a") == 0
    assert remember("--source", "session a", "--global", claim="Global fact.") == 0
    inside = loaded(project / ".memory", "project")
    outside = loaded(records.memories_root(os.environ, store), "global")
    assert inside.valid_until == today + datetime.timedelta(days=10)
    assert outside.valid_until == today + datetime.timedelta(days=30)


def test_a_bad_settings_entry_is_reported_once_and_the_write_goes_on(world, capsys):
    _, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {finding: yes}\n")
    assert remember("--source", "session a") == 0
    err = capsys.readouterr().err
    assert err.count("lifetimes.finding") == 1
    assert "mem: " in err


def test_the_refusal_names_the_configured_unconfirmed_lifetime(world, capsys):
    _, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {unconfirmed: 12}\n")
    code = remember(
        "--origin",
        "transcript",
        "--source",
        "session a",
        "--valid-until",
        "2030-01-01",
        kind="lesson",
    )
    assert code == EXIT_USAGE
    assert "is 12 days" in capsys.readouterr().err


def test_mem_lifetimes_prints_keys_values_sources_then_problems(world, capsys):
    project, store = world
    (store / "mem-store.yaml").write_text("format: 1\nlifetimes: {finding: 30, state: nope}\n")
    (project / ".memory").mkdir()
    (project / ".memory" / "mem-project.yaml").write_text("lifetimes: {lesson: 9}\n")
    assert mem.main(["lifetimes"]) == 0
    lines = capsys.readouterr().out.splitlines()
    project_at, global_at = (
        next(i for i, line in enumerate(lines) if line.startswith(scope))
        for scope in ("project memories", "global memories")
    )
    project_rows = {r.split("\t")[0]: r.split("\t")[1:] for r in lines[project_at + 1 : global_at]}
    global_rows = {r.split("\t")[0]: r.split("\t")[1:] for r in lines[global_at + 1 :] if "\t" in r}
    assert project_rows["lesson"] == ["9", str(project / ".memory" / "mem-project.yaml")]
    assert project_rows["finding"] == ["30", str(store / "mem-store.yaml")]
    assert global_rows["lesson"] == ["none", "built-in"]
    assert global_rows["state"] == ["30", "built-in"]
    assert lines.index("problems") > global_at
    assert any("lifetimes.state" in line for line in lines[lines.index("problems") :])
