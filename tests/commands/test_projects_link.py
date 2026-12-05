"""`mem projects link`, `unlink` and `list`: a project's memories move into the store and back (plan D6, D6b)."""

import datetime
import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest
import yaml
from memory_cli import mem
from memory_cli.commands import projects
from memory_cli.core import auto_state, jobs, write_lock
from memory_cli.memories import locations, project_file, project_links, project_move
from support.linked import git
from support.markers import posix_permissions

REMOTE = "github.com/acme/app"
SECRET = "ghp_s3cr3tt0ken"


class World:
    """One store and one project (a repository with an `origin`); `machine` switches to another data folder."""

    def __init__(self, tmp_path: Path, monkeypatch):
        self.tmp, self.monkeypatch = tmp_path, monkeypatch
        self.store = tmp_path / "store"
        self.store.mkdir()
        (self.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
        monkeypatch.setenv("MEM_STORE", str(self.store))
        monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
        self.project = self.repo(tmp_path / "m1" / "app", f"https://{REMOTE}.git")
        self.data = tmp_path / "mem-data"
        self.enter(self.project, self.data)

    @staticmethod
    def repo(path: Path, remote: str | None) -> Path:
        path.mkdir(parents=True)
        git(path, "init", "-q")
        if remote:
            git(path, "remote", "add", "origin", remote)
        return path

    def enter(self, project: Path, data: Path) -> None:
        self.project = project
        self.monkeypatch.setenv("MEM_PROJECT", str(project))
        self.monkeypatch.setenv("MEM_DATA", str(data))
        self.data = data
        locations.forget_resolution()

    def local(self, rel: str, text: str) -> Path:
        path = self.project / ".memory" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    @property
    def folder(self) -> Path:
        return self.store / "projects" / "acme-app"

    def registry(self) -> dict:
        return json.loads((self.data / "projects.json").read_text(encoding="utf-8"))

    def flag(self) -> str | None:
        entries = [v for v in self.registry().values() if v["path"] == str(self.project.resolve())]
        return entries[0].get("link") if entries else None

    def link_doc(self, folder: Path | None = None) -> dict:
        text = ((folder or self.folder) / "mem-project.yaml").read_text(encoding="utf-8")
        return yaml.safe_load(text)

    @staticmethod
    def files(root: Path) -> dict[str, str]:
        return {
            p.relative_to(root).as_posix(): p.read_text(encoding="utf-8")
            for p in sorted(root.rglob("*"))
            if p.is_file()
        }


@pytest.fixture
def world(tmp_path, monkeypatch):
    return World(tmp_path, monkeypatch)


def run(capsys, *argv: str) -> tuple[int, str, str]:
    locations.forget_resolution()
    code = mem.main(list(argv))
    out = capsys.readouterr()
    return code, out.out, out.err


def memory_text(claim: str) -> str:
    return f"---\nkind: lesson\nclaim: {claim}\ncreated: '2026-12-03'\nobserved: 1\nstatus: active\n---\n"


def fill(world: World) -> None:
    world.local("a.md", "memory a\n")
    world.local("syntheses/s.md", "synthesis\n")
    world.local("workspace.toml", "parents = false\n")
    world.local("mem-project.yaml", "lifetimes: {forget_after: 12}\n")
    world.local(".curation-log", "{}\n")


def test_link_moves_the_project_into_the_store(world, capsys):
    fill(world)
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert "acme-app" in out
    assert not (world.project / ".memory").exists()
    files = world.files(world.folder)
    assert files["a.md"] == "memory a\n" and files["syntheses/s.md"] == "synthesis\n"
    assert files["workspace.toml"] == "parents = false\n" and ".curation-log" in files
    doc = world.link_doc()
    assert doc["link"] == {"remotes": [REMOTE], "aliases": []}
    assert doc["lifetimes"] == {"forget_after": 12}
    assert world.flag() == "acme-app"
    assert locations.memory_folder(world.project, os.environ) == world.folder


def test_link_then_unlink_restores_every_file_and_deletes_nothing_in_the_store(world, capsys):
    fill(world)
    before = world.files(world.project / ".memory")
    assert run(capsys, "projects", "link")[0] == 0
    stored = world.files(world.folder)
    code, out, err = run(capsys, "projects", "unlink")
    assert "copied back" in out and "moved" not in out  # the store keeps its files
    assert code == 0, err
    after = world.files(world.project / ".memory")
    assert {k: v for k, v in after.items() if k != "mem-project.yaml"} == {
        k: v for k, v in before.items() if k != "mem-project.yaml"
    }
    assert yaml.safe_load(after["mem-project.yaml"]) == {"lifetimes": {"forget_after": 12}}
    stored_after = world.files(world.folder)
    assert set(stored) <= set(stored_after)
    assert stored_after["a.md"] == "memory a\n"
    assert world.link_doc()["link"]["unlinked"] == datetime.date.today()
    assert world.flag() is None
    assert locations.memory_folder(world.project, os.environ) == world.project / ".memory"
    exclude = (world.project / ".git" / "info" / "exclude").read_text(encoding="utf-8")
    assert ".memory/" in exclude


def test_name_alias_and_add_remote(world, capsys):
    world.local("a.md", "a\n")
    code, _, err = run(
        capsys,
        "projects", "link", "--name", "Big App", "--alias", "the big one", "--alias", "bigapp",
        "--add-remote", "git@gitlab.example.org:Acme/App.git",
    )  # fmt: skip
    assert code == 0, err
    folder = world.store / "projects" / "big-app"
    doc = world.link_doc(folder)["link"]
    assert doc["name"] == "Big App" and doc["aliases"] == ["the big one", "bigapp"]
    assert doc["remotes"] == [REMOTE, "gitlab.example.org/acme/app"]


def test_a_credential_never_reaches_a_file_or_stderr(world, capsys):
    git(world.project, "remote", "set-url", "origin", f"https://me:{SECRET}@{REMOTE}.git")
    world.local("a.md", "a\n")
    code, out, err = run(
        capsys, "projects", "link", "--add-remote", f"https://u:{SECRET}@gitlab.example.org/x/y.git"
    )
    assert code == 0
    texts = [out, err, *world.files(world.store).values(), *world.files(world.data).values()]
    assert not [t for t in texts if SECRET in t]
    assert world.link_doc()["link"]["remotes"] == [REMOTE, "gitlab.example.org/x/y"]


def test_an_add_remote_that_does_not_normalize_is_refused_without_echo(world, capsys):
    world.local("a.md", "a\n")
    code, out, err = run(capsys, "projects", "link", "--add-remote", f"https://u:{SECRET}@/")
    assert code != 0 and SECRET not in out + err
    assert (world.project / ".memory" / "a.md").is_file() and not (
        world.store / "projects"
    ).exists()


def test_a_slug_held_by_another_project_gets_a_numeric_suffix(world, capsys):
    other = world.repo(world.tmp / "m1" / "other", None)
    world.enter(other, world.data)
    world.local("o.md", "o\n")
    assert run(capsys, "projects", "link", "--name", "acme-app")[0] == 0
    world.enter(world.project.parent / "app", world.data)
    world.local("a.md", "a\n")
    code, _out, err = run(capsys, "projects", "link", "--name", "acme-app")
    assert code == 0, err
    assert (world.store / "projects" / "acme-app-2" / "a.md").is_file()
    assert (world.store / "projects" / "acme-app" / "o.md").is_file()


def test_a_repository_without_a_remote_links_by_registry_entry(world, capsys):
    bare = world.repo(world.tmp / "m1" / "scratch", None)
    world.enter(bare, world.data)
    world.local("a.md", "a\n")
    code, _, err = run(capsys, "projects", "link")
    assert code == 0, err
    folder = world.store / "projects" / "scratch"
    assert world.link_doc(folder)["link"]["remotes"] == []
    assert world.flag() == "scratch"
    assert locations.memory_folder(bare, os.environ) == folder


def test_an_already_linked_project_updates_its_link_and_takes_what_is_left(world, capsys):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    world.local("late.md", "late\n")
    code, _, err = run(
        capsys,
        "projects",
        "link",
        "--alias",
        "x",
        "--name",
        "App",
        "--add-remote",
        "https://h.example.org/o/r",
    )
    assert code == 0, err
    assert (world.folder / "late.md").is_file() and not (world.project / ".memory").exists()
    doc = world.link_doc()["link"]
    assert doc["aliases"] == ["x"] and doc["name"] == "App"
    assert doc["remotes"] == [REMOTE, "h.example.org/o/r"]
    assert not (world.store / "projects" / "acme-app-2").exists()


def test_a_second_machine_skips_equal_files_renames_and_lists_what_it_leaves(world, capsys):
    world.local("same.md", "same\n")
    world.local("clash.md", "machine one\n")
    world.local("workspace.toml", "parents = true\n")
    assert run(capsys, "projects", "link")[0] == 0
    second = world.repo(world.tmp / "m2" / "app", f"git@{REMOTE.replace('/', ':', 1)}.git")
    world.enter(second, world.tmp / "data-2")
    world.local("same.md", "same\n")
    world.local("clash.md", "machine two\n")
    world.local("workspace.toml", "parents = false\n")
    world.local("only-here.md", "new\n")
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    files = world.files(world.folder)
    assert files["clash.md"] == "machine one\n" and files["clash-2.md"] == "machine two\n"
    assert files["workspace.toml"] == "parents = true\n" and files["only-here.md"] == "new\n"
    assert "same.md" not in out + err
    assert "clash.md" in out and "clash-2.md" in out
    assert "workspace.toml" in err  # left behind, listed
    assert (second / ".memory" / "workspace.toml").read_text(
        encoding="utf-8"
    ) == "parents = false\n"
    assert not (second / ".memory" / "a.md").exists() and world.flag() == "acme-app"


def refuse_sandbox(world: World, monkeypatch) -> None:
    monkeypatch.setenv("MEM_SANDBOX", "1")


def refuse_unwritable(world: World, monkeypatch) -> None:
    (world.store / "mem-store.yaml").unlink()


def refuse_no_store(world: World, monkeypatch) -> None:
    monkeypatch.setenv("MEM_STORE", str(world.tmp / "nowhere"))


def refuse_tracked(world: World, monkeypatch) -> None:
    git(world.project, "add", "-f", ".memory/a.md")


def refuse_unknown_tracking(world: World, monkeypatch) -> None:
    def fail(*args, **kwargs):
        raise subprocess.TimeoutExpired("git", 2)

    monkeypatch.setattr(locations.subprocess, "run", fail)


def refuse_lock(world: World, monkeypatch) -> None:
    fd = jobs.take_run_lock(auto_state.auto_dir(world.data, world.store))
    assert fd is not None
    monkeypatch.setattr(world, "fd", fd, raising=False)


def refuse_attributes(world: World, monkeypatch) -> None:
    git(world.store, "init", "-q")
    monkeypatch.setattr(projects.history_sync, "ensure_merge_driver", lambda store: None)


def refuse_big_settings(world: World, monkeypatch) -> None:
    world.local(
        "mem-project.yaml", f"lifetimes: {{forget_after: {'x' * 4000}}}\n"
    )  # fits alone, not with the link


def refuse_symlink(world: World, monkeypatch) -> None:
    os.symlink(world.tmp, world.project / ".memory" / "escape")


REFUSALS = {
    "sandbox": (refuse_sandbox, "sandbox"),
    "store not writable": (refuse_unwritable, "writable"),
    "no store": (refuse_no_store, "store"),
    "tracked": (refuse_tracked, "tracked"),
    "tracking unknown": (refuse_unknown_tracking, "tracked"),
    "capture lock": (refuse_lock, "running"),
    "attributes": (refuse_attributes, "merge"),
    "symlink": (refuse_symlink, "symlink"),
    "settings too large with the link": (refuse_big_settings, "4 kib"),
}


@pytest.mark.inprocess_only
@pytest.mark.parametrize("reason", REFUSALS)
def test_link_refusals_move_nothing_and_say_why_in_one_line(reason, world, capsys, monkeypatch):
    world.local("a.md", "a\n")
    setup, word = REFUSALS[reason]
    setup(world, monkeypatch)
    code, out, err = run(capsys, "projects", "link")
    assert code != 0 and not out
    lines = err.strip().splitlines()
    assert len(lines) == 1 and word in lines[0].lower(), err
    assert (world.project / ".memory" / "a.md").read_text(encoding="utf-8") == "a\n"
    assert not (world.store / "projects").exists()


def test_only_known_files_move_into_the_store_and_the_rest_is_listed(world, capsys):
    fill(world)
    world.local(".gitignore", "*\n")
    world.local(".gitattributes", "* -text\n")
    world.local("syntheses/notes.txt", "x\n")
    world.local("deep/a.md", "x\n")
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert "left behind 4" in out
    for rel in (".gitignore", ".gitattributes", "syntheses/notes.txt", "deep/a.md"):
        assert rel in err
        assert (world.project / ".memory" / rel).is_file()
        assert not (world.folder / rel).exists()
    assert (world.folder / "a.md").is_file() and (world.folder / "syntheses" / "s.md").is_file()


def test_an_oversized_local_settings_file_is_left_behind_and_never_merged(world, capsys):
    world.local("a.md", "a\n")
    world.local("mem-project.yaml", f"notes: {'x' * 5000}\n")
    code, _, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert "mem-project.yaml" in err
    assert "notes" not in world.link_doc()
    assert (world.project / ".memory" / "mem-project.yaml").is_file()
    assert project_links_read_ok(world)


def project_links_read_ok(world: World) -> bool:
    links, problems = project_links.read_links(world.store)
    return bool(links) and not problems


def test_unlink_copies_back_only_known_files(world, capsys):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    (world.folder / ".gitattributes").write_text("* -text\n", encoding="utf-8")
    code, out, err = run(capsys, "projects", "unlink")
    assert code == 0, err
    assert ".gitattributes" in err and "left behind 1" in out
    assert not (world.project / ".memory" / ".gitattributes").exists()
    assert (world.project / ".memory" / "a.md").is_file()


def test_unlink_that_would_push_the_settings_past_the_limit_refuses_before_copying_back(
    world, capsys
):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    doc = world.link_doc()
    base = len(yaml.safe_dump({"lifetimes": {"forget_after": "x"}, "link": doc["link"]}))
    pad = "x" * (project_file.MAX_BYTES - base - 1)
    text = yaml.safe_dump({"lifetimes": {"forget_after": pad}, "link": doc["link"]})
    (world.folder / "mem-project.yaml").write_text(text, encoding="utf-8")
    code, _, err = run(capsys, "projects", "unlink")
    assert code != 0 and "nothing was written" in err
    assert not (world.project / ".memory" / "a.md").exists()
    assert (world.folder / "mem-project.yaml").read_text(encoding="utf-8") == text


def test_an_oversized_file_is_left_behind_and_the_line_gives_the_real_reason(world, capsys):
    world.local("a.md", "a\n")
    with world.local("big.md", "").open("wb") as handle:
        handle.truncate(project_move.MAX_FILE_BYTES + 1)
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert "left behind 1" in out
    assert "big.md is larger than 1024 KiB" in err and "differs" not in err
    assert (world.project / ".memory" / "big.md").is_file()


def test_a_tracked_memory_that_is_a_symlink_refuses_the_link(world, capsys):
    (world.project / "elsewhere").mkdir()
    (world.project / ".memory").symlink_to("elsewhere")
    git(world.project, "add", ".memory")
    code, _, err = run(capsys, "projects", "link")
    assert code != 0 and "symlink" in err
    assert not (world.project / "elsewhere" / "a.md").exists()
    assert not (world.store / "projects").exists()


def test_a_tracked_memory_that_is_a_file_is_tracked_state_unknown(world):
    (world.project / ".memory").write_text("x\n", encoding="utf-8")
    git(world.project, "add", "-f", ".memory")
    assert locations.tracked_state(world.project) == "unknown"


def test_a_store_with_history_gets_its_attributes_before_the_link(world, capsys):
    git(world.store, "init", "-q")
    world.local("a.md", "a\n")
    code, _, err = run(capsys, "projects", "link")
    assert code == 0, err
    attributes = (world.store / ".git" / "info" / "attributes").read_text(encoding="utf-8")
    assert "projects/*/*.md" in attributes


def test_unlink_outside_a_linked_project_says_so(world, capsys):
    code, _, err = run(capsys, "projects", "unlink")
    assert code != 0 and "not linked" in err


def link_and_unlink_on_machine_one(world: World, capsys) -> Path:
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    first = world.project
    second = world.repo(world.tmp / "m2" / "app", f"https://{REMOTE}")
    world.enter(second, world.tmp / "data-2")
    assert run(capsys, "projects", "link")[0] == 0  # machine two flags the link as well
    world.enter(first, world.tmp / "mem-data")
    assert run(capsys, "projects", "unlink")[0] == 0
    world.enter(second, world.tmp / "data-2")
    return second


def test_another_command_on_a_machine_that_still_flags_an_unlinked_project_names_the_fix(
    world, capsys
):
    second = link_and_unlink_on_machine_one(world, capsys)
    assert world.flag() == "acme-app"
    code, _, err = run(capsys, "memories")
    assert code == 0
    assert err.count("mem projects unlink") == 1 and "acme-app" in err
    assert not run(capsys, "memories")[2]  # said once: the resolver cleared the flag
    code, _, err = run(capsys, "projects", "unlink")
    assert code == 0, err
    assert (second / ".memory" / "a.md").read_text(encoding="utf-8") == "a\n"


@pytest.mark.parametrize(
    "remote",
    ["https://github.com/other/thing.git", None, "/a/local/path", "https://github.com/x/./y"],
)
def test_unlink_in_another_repository_at_a_flagged_path_copies_nothing(world, capsys, remote):
    fill(world)
    assert run(capsys, "projects", "link")[0] == 0
    before = world.files(world.folder)
    shutil.rmtree(world.project)
    World.repo(world.project, remote)
    code, _, err = run(capsys, "projects", "unlink")
    assert code != 0 and "no longer the linked project acme-app" in err
    assert not (world.project / ".memory").exists()
    assert world.files(world.folder) == before
    assert world.link_doc()["link"].get("unlinked") is None
    assert world.flag() is None


def test_unlink_on_a_machine_that_still_flags_the_link_copies_back_and_clears_the_flag(
    world, capsys
):
    second = link_and_unlink_on_machine_one(world, capsys)
    code, _, err = run(capsys, "projects", "unlink")
    assert code == 0, err
    assert (second / ".memory" / "a.md").read_text(encoding="utf-8") == "a\n"
    assert world.flag() is None
    assert "mem projects unlink" not in err


def test_drop_removes_only_a_folder_marked_unlinked(world, capsys):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    code, _, err = run(capsys, "projects", "unlink", "--drop", "acme-app")
    assert code != 0 and "unlinked" in err and world.folder.is_dir()
    assert run(capsys, "projects", "unlink")[0] == 0
    assert run(capsys, "projects", "unlink", "--drop", "ghost")[0] != 0
    code, _, err = run(capsys, "projects", "unlink", "--drop", "acme-app")
    assert code == 0, err
    assert not world.folder.exists()


def test_list_shows_path_slug_remotes_clashes_and_leftovers(world, capsys):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    world.local("left.md", "left\n")  # a file that came back after the link
    plain = world.repo(world.tmp / "m1" / "plain", None)
    world.enter(plain, world.data)
    world.local("p.md", memory_text("Plain one"))
    run(capsys, "projects", "add", str(plain))
    ghost = world.store / "projects" / "elsewhere"
    ghost.mkdir(parents=True)
    (ghost / "mem-project.yaml").write_text(
        f"link: {{remotes: [{REMOTE}], aliases: []}}\n", encoding="utf-8"
    )
    old = world.store / "projects" / "old"
    old.mkdir()
    (old / "mem-project.yaml").write_text(
        "link: {remotes: [h.example.org/o/old], unlinked: 2026-12-01}\n", encoding="utf-8"
    )
    code, out, err = run(capsys, "projects", "list")
    assert code == 0, err
    rows = [line.split("\t") for line in out.splitlines()]
    app = next(r for r in rows if r[0] == "app")
    assert str(world.project.parent / "app") in app and "linked acme-app" in app
    assert REMOTE in app[-2] + app[-1] and any("leftover" in cell for cell in app)
    assert next(r for r in rows if r[0] == "plain")[1] == "1 memory"
    assert any(r[0] == "elsewhere" and "no folder on this machine" in r for r in rows)
    assert any(r[0] == "old" and "unlinked 2026-12-01" in r for r in rows)
    assert any(r[0] == "clash" and REMOTE in r for r in rows)


def test_list_is_unchanged_when_the_store_holds_no_link(world, capsys):
    world.local("a.md", memory_text("Linked one"))
    run(capsys, "projects", "add", str(world.project))
    code, out, _ = run(capsys, "projects", "list")
    assert code == 0 and out == f"app\t1 memory\t{world.project.resolve()}\n"


def test_link_merges_the_settings_file_and_says_what_it_kept_added_and_dropped(world, capsys):
    world.folder.mkdir(parents=True)
    (world.folder / "mem-project.yaml").write_text(
        f"lifetimes: {{forget_after: 30}}\nonly_store: 1\nlink: {{remotes: [{REMOTE}], aliases: []}}\n",
        encoding="utf-8",
    )
    world.local("mem-project.yaml", "# mine\nlifetimes: {forget_after: 7}\nonly_local: 2\n")
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    doc = world.link_doc()
    assert doc["lifetimes"] == {"forget_after": 30} and doc["only_store"] == 1
    assert "only_local" not in doc
    assert doc["link"]["remotes"] == [REMOTE]
    assert not (world.project / ".memory").exists()
    assert (
        "merged\tmem-project.yaml\tkept from the store: lifetimes, only_store; added from yours: -"
        in out
    )
    assert "your value of lifetimes was dropped" in err and '{"forget_after": 7}' in err
    assert "dropped: only_local" in err


@posix_permissions
def test_link_to_a_read_only_store_is_refused_before_moving_anything(world, capsys):
    world.local("a.md", "a\n")
    (world.store / "projects").mkdir()
    (world.store / "projects").chmod(0o500)
    try:
        code, out, err = run(capsys, "projects", "link")
    finally:
        (world.store / "projects").chmod(0o700)
    assert code != 0 and not out
    lines = err.strip().splitlines()
    assert len(lines) == 1 and str(world.store) not in lines[0] and "not writable" in lines[0]
    assert (world.project / ".memory" / "a.md").is_file()


@pytest.mark.inprocess_only
def test_an_interrupted_link_prints_no_result_line_and_a_second_run_finishes(
    world, capsys, monkeypatch
):
    world.local("a.md", "a\n")
    world.local("b.md", "b\n")
    real = project_move.shutil.copyfile

    def fail_on_b(source, target, *args, **kwargs):
        if Path(source).name == "b.md":
            raise PermissionError(13, "Permission denied", str(target))
        return real(source, target, *args, **kwargs)

    monkeypatch.setattr(project_move.shutil, "copyfile", fail_on_b)
    code, out, err = run(capsys, "projects", "link")
    assert code != 0 and not out
    lines = err.strip().splitlines()
    assert len(lines) == 1 and "b.md" in lines[0] and "mem-move" not in lines[0]
    assert "run mem projects link again" in lines[0]
    monkeypatch.setattr(project_move.shutil, "copyfile", real)
    (world.folder / ".c.md.zzzz.mem-move.tmp").write_text("junk", encoding="utf-8")
    code, out, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert out.startswith("linked acme-app")  # the first run left no link: this one makes it
    assert world.files(world.folder).keys() >= {"a.md", "b.md", "mem-project.yaml"}
    assert not list(world.folder.rglob("*.mem-move.tmp"))
    assert not (world.project / ".memory").exists()


@pytest.mark.inprocess_only
def test_a_failed_move_leaves_the_project_unlinked_until_a_run_finishes_it(
    world, capsys, monkeypatch
):
    world.local("a.md", "a\n")
    world.local("b.md", "b\n")
    real = project_move.shutil.copyfile

    def fail_on_b(source, target, *args, **kwargs):
        if Path(source).name == "b.md":
            raise PermissionError(13, "Permission denied", str(target))
        return real(source, target, *args, **kwargs)

    monkeypatch.setattr(project_move.shutil, "copyfile", fail_on_b)
    assert run(capsys, "projects", "link")[0] != 0
    assert not (
        world.folder / "mem-project.yaml"
    ).exists()  # nothing in the store claims the project
    assert not (world.data / "projects.json").exists()
    monkeypatch.setattr(project_move.shutil, "copyfile", real)
    locations.forget_resolution()
    code, _out, err = run(capsys, "projects", "link")
    assert code == 0, err
    assert world.files(world.folder).keys() >= {"a.md", "b.md", "mem-project.yaml"}
    assert not (world.store / "projects" / "acme-app-2").exists()
    assert not (world.project / ".memory").exists()


def test_a_file_tracked_in_a_subfolder_of_memory_refuses_the_link(world, capsys):
    world.local("a.md", "a\n")
    world.local("notes/team.txt", "t\n")
    git(world.project, "add", "-f", ".memory/notes/team.txt")
    code, _, err = run(capsys, "projects", "link")
    assert code != 0 and "tracked" in err
    assert not (world.store / "projects").exists()


def test_session_start_names_the_files_left_behind_by_a_linked_project(world, capsys):
    world.local("a.md", "a\n")
    assert run(capsys, "projects", "link")[0] == 0
    world.local("left1.md", "1\n")
    world.local("sub/left2.md", "2\n")
    out = run(capsys, "session-index")[1]
    assert "2 files are left behind" in out and "mem projects link" in out
    shutil.rmtree(world.project / ".memory")
    assert "left behind" not in run(capsys, "session-index")[1]


def test_a_link_too_large_because_of_its_remotes_names_the_remotes(world, capsys):
    for i in range(80):
        git(
            world.project,
            "remote",
            "add",
            f"r{i}",
            f"https://github.com/acme/a-remote-with-a-rather-long-repository-name-number-{i}.git",
        )
    locations.forget_resolution()
    code, _, err = run(capsys, "projects", "link")
    assert code == 2
    assert "81 remotes" in err and "--name" in err and "mem-project.yaml" not in err
    assert str(world.store) not in err


def test_a_store_that_cannot_be_used_is_named_without_its_path(
    world, capsys, tmp_path, monkeypatch
):
    monkeypatch.setenv("MEM_STORE", str(tmp_path / "nowhere"))
    code, _, err = run(capsys, "projects", "link")
    assert code == 2 and str(tmp_path) not in err and "the store" in err


@pytest.mark.inprocess_only
@pytest.mark.parametrize(("command", "mover"), [("link", "into_store"), ("unlink", "back")])
def test_the_file_move_runs_under_the_write_lock_and_the_lookups_before_it_do_not(
    world, capsys, monkeypatch, command, mover
):
    """A `mem confirm` between the load and the write of a memory would write into the folder being emptied."""
    fill(world)
    if command == "unlink":
        assert run(capsys, "projects", "link")[0] == 0
    seen: dict[str, bool] = {}
    real = getattr(project_move, mover)

    def moving(*args, **kwargs):
        seen["move"] = bool(write_lock._held)
        return real(*args, **kwargs)

    monkeypatch.setattr(project_move, mover, moving)
    real_remotes = locations.remotes_of

    def remotes(*args, **kwargs):
        seen["lookup"] = bool(write_lock._held)
        return real_remotes(*args, **kwargs)

    monkeypatch.setattr(locations, "remotes_of", remotes)
    assert run(capsys, "projects", command)[0] == 0
    assert seen["move"] is True
    assert seen.get("lookup", False) is False


@pytest.mark.parametrize("command", ["link", "unlink"])
def test_a_busy_write_lock_stops_the_move_before_any_file_moves(
    world, capsys, monkeypatch, command
):
    fill(world)
    if command == "unlink":
        assert run(capsys, "projects", "link")[0] == 0
    before = world.files(world.project / ".memory")
    stored = world.files(world.folder)
    monkeypatch.setattr(write_lock, "LOCK_WAIT", 0.1)
    fd = write_lock._take(1)
    assert fd is not None
    try:
        code, _, err = run(capsys, "projects", command)
    finally:
        os.close(fd)
    assert code == write_lock.BUSY_EXIT
    assert "another mem command is writing memories" in err
    assert world.files(world.project / ".memory") == before
    assert world.files(world.folder) == stored
