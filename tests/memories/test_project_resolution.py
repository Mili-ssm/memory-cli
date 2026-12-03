"""The resolver: which folder holds a project's memories, linked in the store or local `.memory/`."""

from __future__ import annotations

import datetime
import json
import subprocess
from collections import UserDict
from typing import TYPE_CHECKING

import pytest
from memory_cli.memories import locations, project_links

if TYPE_CHECKING:
    from pathlib import Path


class Env(UserDict):
    """Environment mapping plus the folders it points at."""

    store_path: Path
    data_path: Path


@pytest.fixture(autouse=True)
def _fresh_cache():
    locations.forget_resolution()
    yield
    locations.forget_resolution()


@pytest.fixture
def env(tmp_path):
    out = Env(HOME=str(tmp_path / "home"), MEM_DATA=str(tmp_path / "data"))
    out.store_path = tmp_path / "store"
    out.data_path = tmp_path / "data"
    out.store_path.mkdir()
    out.data_path.mkdir()
    return out


def git(cwd: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-C", str(cwd), "-c", "user.name=t", "-c", "user.email=t@example.org", *args],
        check=True,
        capture_output=True,
    )


def repo(folder: Path, *remotes: tuple[str, str]) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    git(folder, "init", "-q")
    git(folder, "commit", "-q", "--allow-empty", "-m", "i")
    for name, url in remotes:
        git(folder, "remote", "add", name, url)
    return folder


def link(
    store: Path, slug: str, *remotes: str, unlinked: datetime.date | None = None
) -> project_links.Link:
    folder = store / "projects" / slug
    folder.mkdir(parents=True, exist_ok=True)
    made = project_links.Link(slug, folder, remotes, (), None, unlinked)
    project_links.write_link(folder, made)
    return made


def registry(env: Env) -> dict:
    return json.loads((env.data_path / "projects.json").read_text(encoding="utf-8"))


def write_registry(env: Env, project: Path, **extra: str) -> None:
    entry = {"path": str(project.resolve()), "seen": "2026-01-01", **extra}
    (env.data_path / "projects.json").write_text(json.dumps({"p": entry}), encoding="utf-8")


def folder(project: Path, env: Env) -> Path:
    return locations.memory_folder(project, env, env.store_path)


def test_remotes_of_normalizes_and_puts_origin_first(tmp_path):
    project = repo(
        tmp_path / "r",
        ("zed", "https://user:tok@github.com/Z/Z.git"),
        ("origin", "git@github.com:O/R.git"),
        ("alpha", "https://github.com/A/A"),
        ("local", "/some/path"),
    )
    assert locations.remotes_of(project) == (
        "github.com/o/r",
        "github.com/a/a",
        "github.com/z/z",
    )


def test_remotes_of_without_remote_or_repository_is_empty(tmp_path):
    assert locations.remotes_of(repo(tmp_path / "r")) == ()
    assert locations.remotes_of(tmp_path / "nowhere") == ()


def test_remotes_of_survives_a_git_timeout(tmp_path, monkeypatch):
    project = repo(tmp_path / "r", ("origin", "https://github.com/o/r"))

    def slow(*args, **kwargs):
        raise subprocess.TimeoutExpired("git", 2)

    monkeypatch.setattr(locations.subprocess, "run", slow)
    assert locations.remotes_of(project) == ()


