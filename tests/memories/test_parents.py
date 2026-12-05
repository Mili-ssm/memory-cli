"""Parents of a project: the folders above it that hold a `.memory/`, nearest first (workspaces design, § Resolution)."""

import datetime
import os
import shutil
import subprocess
from pathlib import Path

import pytest
from memory_cli.memories import locations, parents, records
from support.markers import linux_timing


def git(cwd: Path, *args: str) -> None:
    subprocess.run(
        [
            "git",
            "-C",
            str(cwd),
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.org",
            "-c",
            "protocol.file.allow=always",
            *args,
        ],
        check=True,
        capture_output=True,
    )


def memory(folder: Path, workspace: str | None = None) -> Path:
    mem = folder / ".memory"
    mem.mkdir(parents=True)
    if workspace is not None:
        (mem / "workspace.toml").write_text(workspace, encoding="utf-8")
    return folder


def repo(folder: Path) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    git(folder, "init", "-q")
    git(folder, "commit", "-q", "--allow-empty", "-m", "i")
    return folder


@pytest.fixture
def home(tmp_path):
    home = tmp_path / "home"
    home.mkdir()
    return home


@pytest.fixture
def env(home):
    return {"HOME": str(home)}


def found(cwd: Path, env: dict[str, str]) -> list[Path]:
    return list(parents.find_parents(cwd, env).paths)


def test_monorepo_package_with_its_own_memory_has_the_root_as_parent(home, env):
    root = memory(repo(home / "mono"))
    pkg = memory(home / "mono" / "pkg")
    assert found(pkg, {**env, "MEM_PROJECT": str(pkg)}) == [root]


def test_nested_repository_has_the_outer_one_as_parent_nearest_first(home, env):
    outer = memory(repo(home / "outer"))
    middle = memory(home / "outer" / "mid")
    inner = repo(home / "outer" / "mid" / "inner")
    assert found(inner, env) == [middle, outer]


def test_child_without_its_own_memory_still_has_parents(home, env):
    outer = memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    assert not (inner / ".memory").exists()
    assert found(inner, env) == [outer]


def test_folder_without_git_uses_mem_project(home, env):
    top = memory(home / "top")
    project = home / "top" / "plain"
    project.mkdir()
    assert found(project, env) == []  # no git and no override: no project
    assert found(project, {**env, "MEM_PROJECT": str(project)}) == [top]


def test_no_project_means_no_parents(home, env):
    memory(home / "top")
    plain = home / "top" / "plain"
    plain.mkdir()
    assert parents.find_parents(plain, env) == parents.Parents((), ())


def test_linked_worktree_session_resolves_parents_above_the_main_worktree(home, env):
    outer = memory(repo(home / "outer"))
    main = repo(home / "outer" / "main")
    git(main, "worktree", "add", "-q", str(home / "elsewhere"))
    assert found(home / "elsewhere", env) == [outer]


def test_linked_worktree_ancestor_maps_to_its_main_worktree_and_dedupes(home, env):
    main = memory(repo(home / "main"))
    git(main, "worktree", "add", "-q", str(home / "wt"))
    (home / "wt" / "sub").mkdir()
    project = repo(home / "wt" / "sub" / "p")
    assert found(project, env) == [main]
    # the main worktree is also an ancestor by position: still one entry
    assert found(repo(home / "main" / "q"), env) == [main]


def test_an_ancestor_that_is_a_worktree_of_the_project_is_not_its_parent(home, env):
    main = memory(repo(home / "m"))
    git(main, "worktree", "add", "-q", str(home / "wt"))
    moved = Path(shutil.move(main, home / "wt" / "main"))
    git(moved, "worktree", "repair", str(home / "wt"))
    assert found(moved, env) == []


def test_an_ancestor_whose_main_worktree_is_outside_home_is_skipped(tmp_path, home, env):
    main = memory(repo(tmp_path / "outside"))
    git(main, "worktree", "add", "-q", str(home / "wt"))
    assert found(repo(home / "wt" / "p"), env) == []


