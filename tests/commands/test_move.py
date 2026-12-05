"""`mem move m:<h> --to parent|<child path>`: copy to the target, mark the source; every refusal writes nothing."""

import datetime
import os
from pathlib import Path

import pytest
from children_world import World
from memory_cli import mem
from memory_cli.commands.memory import moves as commands
from memory_cli.core import safe_io
from memory_cli.memories import move, parse
from support.markers import posix_permissions
from support.modes import assert_mode

RC_REFUSED = 2
HANDLE = "kiln-keys"
SOURCE_TEXT = (
    "---\nkind: lesson\nclaim: Kiln keys need rotation.\ncreated: 2026-11-01\nobserved: 3\n"
    "status: active\ncustom_key: kept\ndistinct_from:\n- m:other\npromote: no\n---\nBody line.\n"
)


@pytest.fixture
def world(tmp_path, monkeypatch):
    w = World(tmp_path)
    w.activate(monkeypatch)
    return w


def place(folder, text=SOURCE_TEXT, handle=HANDLE):
    (folder / f"{handle}.md").write_text(text, encoding="utf-8")
    return folder / f"{handle}.md"


def run(capsys, *argv):
    code = mem.main(list(argv))
    out = capsys.readouterr()
    return code, out.out, out.err


def meta_body(path):
    return parse._split(path.read_text(encoding="utf-8"))


def tree(*folders):
    return {str(p): p.read_bytes() for f in folders for p in sorted(f.rglob("*")) if p.is_file()}


def at(monkeypatch, project):
    monkeypatch.setenv("MEM_PROJECT", str(project))
    monkeypatch.chdir(project)


@pytest.mark.parametrize("route", [("ws", "app", "app"), ("app", "parent", "ws")])
def test_a_move_copies_every_key_and_marks_the_source(world, monkeypatch, capsys, route):
    start, to, target = route
    folders = {"ws": world.ws, "app": world.app}
    at(monkeypatch, folders[start])
    source = place(folders[start] / ".memory")
    before_meta, before_body = meta_body(source)
    code, out, _ = run(capsys, "move", f"m:{HANDLE}", "--to", to)
    assert code == 0
    assert out.startswith(f"m:{HANDLE}\tmoved to ")
    copy_meta, copy_body = meta_body(folders[target] / ".memory" / f"{HANDLE}.md")
    added = {"moved_from", "moved_on"}
    assert {k: v for k, v in copy_meta.items() if k not in added} == before_meta
    assert copy_meta["custom_key"] == "kept" and copy_meta["distinct_from"] == ["m:other"]
    assert copy_body == before_body == "Body line.\n"
    assert (
        (folders[target] / ".memory" / f"{HANDLE}.md")
        .read_text(encoding="utf-8")
        .endswith("---\nBody line.\n")
    )
    assert (
        copy_meta["moved_from"] == f"{os.path.relpath(folders[start], folders[target])}/m:{HANDLE}"
    )
    assert copy_meta["moved_on"] == datetime.date.today().isoformat()
    meta, _ = meta_body(source)
    assert meta["status"] == "superseded" and meta["superseded_by"] == f"m:{HANDLE}"
    assert meta["moved_to"] == f"{os.path.relpath(folders[target], folders[start])}/m:{HANDLE}"
    assert {
        k: v for k, v in meta.items() if k not in {*added, "moved_to", "status", "superseded_by"}
    } == {k: v for k, v in before_meta.items() if k != "status"}
    assert (folders[start] / ".memory" / ".curation-log").read_text(encoding="utf-8").count(
        '"action": "move"'
    ) == 1


