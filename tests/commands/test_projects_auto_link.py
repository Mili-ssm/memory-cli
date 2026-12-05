"""Automatic linking at the first foreground write (plan D8), `--project` by slug or alias (D9) and the count of
a linked project in corroboration."""

import json
import os
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.corroborate import decide
from memory_cli.memories import locations, project_links
from support.linked import git

OWNER = "github.com/mili-ssm/app"
CLAIM = "Retries need idempotency keys."
FILE = "retries-need-idempotency-keys.md"
LINE = (
    "mem: linked this project to the store as mili-ssm-app (its remote matches link-remotes); "
    "undo with mem projects unlink"
)


class World:
    def __init__(self, tmp_path: Path, monkeypatch):
        self.tmp, self.monkeypatch = tmp_path, monkeypatch
        self.store = tmp_path / "store"
        self.store.mkdir()
        (self.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
        monkeypatch.setenv("MEM_STORE", str(self.store))
        monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
        monkeypatch.setenv("MEM_DATA", str(tmp_path / "data"))
        monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / "config"))
        monkeypatch.delenv("MEM_PROJECT", raising=False)
        monkeypatch.delenv("MEM_SANDBOX", raising=False)
        self.patterns("github.com/mili-ssm/*")
        self.project = self.repo("app", f"https://{OWNER}.git")

    def patterns(self, *lines: str) -> None:
        folder = self.tmp / "config" / "agent-memory"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "link-remotes").write_text("\n".join(lines) + "\n", encoding="utf-8")

    def repo(self, name: str, *remotes: str) -> Path:
        path = self.tmp / "work" / name
        path.mkdir(parents=True)
        git(path, "init", "-q")
        for i, url in enumerate(remotes):
            git(path, "remote", "add", "origin" if i == 0 else f"r{i}", url)
        self.enter(path)
        return path

    def enter(self, path: Path) -> None:
        self.project = path
        self.monkeypatch.chdir(path)
        locations.forget_resolution()

    @property
    def folder(self) -> Path:
        return self.store / "projects" / "mili-ssm-app"

    @staticmethod
    def remember(capsys, *extra: str) -> tuple[int, str]:
        locations.forget_resolution()
        capsys.readouterr()
        code = mem.main(["remember", "--kind", "lesson", "--claim", CLAIM, *extra])
        return code, capsys.readouterr().err


@pytest.fixture
def world(tmp_path, monkeypatch):
    return World(tmp_path, monkeypatch)


def assert_local(world: World, err: str) -> None:
    assert "linked this project" not in err
    assert (world.project / ".memory" / FILE).is_file()
    assert not (world.folder / "mem-project.yaml").exists()


def test_first_write_links_and_lands_in_the_linked_folder(world, capsys):
    code, err = world.remember(capsys)
    assert code == 0
    assert err.count(LINE) == 1
    assert (world.folder / FILE).is_file()
    assert not (world.project / ".memory" / FILE).exists()
    code, err = world.remember(capsys, "--force")
    assert LINE not in err  # said once


def test_existing_local_memories_move_with_the_link(world, capsys):
    (world.project / ".memory").mkdir()
    (world.project / ".memory" / "older.md").write_text(
        "---\nkind: lesson\n---\n# Older\n", encoding="utf-8"
    )
    world.remember(capsys)
    assert (world.folder / "older.md").is_file()


def test_the_automatic_link_prints_the_notices_of_the_move_after_its_line(world, capsys):
    (world.project / ".memory").mkdir()
    (world.project / ".memory" / "scratch.bin").write_text("x", encoding="utf-8")
    (world.project / ".memory" / "mem-project.yaml").write_text(
        "lifetimes: {state: 5}\nbogus: 1\n", encoding="utf-8"
    )
    code, err = world.remember(capsys)
    assert code == 0
    lines = err.splitlines()
    assert LINE in lines
    after = lines[lines.index(LINE) + 1 :]
    assert any("left behind: scratch.bin" in x for x in after)
    assert any("bogus" in x and "dropped" in x for x in after)


def test_no_file_no_link(world, capsys):
    (world.tmp / "config" / "agent-memory" / "link-remotes").unlink()
    assert_local(world, world.remember(capsys)[1])


def test_a_second_remote_that_does_not_match_blocks_the_link(world, capsys):
    git(world.project, "remote", "add", "upstream", "https://github.com/acme/work.git")
    assert_local(world, world.remember(capsys)[1])


