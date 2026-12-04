"""Which memories a command sees from here, and in which order: the project, its parents nearest first, the global
folder, and (for the writers) the children. The read path (`mem show`) and the write path (`mem confirm`) answer the
same questions, so each case asks both."""

import datetime
import os
from pathlib import Path

import pytest
from children_world import World as ChildrenWorld
from memory_cli import mem
from memory_cli.memories import records, visible
from support.linked import linked_project

TODAY = datetime.date(2026, 12, 2)
CLAIM = "Retries need idempotency keys."
RC_REFUSED = 2


def write(folder: Path, scope: str, claim: str = CLAIM) -> str:
    folder.mkdir(parents=True, exist_ok=True)
    memory = records.write_memory(folder, scope, kind="lesson", claim=claim, body="", today=TODAY)
    return f"m:{memory.handle}"


def run(capsys, *argv: str) -> tuple[int, str, str]:
    code = mem.main(["--root", str(Path.cwd() / "no-store"), *argv])
    out = capsys.readouterr()
    return code, out.out, out.err


def snapshot(folder: Path) -> dict[str, bytes]:
    return {str(p.relative_to(folder)): p.read_bytes() for p in folder.rglob("*") if p.is_file()}


def first_line(out: str) -> str:
    return out.splitlines()[0]


class World:
    """home/org/ws/proj is the project; home/org/ws and home/org are its parents; home/global is the global folder."""

    def __init__(self, home: Path) -> None:
        self.org = home / "org"
        self.ws = self.org / "ws"
        self.proj = self.ws / "proj"
        self.gfolder = home / "global"
        self.proj.mkdir(parents=True)

    def at(self, where: str) -> Path:
        return {
            "project": self.proj / ".memory",
            "near": self.ws / ".memory",
            "far": self.org / ".memory",
            "global": self.gfolder,
        }[where]

    def put(self, *scopes: str) -> str:
        handles = {write(self.at(s), "global" if s == "global" else "project") for s in scopes}
        (handle,) = handles
        return handle


@pytest.fixture
def world(tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    monkeypatch.setenv("HOME", str(home))
    w = World(home)
    monkeypatch.setenv("MEM_MEMORIES", str(w.gfolder))
    monkeypatch.setenv("MEM_PROJECT", str(w.proj))
    monkeypatch.chdir(w.proj)
    return w


# the first scope that holds the handle wins, and its label names where it was found
READ_ORDER = [
    (("project", "near", "far", "global"), "project"),
    (("near", "far", "global"), "parent: ws"),
    (("far", "global"), "parent: org"),
    (("global",), "global"),
]


@pytest.mark.parametrize(("holders", "label"), READ_ORDER)
def test_show_reads_the_project_then_parents_nearest_first_then_global(
    world, capsys, holders, label
):
    handle = world.put(*holders)
    _, out, _ = run(capsys, "show", handle)
    assert first_line(out) == f"== {handle} ({label})"


def opt_out(folder: Path) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "workspace.toml").write_text("parents = false\n", encoding="utf-8")


def test_show_without_parents_skips_them(world, capsys):
    handle = world.put("near", "far")
    opt_out(world.at("project"))
    _, out, err = run(capsys, "show", handle)
    assert not out and f"no memory {handle}" in err
    world.put("global")
    _, out, _ = run(capsys, "show", handle)
    assert first_line(out) == f"== {handle} (global)"


def test_show_stops_the_walk_at_a_parent_that_opts_out(world, capsys):
    handle = world.put("far")
    opt_out(world.at("near"))
    _, out, err = run(capsys, "show", handle)
    assert not out and f"no memory {handle}" in err
    world.put("near")
    _, out, _ = run(capsys, "show", handle)
    assert first_line(out) == f"== {handle} (parent: ws)"


def parent_refusal(handle: str, owner: str, to: str = "proj") -> str:
    return (
        f"mem: {handle} belongs to the parent project {owner}: "
        f"run the command there, or from there move it here: mem move {handle} --to {to}"
    )


def test_confirm_prefers_the_project_over_its_parents(world, capsys):
    handle = world.put("project", "near", "far", "global")
    before = {s: snapshot(world.at(s)) for s in ("near", "far", "global")}
    assert run(capsys, "confirm", handle)[0] == 0
    assert {s: snapshot(world.at(s)) for s in ("near", "far", "global")} == before