def test_a_taken_name_is_refused_and_nothing_is_written(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    place(world.app / ".memory", SOURCE_TEXT.replace("Kiln keys", "Other keys"))
    before = tree(world.ws / ".memory", world.app / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and f"m:{HANDLE} already exists in app" in err
    assert tree(world.ws / ".memory", world.app / ".memory") == before


@pytest.mark.parametrize("to", ["nowhere", "../elsewhere", "svc/.."])
def test_a_target_outside_the_parent_and_child_set_is_refused(world, monkeypatch, capsys, to):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    before = tree(world.ws, world.store)
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", to)
    assert code == RC_REFUSED and "not the parent or a registered child" in err
    assert str(world.home) not in err
    assert tree(world.ws, world.store) == before


def test_a_sibling_is_not_a_child(world, monkeypatch, capsys):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "../svc")
    assert code == RC_REFUSED and "not the parent or a registered child" in err


def test_a_target_folder_that_is_a_symlink_is_refused(world, monkeypatch, capsys, tmp_path):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    real = tmp_path / "elsewhere"
    (world.app / ".memory").rename(real)
    (world.app / ".memory").symlink_to(real)
    before = tree(real, world.ws / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and "symlink" in err
    assert str(tmp_path) not in err and str(Path.home()) not in err
    assert tree(real, world.ws / ".memory") == before


def test_a_linked_project_does_not_move_into_a_local_folder(world, monkeypatch, capsys):
    at(monkeypatch, world.svc)
    place(world.store / "projects" / "svc")
    before = tree(world.store, world.ws / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "parent")
    assert code == RC_REFUSED and "linked in the store" in err
    assert tree(world.store, world.ws / ".memory") == before


def test_a_local_project_moves_into_a_linked_one(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "svc")
    assert code == 0, err
    copy, _ = meta_body(world.store / "projects" / "svc" / f"{HANDLE}.md")
    assert copy["moved_from"] == f"../m:{HANDLE}" and copy["custom_key"] == "kept"


@pytest.mark.inprocess_only
def test_a_crash_between_copy_and_mark_is_finished_by_running_it_again(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    source = place(world.ws / ".memory")
    real = move.update

    def failing(memory, today, **changes):
        if memory.path == source:
            raise OSError("disk went away")
        return real(memory, today, **changes)

    monkeypatch.setattr(move, "update", failing)
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "app")[0] == RC_REFUSED
    assert meta_body(source)[0]["status"] == "active"
    monkeypatch.setattr(move, "update", real)
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == 0, err
    assert sorted(p.name for p in (world.app / ".memory").glob(f"{HANDLE}*")) == [f"{HANDLE}.md"]
    assert meta_body(source)[0]["status"] == "superseded"


def test_a_moved_source_is_not_moved_again(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "app")[0] == 0
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and f"m:{HANDLE} moved to app" in err


@pytest.mark.parametrize(
    "argv",
    [
        ["confirm"],
        ["refute"],
        ["forget"],
        ["observe"],
        ["distinct", "m:other"],
        ["supersede", "m:other"],
        ["merge", "m:other"],
        ["promote"],
    ],
)
def test_a_write_to_a_moved_source_names_the_live_place(world, monkeypatch, capsys, argv):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    place(world.app / ".memory", SOURCE_TEXT.replace("Kiln", "Glaze"), "other")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    before = tree(world.app / ".memory", world.ws / ".memory")
    verb, *rest = argv
    code, _, err = run(capsys, verb, f"m:{HANDLE}", *rest)
    assert code == RC_REFUSED
    assert f"mem: m:{HANDLE} moved to ..: run it there" in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


@pytest.mark.parametrize("verb", ["restore", "show"])
def test_restore_and_show_of_a_moved_source_are_not_refused_as_moved(
    world, monkeypatch, capsys, verb
):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    _, _, err = run(capsys, verb, f"m:{HANDLE}")
    assert "run it there" not in err


def test_show_prints_where_the_memory_went_and_where_it_came_from(world, monkeypatch, capsys):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    assert f"moved to: ../m:{HANDLE}" in run(capsys, "show", f"m:{HANDLE}")[1]
    at(monkeypatch, world.ws)
    assert f"moved from: app/m:{HANDLE}" in run(capsys, "show", f"m:{HANDLE}")[1]


@pytest.mark.inprocess_only
def test_the_parent_lookups_run_once_per_move(world, monkeypatch, capsys):
    at(monkeypatch, world.app)
    place(world.app / ".memory")
    calls = []
    real = move.find_parents
    monkeypatch.setattr(move, "find_parents", lambda *a: calls.append(1) or real(*a))
    run(capsys, "move", f"m:{HANDLE}", "--to", "parent")
    assert len(calls) == 1 and commands.move is move


def test_a_symlink_as_the_target_file_name_is_refused(world, monkeypatch, capsys, tmp_path):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    real = tmp_path / "outside.md"
    real.write_text("outside", encoding="utf-8")
    (world.app / ".memory" / f"{HANDLE}.md").symlink_to(real)
    before = tree(world.ws / ".memory", world.app / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and "already exists" in err
    assert tree(world.ws / ".memory", world.app / ".memory") == before
    assert real.read_text(encoding="utf-8") == "outside"


@pytest.mark.inprocess_only
def test_a_crash_while_publishing_leaves_no_copy_and_a_rerun_completes(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    source = place(world.ws / ".memory")
    final = world.app / ".memory" / f"{HANDLE}.md"
    real = move._publish

    def failing(tmp, path):
        raise OSError("power cut")

    monkeypatch.setattr(move, "_publish", failing)
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "app")[0] == RC_REFUSED
    assert not final.exists() and meta_body(source)[0]["status"] == "active"
    monkeypatch.setattr(move, "_publish", real)
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == 0, err
    assert meta_body(final)[0]["moved_from"] == f"../m:{HANDLE}"
    assert not list((world.app / ".memory").glob(".*.tmp"))
    assert meta_body(source)[0]["status"] == "superseded"


def test_a_file_system_without_hard_links_still_moves(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    source = place(world.ws / ".memory")
    final = world.app / ".memory" / f"{HANDLE}.md"

    def no_links(src, dst):
        raise PermissionError("hard links not supported")

    monkeypatch.setattr(move.os, "link", no_links)
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == 0, err
    assert meta_body(final)[0]["moved_from"] == f"../m:{HANDLE}"
    assert meta_body(source)[0]["status"] == "superseded"
    assert not list((world.app / ".memory").glob(".*.tmp"))


def test_a_leftover_temporary_file_does_not_block_a_move(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    (world.app / ".memory" / f".{HANDLE}.md.leftover.tmp").write_text("half", encoding="utf-8")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == 0, err
    assert (
        meta_body(world.app / ".memory" / f"{HANDLE}.md")[0]["claim"] == "Kiln keys need rotation."
    )


@pytest.mark.inprocess_only
def test_a_source_changed_after_an_interrupted_move_is_not_moved_again(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    source = place(world.ws / ".memory")
    real = move.update

    def failing(memory, today, **changes):
        if memory.path == source:
            raise OSError("disk went away")
        return real(memory, today, **changes)

    monkeypatch.setattr(move, "update", failing)
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "app")[0] == RC_REFUSED
    monkeypatch.setattr(move, "update", real)
    assert run(capsys, "confirm", f"m:{HANDLE}")[0] == 0
    before = tree(world.ws / ".memory", world.app / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and "changed in this project since the interrupted move to app" in err
    assert str(world.home) not in err
    assert tree(world.ws / ".memory", world.app / ".memory") == before


def test_scrub_shows_paths_from_the_project(tmp_path):
    project, other = tmp_path / "ws", tmp_path / "ws" / "app"
    text = f"{other}/.memory/x.md is a symlink; {project}/.memory/y.md; {Path.home()}/z"
    assert (
        move.scrub(text, project, other, start=project)
        == "app/.memory/x.md is a symlink; ./.memory/y.md; ~/z"
    )


@pytest.mark.inprocess_only
def test_an_os_error_from_the_move_prints_no_absolute_path(world, monkeypatch, capsys, tmp_path):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")

    def failing(tmp, path):
        raise safe_io.UnsafePathError(f"{path} is a symlink")

    monkeypatch.setattr(move, "_publish", failing)
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and "symlink" in err
    assert str(tmp_path) not in err and str(Path.home()) not in err


# --- undo (restore of a move) ---


def _moved_up(world, monkeypatch, capsys):
    at(monkeypatch, world.app)
    source = place(world.app / ".memory")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    return source, world.ws / ".memory" / f"{HANDLE}.md"


def _assert_undone(source, copy):
    meta, _ = meta_body(source)
    assert meta["status"] == "active"
    assert not {"superseded_by", "moved_to", "moved_on"} & meta.keys()
    cmeta, _ = meta_body(copy)
    assert cmeta["status"] == "forgotten" and cmeta["superseded_by"] == f"m:{HANDLE}"
    assert (
        cmeta["moved_to"]
        == f"{os.path.relpath(source.parent.parent, copy.parent.parent)}/m:{HANDLE}"
    )


@pytest.mark.parametrize("side", ["source", "copy"])
def test_restore_undoes_a_move_from_either_side_without_a_curation_log(
    world, monkeypatch, capsys, side
):
    source, copy = _moved_up(world, monkeypatch, capsys)
    for log in (source.parent / ".curation-log", copy.parent / ".curation-log"):
        log.unlink(missing_ok=True)
    at(monkeypatch, world.app if side == "source" else world.ws)
    code, out, _ = run(capsys, "restore", f"m:{HANDLE}")
    assert code == 0 and "move undone" in out
    _assert_undone(source, copy)
    for path in (source, copy):
        assert (path.parent / ".curation-log").read_text(encoding="utf-8").count(
            '"action": "unmove"'
        ) == 1
    at(monkeypatch, world.ws)
    assert HANDLE not in run(capsys, "search", "Kiln")[1]


def test_an_undo_with_an_unreachable_other_side_changes_nothing(world, monkeypatch, capsys):
    _, copy = _moved_up(world, monkeypatch, capsys)
    copy.rename(copy.with_name("elsewhere.md"))
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "unreachable" in err and ".." in err
    assert str(world.home) not in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_an_undo_to_a_project_that_is_no_longer_a_parent_changes_nothing(
    world, monkeypatch, capsys
):
    source, _ = _moved_up(world, monkeypatch, capsys)
    text = source.read_text(encoding="utf-8").replace("moved_to: ../m:", "moved_to: ../svc/m:")
    source.write_text(text, encoding="utf-8")
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "not the parent or a registered child" in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_a_move_is_not_undone_twice(world, monkeypatch, capsys):
    _moved_up(world, monkeypatch, capsys)
    assert run(capsys, "restore", f"m:{HANDLE}")[0] == 0
    at(monkeypatch, world.ws)
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "already restored" in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_an_interrupted_undo_is_finished_from_the_source(world, monkeypatch, capsys):
    source, copy = _moved_up(world, monkeypatch, capsys)
    cmeta = copy.read_text(encoding="utf-8").replace("status: active", "status: forgotten")
    copy.write_text(
        cmeta.replace(
            "moved_from:", f"superseded_by: m:{HANDLE}\nmoved_to: app/m:{HANDLE}\nmoved_from:"
        ),
        encoding="utf-8",
    )
    assert run(capsys, "restore", f"m:{HANDLE}")[0] == 0
    meta, _ = meta_body(source)
    assert meta["status"] == "active" and "moved_to" not in meta


def test_restore_of_a_memory_that_never_moved_still_uses_the_log(world, monkeypatch, capsys):
    at(monkeypatch, world.app)
    path = place(world.app / ".memory")
    assert run(capsys, "forget", f"m:{HANDLE}")[0] == 0
    assert "status: forgotten" in path.read_text(encoding="utf-8")
    assert run(capsys, "restore", f"m:{HANDLE}")[0] == 0
    assert "status: active" in path.read_text(encoding="utf-8")


def test_a_second_restore_after_an_undo_is_refused_from_the_source(world, monkeypatch, capsys):
    source, copy = _moved_up(world, monkeypatch, capsys)
    assert run(capsys, "restore", f"m:{HANDLE}")[0] == 0
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "was a move" in err and f"mem move m:{HANDLE} --to" in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before
    _assert_undone(source, copy)


def test_a_move_on_after_the_move_is_not_undone_from_the_first_source(world, monkeypatch, capsys):
    at(monkeypatch, world.core)
    place(world.core / ".memory")
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    at(monkeypatch, world.app)
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    at(monkeypatch, world.core)
    before = tree(world.core / ".memory", world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "undo that later change first" in err
    assert "../../m:" in err and str(world.home) not in err
    assert tree(world.core / ".memory", world.app / ".memory", world.ws / ".memory") == before


def test_a_reworded_copy_is_not_undone_from_the_source(world, monkeypatch, capsys):
    _source, copy = _moved_up(world, monkeypatch, capsys)
    text = copy.read_text(encoding="utf-8").replace("status: active", "status: superseded")
    copy.write_text(text.replace("moved_from:", "superseded_by: m:reworded\nmoved_from:"))
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "m:reworded" in err and "undo that later change first" in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


@pytest.mark.inprocess_only
def test_an_os_error_from_an_undo_prints_no_absolute_path(world, monkeypatch, capsys):
    _moved_up(world, monkeypatch, capsys)
    before = tree(world.app / ".memory", world.ws / ".memory")

    def failing(memory, action):
        raise OSError(f"cannot write {memory.path.parent}/.curation-log")

    monkeypatch.setattr(move.journal, "log_before", failing)
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and ".curation-log" in err
    assert str(world.home) not in err and str(world.home.parent) not in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_an_undo_through_a_symlinked_segment_is_refused(world, monkeypatch, capsys):
    source, _ = _moved_up(world, monkeypatch, capsys)
    (world.home / "link").symlink_to(world.ws)
    text = source.read_text(encoding="utf-8").replace("moved_to: ../m:", "moved_to: ../../link/m:")
    source.write_text(text, encoding="utf-8")
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "restore", f"m:{HANDLE}")
    assert code == RC_REFUSED and "symlink" in err and str(world.home) not in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_moving_a_memory_back_down_names_the_restore_when_the_child_holds_its_original(
    world, monkeypatch, capsys
):
    _moved_up(world, monkeypatch, capsys)
    at(monkeypatch, world.ws)
    before = tree(world.app / ".memory", world.ws / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and f"mem restore m:{HANDLE}" in err and "original" in err
    assert "not overwritten" not in err and str(world.home) not in err
    assert tree(world.app / ".memory", world.ws / ".memory") == before


def test_another_memory_holding_the_name_keeps_the_plain_refusal(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    place(world.app / ".memory")
    code, _, err = run(capsys, "move", f"m:{HANDLE}", "--to", "app")
    assert code == RC_REFUSED and "not overwritten" in err and "mem restore" not in err


def test_show_says_an_undone_copy_is_back_instead_of_a_new_move(world, monkeypatch, capsys):
    _moved_up(world, monkeypatch, capsys)
    assert run(capsys, "restore", f"m:{HANDLE}")[0] == 0
    at(monkeypatch, world.ws)
    out = run(capsys, "show", f"m:{HANDLE}")[1]
    assert "move undone: the memory is back in app" in out
    assert "moved to:" not in out and "moved from:" not in out


def test_show_keeps_the_move_lines_of_a_live_move(world, monkeypatch, capsys):
    _moved_up(world, monkeypatch, capsys)
    out = run(capsys, "show", f"m:{HANDLE}")[1]
    assert "moved to: ../m:" in out and "move undone" not in out
    at(monkeypatch, world.ws)
    out = run(capsys, "show", f"m:{HANDLE}")[1]
    assert "moved from: app/m:" in out and "move undone" not in out


def test_the_command_a_refusal_names_works_where_it_says(world, monkeypatch, capsys):
    at(monkeypatch, world.ws)
    place(world.ws / ".memory")
    at(monkeypatch, world.app)
    code, _, err = run(capsys, "forget", f"m:{HANDLE}")
    assert code == RC_REFUSED
    assert f"mem move m:{HANDLE} --to app" in err and str(world.home) not in err
    at(monkeypatch, world.ws)
    assert run(capsys, "move", f"m:{HANDLE}", "--to", "app")[0] == 0
    at(monkeypatch, world.app)
    code, _, err = run(capsys, "forget", f"m:{HANDLE}")
    assert code == 0 or "belongs to" not in err
    at(monkeypatch, world.ws)
    place(world.ws / ".memory", handle="up-only")
    at(monkeypatch, world.app)
    assert run(capsys, "move", "m:up-only", "--to", "parent")[0] == RC_REFUSED


def test_a_child_refusal_for_a_parent_memory_names_the_move_run_from_the_child(
    world, monkeypatch, capsys
):
    at(monkeypatch, world.app)
    place(world.app / ".memory", handle="down-only")
    at(monkeypatch, world.ws)
    code, _, err = run(capsys, "forget", "m:down-only")
    assert code == RC_REFUSED and "mem move m:down-only --to parent" in err
    at(monkeypatch, world.app)
    assert run(capsys, "move", "m:down-only", "--to", "parent")[0] == 0


@posix_permissions
def test_a_published_copy_has_the_mode_of_a_written_memory(world, monkeypatch, capsys):
    mask = os.umask(0o022)
    try:
        at(monkeypatch, world.app)
        place(world.app / ".memory")
        assert run(capsys, "move", f"m:{HANDLE}", "--to", "parent")[0] == 0
    finally:
        os.umask(mask)
    assert_mode(world.ws / ".memory" / f"{HANDLE}.md", 0o644)