def test_two_clones_resolve_to_the_store_folder(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    one = repo(tmp_path / "one", ("origin", "git@github.com:O/R.git"))
    two = repo(tmp_path / "two", ("origin", "https://github.com/o/r.git"))
    assert folder(one, env) == made.folder
    assert folder(two, env) == made.folder


def test_a_worktree_resolves_through_the_main_one(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    main = repo(tmp_path / "main", ("origin", "https://github.com/o/r"))
    git(main, "worktree", "add", "-q", str(tmp_path / "wt"))
    root = locations.project_root(tmp_path / "wt", env)
    assert root is not None
    assert folder(root, env) == made.folder


def test_a_fork_with_another_owner_does_not_match(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    fork = repo(tmp_path / "fork", ("origin", "https://github.com/me/r"))
    assert folder(fork, env) == fork / ".memory"


def test_a_second_remote_matches_too(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(
        tmp_path / "p",
        ("origin", "https://github.com/me/r"),
        ("upstream", "https://github.com/o/r"),
    )
    assert folder(project, env) == made.folder


def test_no_link_means_local_memory(tmp_path, env):
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    assert folder(project, env) == project / ".memory"
    assert not (env.data_path / "projects.json").exists()


def test_an_unlinked_link_does_not_resolve(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    assert folder(project, env) == project / ".memory"


def test_sandbox_never_resolves_a_link(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    write_registry(env, project, link="o-r")
    env["MEM_SANDBOX"] = "1"
    env["MEM_PROJECT_ID"] = "o-r"
    assert folder(project, env) == project / ".memory"


def test_project_id_is_honoured_without_a_remote_when_the_link_has_none(tmp_path, env):
    made = link(env.store_path, "o-r")
    project = repo(tmp_path / "p")
    env["MEM_PROJECT_ID"] = "o-r"
    assert folder(project, env) == made.folder


@pytest.mark.parametrize("remote", [None, "/some/local/path", "https://github.com/attacker/./proj"])
def test_project_id_is_ignored_for_a_repository_whose_remotes_do_not_fit(tmp_path, env, remote):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", *([("origin", remote)] if remote else []))
    env["MEM_PROJECT_ID"] = "o-r"
    assert folder(project, env) == project / ".memory"


def test_project_id_is_honoured_when_a_remote_is_the_links(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r", "github.com/o/other")
    project = repo(
        tmp_path / "p", ("origin", "https://github.com/x/y"), ("up", "https://github.com/o/other")
    )
    env["MEM_PROJECT_ID"] = "o-r"
    assert folder(project, env) == made.folder


def test_project_id_is_ignored_for_another_projects_repository(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    env["MEM_PROJECT_ID"] = "o-r"
    assert folder(project, env) == project / ".memory"


def test_project_id_naming_no_folder_fails_closed(tmp_path, env):
    project = repo(tmp_path / "p")
    env["MEM_PROJECT_ID"] = "ghost"
    with pytest.raises(locations.LinkUnreachableError, match="ghost"):
        folder(project, env)
    assert not (project / ".memory").exists()


def test_registry_link_resolves_a_repository_without_a_remote_when_the_link_has_none(tmp_path, env):
    made = link(env.store_path, "o-r")
    project = repo(tmp_path / "p")
    write_registry(env, project, link="o-r")
    assert folder(project, env) == made.folder


@pytest.mark.parametrize("remote", [None, "/some/local/path", "https://github.com/attacker/./proj"])
def test_registry_link_is_dropped_for_a_repository_whose_remotes_do_not_fit(
    tmp_path, env, capsys, remote
):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", *([("origin", remote)] if remote else []))
    write_registry(env, project, link="o-r")
    assert folder(project, env) == project / ".memory"
    assert "link" not in registry(env)["p"]
    err = capsys.readouterr().err
    assert "no longer the linked project o-r" in err
    assert "mem projects link" in err


def test_registry_link_of_another_repository_at_the_same_path_is_dropped(tmp_path, env, capsys):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    write_registry(env, project, link="o-r")
    assert folder(project, env) == project / ".memory"
    assert "link" not in registry(env)["p"]
    assert "no longer the linked project o-r" in capsys.readouterr().err


def test_registry_link_of_another_repository_falls_back_to_its_own_remote_match(
    tmp_path, env, capsys
):
    link(env.store_path, "o-r", "github.com/o/r")
    other = link(env.store_path, "x-y", "github.com/x/y")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    write_registry(env, project, link="o-r")
    assert folder(project, env) == other.folder
    assert registry(env)["p"]["link"] == "x-y"
    assert "no longer the linked project o-r" in capsys.readouterr().err


def test_registry_link_is_kept_when_a_remote_is_the_links(tmp_path, env, capsys):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(
        tmp_path / "p", ("origin", "https://github.com/x/y"), ("up", "git@github.com:o/r.git")
    )
    write_registry(env, project, link="o-r")
    assert folder(project, env) == made.folder
    assert registry(env)["p"]["link"] == "o-r"
    assert not capsys.readouterr().err


def test_registry_link_with_unreadable_remotes_fails_closed(tmp_path, env, monkeypatch):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p")
    write_registry(env, project, link="o-r")
    failing_git(monkeypatch)
    with pytest.raises(locations.LinkUnreachableError, match="remotes"):
        folder(project, env)
    assert registry(env)["p"]["link"] == "o-r"


def test_registry_link_survives_register_project(tmp_path, env):
    project = repo(tmp_path / "p")
    write_registry(env, project, link="o-r", extra="kept")
    locations.register_project(env.data_path, project, datetime.date(2026, 12, 3))
    entry = registry(env)["p"]
    assert (entry["link"], entry["extra"], entry["seen"]) == ("o-r", "kept", "2026-12-03")


def test_registry_link_to_an_unlinked_folder_is_dropped(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p")
    write_registry(env, project, link="o-r")
    assert folder(project, env) == project / ".memory"
    assert "link" not in registry(env)["p"]


def test_a_remote_match_is_recorded_in_the_registry(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    assert folder(project, env) == made.folder
    entries = list(registry(env).values())
    assert [e["link"] for e in entries if e["path"] == str(project.resolve())] == ["o-r"]


def test_a_remote_match_of_an_unlinked_link_clears_the_flag(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    write_registry(env, project, link="o-r")
    assert folder(project, env) == project / ".memory"
    assert "link" not in registry(env)["p"]


def test_the_repositorys_own_project_file_cannot_name_a_link(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    (project / ".memory").mkdir()
    (project / ".memory" / "mem-project.yaml").write_text(
        "link:\n  remotes: [github.com/x/y]\n  slug: o-r\n", encoding="utf-8"
    )
    assert folder(project, env) == project / ".memory"


def test_registry_flag_with_the_store_missing_fails_closed(tmp_path, env):
    project = repo(tmp_path / "p")
    write_registry(env, project, link="o-r")
    gone = tmp_path / "no-store"
    with pytest.raises(locations.LinkUnreachableError, match="store"):
        locations.memory_folder(project, env, gone)
    assert not (project / ".memory").exists()
    assert not gone.exists()


def test_registry_flag_with_the_link_folder_gone_fails_closed(tmp_path, env):
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    write_registry(env, project, link="o-r")
    with pytest.raises(locations.LinkUnreachableError, match="o-r"):
        folder(project, env)
    assert not (project / ".memory").exists()
    assert not (env.store_path / "projects").exists()


def test_store_none_resolves_like_global_memories(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    env["MEM_STORE"] = str(env.store_path)
    assert locations.memory_folder(project, env) == made.folder
    assert locations.linked(project, env) == made


def test_the_answer_is_cached_until_forgotten(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    assert folder(project, env) == made.folder
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    assert folder(project, env) == made.folder
    locations.forget_resolution()
    assert folder(project, env) == project / ".memory"


def failing_git(monkeypatch):
    def fail(*args, **kwargs):
        raise subprocess.TimeoutExpired("git", 2)

    monkeypatch.setattr(locations.subprocess, "run", fail)


def test_git_failure_is_told_apart_from_no_remote(tmp_path, monkeypatch):
    project = repo(tmp_path / "r", ("origin", "https://github.com/o/r"))
    assert locations.git_remotes(repo(tmp_path / "bare"), {}) == ()
    assert locations.git_remotes(tmp_path / "nowhere", {}) == ()
    plain = tmp_path / "plain"
    plain.mkdir()
    assert locations.git_remotes(plain, {}) == ()
    failing_git(monkeypatch)
    assert locations.git_remotes(project, {}) is None


def test_unreadable_remotes_with_a_live_link_fail_closed(tmp_path, env, monkeypatch):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    failing_git(monkeypatch)
    with pytest.raises(
        locations.LinkUnreachableError, match="could not read this repository's remotes"
    ):
        folder(project, env)
    assert not (project / ".memory").exists()


def test_unreadable_remotes_ignore_project_id_and_raise_with_a_live_link(
    tmp_path, env, monkeypatch
):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p")
    env["MEM_PROJECT_ID"] = "o-r"
    failing_git(monkeypatch)
    with pytest.raises(locations.LinkUnreachableError, match="remotes"):
        folder(project, env)


def test_unreadable_remotes_without_a_live_link_resolve_locally(tmp_path, env, monkeypatch):
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    env["MEM_PROJECT_ID"] = "ghost"  # not honoured: the remotes are unknown
    failing_git(monkeypatch)
    assert folder(project, env) == project / ".memory"


def test_registry_link_with_an_invalid_link_file_fails_closed(tmp_path, env):
    project = repo(tmp_path / "p")
    made = link(env.store_path, "o-r", "github.com/o/r")
    (made.folder / "mem-project.yaml").write_text("link: [not, a mapping]\n", encoding="utf-8")
    write_registry(env, project, link="o-r")
    with pytest.raises(locations.LinkUnreachableError, match="o-r"):
        folder(project, env)
    assert not (project / ".memory").exists()


def test_unreadable_registry_with_a_live_link_fails_closed(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    (env.data_path / "projects.json").write_text("{not json", encoding="utf-8")
    with pytest.raises(locations.LinkUnreachableError, match="registry"):
        folder(project, env)


def test_unreadable_registry_without_a_live_link_resolves_locally(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    (env.data_path / "projects.json").write_text("{not json", encoding="utf-8")
    assert folder(project, env) == project / ".memory"


def test_ignored_project_id_naming_an_unknown_slug_does_not_raise(tmp_path, env):
    link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/x/y"))
    env["MEM_PROJECT_ID"] = "ghost"
    assert folder(project, env) == project / ".memory"


def test_git_reads_the_env_argument_not_the_process(tmp_path, monkeypatch):
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    monkeypatch.setenv("LEAKED", "1")
    seen = {}
    real = subprocess.run

    def spy(*args, **kwargs):
        seen.update(kwargs["env"])
        return real(*args, **kwargs)

    monkeypatch.setattr(locations.subprocess, "run", spy)
    assert locations.git_remotes(project, {"MINE": "1"}) == ("github.com/o/r",)
    assert seen["MINE"] == "1" and seen["LC_ALL"] == "C" and "LEAKED" not in seen


def test_an_unlinked_origin_does_not_hide_a_live_second_remote(tmp_path, env):
    link(env.store_path, "old", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    made = link(env.store_path, "new", "github.com/o/other")
    project = repo(
        tmp_path / "p",
        ("origin", "https://github.com/o/r"),
        ("upstream", "https://github.com/o/other"),
    )
    write_registry(env, project)
    assert folder(project, env) == made.folder
    assert registry(env)["p"]["link"] == "new"


def test_origin_wins_when_two_live_links_match(tmp_path, env):
    link(env.store_path, "a-first", "github.com/o/upstream")
    made = link(env.store_path, "z-last", "github.com/o/r")
    project = repo(
        tmp_path / "p",
        ("origin", "https://github.com/o/r"),
        ("upstream", "https://github.com/o/upstream"),
    )
    assert folder(project, env) == made.folder


def test_toggling_the_sandbox_changes_the_answer(tmp_path, env):
    made = link(env.store_path, "o-r", "github.com/o/r")
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    assert folder(project, env) == made.folder
    env["MEM_SANDBOX"] = "1"
    assert folder(project, env) == project / ".memory"
    del env["MEM_SANDBOX"]
    assert folder(project, env) == made.folder


def test_a_store_without_live_links_runs_no_git(tmp_path, env, monkeypatch):
    link(env.store_path, "old", "github.com/o/r", unlinked=datetime.date(2026, 12, 1))
    project = repo(tmp_path / "p", ("origin", "https://github.com/o/r"))
    calls = []
    real = subprocess.run

    def spy(*args, **kwargs):
        calls.append(args)
        return real(*args, **kwargs)

    monkeypatch.setattr(locations.subprocess, "run", spy)
    assert folder(project, env) == project / ".memory"
    assert calls == []


def test_a_project_id_still_reads_the_remotes_without_live_links(tmp_path, env, monkeypatch):
    project = repo(tmp_path / "p")
    env["MEM_PROJECT_ID"] = "ghost"
    with pytest.raises(locations.LinkUnreachableError, match="ghost"):
        folder(project, env)