def test_an_excluding_line_blocks_the_link(world, capsys):
    world.patterns("github.com/mili-ssm/*", "!github.com/mili-ssm/app")
    assert_local(world, world.remember(capsys)[1])


def test_a_repository_without_remote_is_not_linked(world, capsys):
    world.repo("bare")
    assert_local(world, world.remember(capsys)[1])


def test_a_submodule_is_not_linked(world, capsys):
    other = world.tmp / "other"
    other.mkdir()
    git(other, "init", "-q")
    git(
        other,
        "-c",
        "user.email=a@b",
        "-c",
        "user.name=x",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "i",
    )
    git(
        world.project,
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        str(other),
        "sub",
    )
    sub = world.project / "sub"
    git(sub, "remote", "set-url", "origin", "https://github.com/mili-ssm/sub.git")
    world.enter(sub)
    assert_local(world, world.remember(capsys)[1])


def test_a_tracked_memory_blocks_the_link(world, capsys):
    (world.project / ".memory").mkdir()
    (world.project / ".memory" / "team.md").write_text("---\nkind: lesson\n---\n# T\n")
    git(world.project, "add", "-f", ".memory/team.md")
    assert_local(world, world.remember(capsys)[1])


def test_a_remote_that_is_not_a_hosted_url_blocks_the_link(world, capsys):
    git(world.project, "remote", "add", "upstream", "/tmp/x")
    assert_local(world, world.remember(capsys)[1])


def test_a_file_url_remote_blocks_the_link(world, capsys):
    git(world.project, "remote", "add", "upstream", "file:///tmp/x")
    assert_local(world, world.remember(capsys)[1])


def test_a_file_tracked_anywhere_under_memory_blocks_the_link(world, capsys, monkeypatch):
    (world.project / ".memory" / "notes").mkdir(parents=True)
    (world.project / ".memory" / "notes" / "team.txt").write_text("x\n")
    git(world.project, "add", "-f", ".memory/notes/team.txt")
    monkeypatch.setattr(locations, "_link_now", lambda *a, **k: pytest.fail("linked"))
    assert locations.auto_link(world.project, os.environ, world.store, lambda: None) is None
    assert_local(world, world.remember(capsys)[1])


def test_a_problem_in_a_link_file_blocks_the_link(world, monkeypatch):
    broken = world.store / "projects" / "broken"
    broken.mkdir(parents=True)
    (broken / "mem-project.yaml").write_text("link: [not a mapping]\n")
    monkeypatch.setattr(locations, "_link_now", lambda *a, **k: pytest.fail("linked"))
    assert locations.auto_link(world.project, os.environ, world.store, lambda: None) is None


@pytest.mark.parametrize("lines", [[], ["# only a comment"], ["!github.com/mili-ssm/*"]])
def test_a_file_without_a_plain_pattern_does_not_link(world, capsys, lines):
    world.patterns(*lines)
    assert_local(world, world.remember(capsys)[1])


def test_a_refused_remember_does_not_link(world, capsys):
    code, err = world.remember(capsys, "--seen-on", "2020-01-01")  # needs --source: refused
    assert code == 2 and "linked this project" not in err
    assert not (world.store / "projects").exists()


@pytest.mark.parametrize("variable", ["MEM_PROJECT", "MEM_SANDBOX"])
def test_a_background_or_sandboxed_run_does_not_link(world, capsys, variable):
    value = str(world.project) if variable == "MEM_PROJECT" else "1"
    world.monkeypatch.setenv(variable, value)
    if variable == "MEM_SANDBOX":
        world.monkeypatch.setenv("MEM_PROJECT", str(world.project))
    assert_local(world, world.remember(capsys)[1])


def test_a_run_that_names_an_origin_does_not_link(world, capsys):
    assert_local(world, world.remember(capsys, "--origin", "pipeline")[1])


def test_a_global_write_does_not_link(world, capsys):
    mem.main(["remember", "--global", "--kind", "lesson", "--claim", CLAIM])
    assert not (world.store / "projects").exists()


def test_an_existing_folder_for_the_slug_asks_for_a_manual_link(world, capsys):
    (world.folder).mkdir(parents=True)
    code, err = world.remember(capsys)
    assert code == 0
    assert "mem projects link --name <other>" in err
    assert err.count("\n") == 1
    assert (world.project / ".memory" / FILE).is_file()
    assert not (world.folder / "mem-project.yaml").exists()