@pytest.mark.parametrize(
    ("holders", "owner", "to"),
    [
        (("near", "far"), "ws (..)", "proj"),
        (("far",), "org (../..)", "ws/proj"),
        (("far", "global"), "org (../..)", "ws/proj"),
    ],
)
def test_confirm_names_the_nearest_parent_that_holds_the_handle(world, capsys, holders, owner, to):
    handle = world.put(*holders)
    code, _, err = run(capsys, "confirm", handle)
    hint = "; to change the global record, pass --global" if "global" in holders else ""
    assert code == RC_REFUSED
    assert err.splitlines()[0] == parent_refusal(handle, owner, to) + hint


def test_confirm_reaches_the_global_record_only_when_no_parent_holds_it(world, capsys):
    handle = world.put("global")
    before = snapshot(world.at("global"))
    assert run(capsys, "confirm", handle)[0] == 0
    assert snapshot(world.at("global")) != before


def test_confirm_without_parents_ignores_them(world, capsys):
    handle = world.put("near")
    opt_out(world.at("project"))
    code, _, err = run(capsys, "confirm", handle)
    assert code == RC_REFUSED
    assert f"mem: no memory named {handle}" in err and "belongs to" not in err


@pytest.fixture
def kids(tmp_path, monkeypatch):
    w = ChildrenWorld(tmp_path)
    w.activate(monkeypatch)
    return w


def test_confirm_lets_a_global_record_shadow_a_child(kids, capsys, tmp_path):
    # `app-live` lives in the child `app`; the same name in the global folder shadows it
    code, _, err = run(capsys, "confirm", "m:app-live")
    assert code == RC_REFUSED and "belongs to the child project app (app)" in err
    gfolder = tmp_path / "gmem"
    gfolder.mkdir(exist_ok=True)
    (gfolder / "app-live.md").write_text(
        "---\nkind: lesson\nclaim: Global twin.\ncreated: 2026-11-01\nobserved: 1\nstatus: active\n---\n",
        encoding="utf-8",
    )
    _, _, err = run(capsys, "confirm", "m:app-live")
    assert "belongs to the child" not in err


def test_a_linked_project_is_the_project_scope_for_both_paths(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("HOME", str(tmp_path))
    project, folder, _ = linked_project(tmp_path, monkeypatch)
    parent = project.parent / ".memory"
    handle = write(parent, "project")
    assert write(folder, "project") == handle
    _, out, _ = run(capsys, "show", handle)
    assert first_line(out) == f"== {handle} (project)"
    before = snapshot(parent)
    assert run(capsys, "confirm", handle)[0] == 0
    assert snapshot(parent) == before
    (folder / f"{handle.removeprefix('m:')}.md").unlink()
    _, out, _ = run(capsys, "show", handle)
    assert first_line(out) == f"== {handle} (parent: work)"
    code, _, err = run(capsys, "confirm", handle)
    assert code == RC_REFUSED and err.splitlines()[0].startswith(
        f"mem: {handle} belongs to the parent project work ("
    )


def test_search_prints_the_lists_in_the_same_order(world, capsys):
    world.put("project", "near", "far", "global")
    _, out, _ = run(capsys, "search", "--scope", "memories", "idempotency")
    heads = [line for line in out.splitlines() if line.startswith("--")]
    assert heads == [
        "-- memories (project) --",
        "-- memories (parent: ws) --",
        "-- memories (parent: org) --",
        "-- memories (global) --",
    ]


def test_search_with_children_prints_the_children_before_global(kids, capsys, tmp_path):
    write(tmp_path / "gmem", "global", "Kiln retries in the global folder need a cap.")
    _, out, _ = run(capsys, "search", "--children", "--scope", "memories", "kiln retries")
    heads = [line for line in out.splitlines() if line.startswith("--")]
    assert heads == [
        "-- memories (project) --",
        "-- memories (child: app) --",
        "-- memories (child: core) --",
        "-- memories (child: svc) --",
        "-- memories (global) --",
    ]


def test_an_unreadable_project_root_leaves_only_the_global_folder(world, monkeypatch):
    def refuse(*_args, **_kwargs):
        raise OSError("working folder gone")

    monkeypatch.setattr(visible, "project_root", refuse)
    assert visible.current_project(world.proj, {}) is None
    project, global_ = visible.own_folders(world.proj, os.environ, None)
    assert project is None and global_ is not None