def test_home_given_through_a_link_is_the_same_boundary(tmp_path, home, env):
    memory(home)
    outer = memory(repo(home / "outer"))
    link = tmp_path / "link"
    link.symlink_to(home)
    assert found(repo(home / "outer" / "p"), {"HOME": str(link)}) == [outer]


def test_submodule_is_its_own_project_with_the_superproject_as_parent(home, env):
    sub = repo(home / "subsrc")
    top = memory(repo(home / "top"))
    git(top, "submodule", "add", "-q", str(sub), "vendored")
    assert found(top / "vendored", env) == [top]


def test_project_is_never_its_own_parent(home, env):
    project = memory(repo(home / "p"))
    assert found(project, env) == []


def test_project_opt_out_means_no_parents_and_no_message(home, env):
    memory(repo(home / "outer"))
    inner = memory(repo(home / "outer" / "inner"), "parents = false\n")
    assert parents.find_parents(inner, env) == parents.Parents((), ())


def test_project_with_parents_true_keeps_them(home, env):
    outer = memory(repo(home / "outer"))
    inner = memory(repo(home / "outer" / "inner"), "parents = true\nother = 1\n")
    assert found(inner, env) == [outer]


def test_ancestor_opt_out_is_included_and_ends_the_walk(home, env):
    memory(home / "top")
    middle = memory(home / "top" / "mid", "parents = false\n")
    near = memory(home / "top" / "mid" / "near")
    inner = repo(home / "top" / "mid" / "near" / "inner")
    assert found(inner, env) == [near, middle]


@pytest.mark.parametrize("content", ["parents = [", "parents = 'no'\n", "parents = 0\n"])
def test_broken_project_file_fails_closed_with_a_message(home, env, content):
    memory(repo(home / "outer"))
    inner = memory(repo(home / "outer" / "inner"), content)
    result = parents.find_parents(inner, env)
    assert result.paths == ()
    assert len(result.messages) == 1
    assert "workspace.toml" in result.messages[0]


def test_unreadable_project_file_fails_closed(home, env):
    memory(repo(home / "outer"))
    inner = memory(repo(home / "outer" / "inner"))
    (inner / ".memory" / "workspace.toml").mkdir()  # a folder cannot be read as a file
    result = parents.find_parents(inner, env)
    assert result.paths == ()
    assert len(result.messages) == 1


def _walled_in(home, env, make):
    memory(repo(home / "outer"))
    inner = memory(repo(home / "outer" / "inner"))
    make(inner / ".memory" / "workspace.toml")
    result = parents.find_parents(inner, env)
    assert result.paths == ()
    assert len(result.messages) == 1
    assert "workspace.toml" in result.messages[0]


def test_a_project_file_that_is_a_symlink_is_never_read(home, env, tmp_path):
    target = tmp_path / "real.toml"
    target.write_text("parents = true\n", encoding="utf-8")
    _walled_in(home, env, lambda path: path.symlink_to(target))


def test_a_project_file_that_is_a_device_is_never_read(home, env):
    _walled_in(home, env, lambda path: path.symlink_to("/dev/zero"))


def test_an_oversized_project_file_is_not_read(home, env):
    _walled_in(
        home,
        env,
        lambda path: path.write_text("parents = true\n" + "#" * 5000, encoding="utf-8"),
    )


def test_broken_ancestor_file_is_included_ends_the_walk_and_is_reported(home, env):
    memory(home / "top")
    middle = memory(home / "top" / "mid", "parents = 3\n")
    inner = repo(home / "top" / "mid" / "inner")
    result = parents.find_parents(inner, env)
    assert result.paths == (middle,)
    assert len(result.messages) == 1
    assert str(middle) in result.messages[0]


def test_symlinked_memory_is_skipped_silently(home, env):
    real = home / "real"
    real.mkdir()
    linked = home / "linked"
    linked.mkdir()
    (linked / ".memory").symlink_to(real)
    top = memory(home / "linked" / "top")
    inner = repo(home / "linked" / "top" / "inner")
    result = parents.find_parents(inner, env)
    assert result == parents.Parents((top,), ())


