"""A writer never changes a parent's record: a handle found only in a parent folder is refused, naming the folder."""

import datetime
from pathlib import Path

import pytest
from memory_cli import mem
from memory_cli.commands import memory as commands
from memory_cli.memories import records

TODAY = datetime.date(2026, 12, 2)
RC_UNKNOWN = 2
CLAIM = "Retries need idempotency keys."
OTHER = "Webhooks need signature checks."

# argv templates: {h} is the parent record, {o} another one of the parent's
COMMANDS = {
    "confirm": ["confirm", "{h}"],
    "observe": ["observe", "{h}"],
    "refute": ["refute", "{h}"],
    "forget": ["forget", "{h}"],
    "triage": ["triage", "accept", "{h}"],
    "triage-project-scope": ["triage", "accept", "--project-scope", "{h}"],
    "supersede": ["supersede", "{h}", "{o}"],
    "merge": ["merge", "{h}", "{o}", "--force"],
    "distinct": ["distinct", "{h}", "{o}"],
    "restore": ["restore", "{h}"],
    "promote-no": ["promote", "--no", "{h}"],
    "promote-draft": ["promote", "{h}"],
    "memory-edit": ["memory", "edit", "{h}", "--no-load"],
    "rules-read": ["rules", "--read", "{h}"],
}


def write(folder: Path, scope: str, claim: str) -> records.Memory:
    return records.write_memory(folder, scope, kind="lesson", claim=claim, body="", today=TODAY)


def snapshot(folder: Path) -> dict[str, bytes]:
    return {str(p.relative_to(folder)): p.read_bytes() for p in folder.rglob("*") if p.is_file()}


class World:
    """home/ws (the parent) holds home/ws/child (the project); the global folder is separate."""

    def __init__(self, home: Path) -> None:
        self.parent = home / "ws"
        self.child = self.parent / "child"
        self.gfolder = home / "global"
        for folder in (self.parent, self.child):
            (folder / ".memory").mkdir(parents=True)
        self.h = f"m:{write(self.parent / '.memory', 'project', CLAIM).handle}"
        self.o = f"m:{write(self.parent / '.memory', 'project', OTHER).handle}"

    def argv(self, name: str, unknown: bool = False) -> list[str]:
        h, o = ("m:nope", "m:nada") if unknown else (self.h, self.o)
        return [a.format(h=h, o=o) for a in COMMANDS[name]]


@pytest.fixture
def world(tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    w = World(home)
    monkeypatch.setenv("MEM_MEMORIES", str(w.gfolder))
    monkeypatch.setenv("MEM_PROJECT", str(w.child))
    monkeypatch.chdir(w.child)
    return w


@pytest.mark.parametrize("name", COMMANDS)
def test_a_parent_handle_is_refused_and_the_parent_stays_untouched(world, name, capsys):
    before = snapshot(world.parent)
    assert mem.main(world.argv(name)) == RC_UNKNOWN
    err = capsys.readouterr().err
    assert (
        f"mem: {world.h} belongs to the parent project ws (..): run the command there, or from there move it here: mem move {world.h} --to child"
        in err
    )
    assert snapshot(world.parent) == before


@pytest.mark.parametrize("name", COMMANDS)
def test_a_handle_unknown_everywhere_is_reported_as_before(world, name, capsys):
    assert mem.main(world.argv(name, unknown=True)) == RC_UNKNOWN
    err = capsys.readouterr().err
    assert "belongs to the parent" not in err and "m:nope" in err


@pytest.mark.parametrize("name", ["confirm", "refute", "forget", "observe"])
def test_a_global_handle_shadowed_by_the_parent_needs_global(world, name, capsys):
    shadowed = write(world.gfolder, "global", CLAIM)
    assert f"m:{shadowed.handle}" == world.h
    before, mine = snapshot(world.parent), snapshot(world.gfolder)
    assert mem.main(world.argv(name)) == RC_UNKNOWN
    assert (
        f"mem: {world.h} belongs to the parent project ws (..): run the command there, or from there move it here: mem move {world.h} --to child; "
        "to change the global record, pass --global"
    ) in capsys.readouterr().err
    assert snapshot(world.gfolder) == mine
    argv = world.argv(name)
    assert mem.main([argv[0], "--global", *argv[1:]]) == 0
    assert snapshot(world.gfolder) != mine
    assert snapshot(world.parent) == before


def test_the_global_hint_is_left_out_where_the_command_has_no_global_flag(world, capsys):
    write(world.gfolder, "global", CLAIM)
    assert mem.main(world.argv("promote-draft")) == RC_UNKNOWN
    err = capsys.readouterr().err
    assert (
        f"belongs to the parent project ws (..): run the command there, or from there move it here: mem move {world.h} --to child"
        in err
        and "--global" not in err
    )


def test_the_hint_needs_the_handle_in_the_global_scope(world, capsys):
    assert mem.main(world.argv("confirm")) == RC_UNKNOWN
    assert "--global" not in capsys.readouterr().err


def test_the_parents_are_read_once_for_several_handles(world, monkeypatch):
    calls = []
    real = commands.find_parents
    monkeypatch.setattr(commands, "find_parents", lambda *a: calls.append(1) or real(*a))
    mem.main(["merge", "m:nope", "m:nada", "--force"])
    assert len(calls) == 1


def test_a_project_handle_wins_over_the_parent_and_the_global_one(world):
    own = write(world.child / ".memory", "project", CLAIM)
    write(world.gfolder, "global", CLAIM)
    assert mem.main(["observe", f"m:{own.handle}"]) == 0


def test_the_opt_out_says_nothing_of_parents(world, capsys):
    (world.child / ".memory" / "workspace.toml").write_text("parents = false\n", encoding="utf-8")
    assert mem.main(world.argv("forget")) == RC_UNKNOWN
    err = capsys.readouterr().err
    assert "parent" not in err and f"no memory named {world.h}" in err


def test_curate_apply_leaves_a_parent_merge(world, tmp_path, capsys):
    actions = tmp_path / "actions.txt"
    actions.write_text(f"merge {world.h} {world.o}\n", encoding="utf-8")
    before = snapshot(world.parent)
    assert mem.main(["curate", "apply", "--safe", "--from", str(actions)]) == 0
    out = capsys.readouterr().out
    assert (
        f"belongs to the parent project ws (..): run the command there, or from there move it here: mem move {world.h} --to child"
        in out
        and "applied 0, left 1" in out
    )
    assert snapshot(world.parent) == before