def test_a_link_the_owner_undid_is_not_made_again(world, capsys):
    world.folder.mkdir(parents=True)
    link = project_links.Link(
        "elsewhere",
        world.store / "projects" / "elsewhere",
        (OWNER,),
        (),
        None,
        project_links.datetime.date(2026, 1, 1),
    )
    link.folder.mkdir(parents=True)
    project_links.write_link(link.folder, link)
    world.folder.rmdir()
    assert_local(world, world.remember(capsys)[1])


def test_a_project_already_linked_is_not_linked_again(world, capsys):
    world.remember(capsys)
    code, err = world.remember(capsys, "--force")
    assert code == 0 and "linked this project" not in err
    assert len(list((world.store / "projects").iterdir())) == 1


def test_reading_never_links(world, capsys):
    for argv in (["memories"], ["search", "x"], ["memories", "--all"]):
        mem.main(argv)
    assert not (world.store / "projects").exists()


def test_a_refused_link_writes_locally_without_an_error(world, capsys):
    (world.store / "mem-store.yaml").unlink()
    code, err = world.remember(capsys)
    assert "linked this project" not in err
    assert code in {0, 2} and not (world.store / "projects").exists()


@pytest.mark.inprocess_only
def test_the_link_is_not_made_when_git_cannot_report_the_remotes(world, capsys, monkeypatch):
    monkeypatch.setattr(locations, "_git_urls", lambda *_: None)
    assert_local(world, world.remember(capsys)[1])


# --project by slug or alias


def stored_project(world: World, alias: str | None = None, unlinked=None) -> Path:
    folder = world.store / "projects" / "elsewhere"
    folder.mkdir(parents=True)
    project_links.write_link(
        folder,
        project_links.Link(
            "elsewhere",
            folder,
            ("github.com/acme/else",),
            (alias,) if alias else (),
            None,
            unlinked,
        ),
    )
    return folder


def put_memory(folder: Path) -> None:
    (folder / "from-elsewhere.md").write_text(
        "---\nkind: lesson\nclaim: Elsewhere lesson\ncreated: '2026-12-01'\nobserved: 1\n"
        "status: active\n---\nThe body.\n",
        encoding="utf-8",
    )


@pytest.mark.parametrize("name", ["elsewhere", "Else-Alias", "else-alias"])
def test_project_flag_reaches_a_linked_project_by_slug_or_alias(world, capsys, name):
    put_memory(stored_project(world, "Else-Alias"))
    capsys.readouterr()
    assert mem.main(["memories", "--project", name]) == 0
    assert "Elsewhere lesson" in capsys.readouterr().out


def test_project_flag_does_not_reach_an_unlinked_mark(world, capsys):
    put_memory(stored_project(world, unlinked=project_links.datetime.date(2026, 1, 1)))
    capsys.readouterr()
    assert mem.main(["memories", "--project", "elsewhere"]) == 2
    assert "no project named elsewhere (see mem projects list)" in capsys.readouterr().err


def test_project_flag_unknown_name_fails_as_before(world, capsys):
    assert mem.main(["memories", "--project", "nope"]) == 2
    assert "mem: no project named nope (see mem projects list)" in capsys.readouterr().err


def test_a_registry_name_wins_over_a_slug(world, capsys):
    put_memory(stored_project(world))
    other = world.repo("other")
    (other / ".memory").mkdir()
    (other / ".memory" / "mine.md").write_text(
        "---\nkind: lesson\nclaim: Registry one\ncreated: '2026-12-01'\nobserved: 1\nstatus: active\n---\nBody.\n"
    )
    data = world.tmp / "data"
    data.mkdir(exist_ok=True)
    (data / "projects.json").write_text(
        json.dumps({"elsewhere": {"path": str(other), "seen": "2026-12-01"}})
    )
    world.enter(world.project)
    capsys.readouterr()
    assert mem.main(["memories", "--project", "elsewhere"]) == 0
    assert "Registry one" in capsys.readouterr().out


# corroboration


def test_two_clones_of_one_linked_project_count_once(world, monkeypatch):
    monkeypatch.setenv("MEM_COUNT_TEMP_PROJECTS", "1")
    folder = world.store / "projects" / "mili-ssm-app"
    folder.mkdir(parents=True)
    project_links.write_link(folder, project_links.Link("mili-ssm-app", folder, (OWNER,), (), None))
    second = world.repo("app2", "git@github.com:mili-ssm/app.git")
    first = world.tmp / "work" / "app"
    locations.forget_resolution()
    registry = {
        "clone2": {"path": str(second), "seen": "2026-12-01"},
        "clone1": {"path": str(first), "seen": "2026-12-01"},
    }
    assert decide.counted_projects(registry) == [first]