def test_memory_of_another_user_is_skipped(home, env, monkeypatch):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    monkeypatch.setattr(parents.modes, "owned_by_me", lambda info: False)
    assert parents.find_parents(inner, env) == parents.Parents((), ())


@pytest.mark.skipif(
    not hasattr(os, "getuid"), reason="POSIX owner ids; Windows trusts the profile ACL"
)
def test_memory_of_another_uid_is_skipped_by_the_real_owner_check(home, env, monkeypatch):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    other = os.stat(home).st_uid + 1
    monkeypatch.setattr(os, "getuid", lambda: other)
    assert parents.find_parents(inner, env) == parents.Parents((), ())


def test_walk_stops_before_home_and_a_memory_in_home_is_excluded(tmp_path, home, env):
    memory(home)
    memory(tmp_path)
    inner = repo(home / "inner")
    assert found(inner, env) == []


def test_project_outside_home_has_no_parents(tmp_path, home, env):
    memory(repo(tmp_path / "outer"))
    inner = repo(tmp_path / "outer" / "inner")
    assert found(inner, env) == []


def test_sandbox_means_no_parents(home, env):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    assert found(inner, {**env, "MEM_SANDBOX": "1"}) == []
    assert len(found(inner, {**env, "MEM_SANDBOX": "0"})) == 1


def test_every_git_call_of_the_resolver_has_a_timeout(home, env, monkeypatch):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    timeouts = []
    real = subprocess.run

    def spy(*args, **kwargs):
        timeouts.append(kwargs.get("timeout"))
        return real(*args, **kwargs)

    monkeypatch.setattr(locations.subprocess, "run", spy)
    found(inner, env)
    assert timeouts
    assert all(t is not None for t in timeouts)


def test_a_git_timeout_fails_closed(home, env, monkeypatch):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")

    def hang(*args, **kwargs):
        raise subprocess.TimeoutExpired("git", 1)

    monkeypatch.setattr(locations.subprocess, "run", hang)
    assert found(inner, env) == []


def test_an_unreachable_link_is_skipped_with_a_message_not_raised(home, env, tmp_path):
    memory(repo(home / "outer"))
    inner = repo(home / "outer" / "inner")
    store = tmp_path / "store"
    (store / "projects").mkdir(parents=True)
    linked_env = {**env, "MEM_STORE": str(store), "MEM_DATA": str(tmp_path / "data")}
    locations.set_registry_link(linked_env, inner, "ghost")
    locations.forget_resolution()
    result = parents.find_parents(inner, linked_env)
    assert result.paths == ()
    assert len(result.messages) == 1 and "ghost" in result.messages[0]


def test_the_product_budget_for_all_parents_is_a_quarter_second(product_parent_budget):
    """A session-start limit: about 80 ms loads 2,000 records on Linux, so 0.25 s keeps a margin of three."""
    assert product_parent_budget == pytest.approx(0.25)
    assert product_parent_budget == parents.PARENT_BUDGET_SECONDS


@pytest.mark.slow
@linux_timing
def test_a_parent_of_the_file_cap_loads_within_the_product_budget(
    home, env, tmp_path, product_parent_budget, capsys
):
    """The real budget, not the roomy one of the other tests: a parent with `MAX_PARENT_FILES` records loads whole."""
    project = home / "ws" / "child"
    memory(project)
    folder = home / "ws" / ".memory"
    folder.mkdir()
    for i in range(parents.MAX_PARENT_FILES):
        records.write_memory(
            folder,
            "project",
            kind="lesson",
            claim=f"Lesson {i} about retries and keys.",
            body="Some body text. " * 20,
            today=datetime.date(2026, 12, 2),
        )
    run_env = {**env, "MEM_PROJECT": str(project), "MEM_DATA": str(tmp_path / "data")}
    loaded, _ = parents.load_parent_memories(project, run_env)
    assert [len(p.memories) for p in loaded] == [parents.MAX_PARENT_FILES]
    assert not capsys.readouterr().err
