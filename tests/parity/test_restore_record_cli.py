"""Differential test of the native `mem restore` of a synthesis or a note of the store against the Python launcher.

One machine (a project in a git repository, a store with a synthesis and notes, a data folder) is built once; each
case resets a copy, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit code,
stdout, stderr and every file under the machine (the logs byte for byte, the undo marker of `restore` stamped by
Python with the real clock, so its `t` is masked; the usage log with its `scope`). The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock and
hands the call over (a log only Python reads; the undo of a group action is in test_restore_group_cli.py).
"""

from __future__ import annotations

import json
import os
import sys
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

SYNTHESIS = "---\ntitle: Topic one\n---\n\n## Summary\n\nNow.\n"
OLD_SYNTHESIS = SYNTHESIS.replace("Now.", "Before.")
OLDER_SYNTHESIS = SYNTHESIS.replace("Now.", "Long ago, café ✓.")
NOTE = "---\ntitle: Alpha\n---\nNow.\n"
OLD_NOTE = NOTE.replace("Now.", "Before.")
NOTE_REL = "knowledge/topic/alpha-note.md"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    for rel, text in {
        "mem-store.yaml": "{}\n",
        "syntheses/topic-one.md": SYNTHESIS,
        NOTE_REL: NOTE,
        "knowledge/other/alpha-notes.md": NOTE,
    }.items():
        path = machine.store / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("restore-record-cli"))


def entry(handle: str, action: str, before: str, **extra: object) -> str:
    fields = {"t": "2026-12-01T10:00:00Z", "action": action, "handle": handle, "before": before}
    return json.dumps({**fields, **extra}, ensure_ascii=False)


def logs(**by_folder: list[str]) -> Callable[[Path], None]:
    """Writes `.curation-log` in the store (`store`) and in its syntheses folder (`syntheses`)."""
    folders = {"store": "", "syntheses": "syntheses"}

    def setup(work: Path) -> None:
        for name, lines in by_folder.items():
            path = work / "home" / "store" / folders[name] / ".curation-log"
            path.write_text("".join(f"{line}\n" for line in lines), encoding="utf-8", newline="")

    return setup


def read_only(work: Path) -> None:
    (work / "home" / "store" / "mem-store.yaml").unlink()


def defers(rig, args, setup):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


def run_one(lone, machine, tmp_path, args, setup=None):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)], setup)
    return code, out, err


# --- a synthesis ------------------------------------------------------------------------------------------------


SYNTHESIS_LOG = logs(
    syntheses=[
        entry("topic-one", "edit", OLDER_SYNTHESIS),
        entry("other", "edit", "x"),
        entry("topic-one", "section", OLD_SYNTHESIS),
    ]
)


@pytest.mark.parametrize("handle", ["s:topic-one", "s:topic-one#", "topic-one"])
def test_a_synthesis_gets_its_newest_logged_text_back(handle, lone, machine, tmp_path):
    handle = handle if handle.startswith("s:") else "s:" + handle
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle], SYNTHESIS_LOG)
    assert (code, out, err) == (0, "s:topic-one\trestored to before section of 2026-12-01\n", "")


def test_restores_of_a_synthesis_walk_back_one_entry_at_a_time(lone, machine, tmp_path):
    outcomes = compare(
        lone, machine, tmp_path, [Call(["restore", "s:topic-one"])] * 3, SYNTHESIS_LOG
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 2]
    assert outcomes[2][2] == "mem: no logged text for s:topic-one: nothing to restore\n"


def test_unreadable_lines_of_the_log_are_counted_on_stderr(lone, machine, tmp_path):
    setup = logs(syntheses=["not json", entry("topic-one", "edit", OLD_SYNTHESIS), "{"])
    code, out, err = run_one(lone, machine, tmp_path, ["restore", "s:topic-one"], setup)
    assert code == 0 and out.startswith("s:topic-one\trestored")
    assert err == "mem: skipped 2 unreadable lines in the curation log\n"


@pytest.mark.parametrize(
    "handle", ["s:nope", "s:topic-one#part", "s:Topic_One", "s:", "s:topic-one-", "s:../x"]
)
def test_a_synthesis_that_does_not_exist_is_refused(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle], SYNTHESIS_LOG)
    assert (code, out) == (2, "") and err.startswith("mem: no synthesis named s:")


def test_a_synthesis_with_no_logged_text_is_refused(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, ["restore", "s:topic-one"])
    assert code == 2 and err == "mem: no logged text for s:topic-one: nothing to restore\n"


@pytest.mark.parametrize("handle", ["s:topic-one", "alpha-note"])
def test_a_store_without_its_marker_is_read_only(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle], read_only)
    assert (code, out) == (2, "") and "which is read-only" in err


# --- a note -----------------------------------------------------------------------------------------------------


NOTE_LOG = logs(
    store=[
        entry("knowledge/topic/alpha-note.md", "edit", "Long ago\n"),
        entry("knowledge/other/alpha-notes.md", "edit", "not this one\n"),
        entry("knowledge/topic/alpha-note.md", "retopic", OLD_NOTE),
    ]
)


@pytest.mark.parametrize("handle", ["alpha-note", NOTE_REL, "knowledge/topic/alpha-note"])
def test_a_note_gets_its_newest_logged_text_back(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle], NOTE_LOG)
    assert (code, out, err) == (0, "alpha-note\trestored to before retopic of 2026-12-01\n", "")


def test_restores_of_a_note_walk_back_one_entry_at_a_time(lone, machine, tmp_path):
    outcomes = compare(lone, machine, tmp_path, [Call(["restore", "alpha-note"])] * 3, NOTE_LOG)
    assert [code for code, _, _ in outcomes] == [0, 0, 2]
    assert outcomes[2][2] == "mem: no logged text for alpha-note: nothing to restore\n"


def test_a_note_with_no_logged_text_is_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", "alpha-note"])
    assert (code, out) == (
        2,
        "",
    ) and err == "mem: no logged text for alpha-note: nothing to restore\n"


def test_a_prefix_of_two_notes_names_a_memory_not_a_note(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, ["restore", "alpha"], NOTE_LOG)
    assert code == 2 and err.startswith("mem: ")


NOTE_FILE = ("home", "store", *NOTE_REL.split("/"))


def note_file(work: Path) -> Path:
    return work.joinpath(*NOTE_FILE)


def after(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def note_bytes(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        note_file(work).write_bytes(data)

    return setup


@pytest.mark.parametrize(
    "handle",
    [
        "./" + NOTE_REL,
        "knowledge/other/../topic/alpha-note.md",
        "knowledge/topic/../topic/alpha-note.md",
    ],
)
def test_a_relative_path_of_the_note_is_resolved_in_the_store(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle], NOTE_LOG)
    assert (code, out, err) == (0, "alpha-note\trestored to before retopic of 2026-12-01\n", "")


@pytest.mark.parametrize("handle", [NOTE_REL, "s:topic-one"])
def test_a_record_removed_after_its_change_is_not_restored(handle, lone, machine, tmp_path):
    def remove(work: Path) -> None:
        note_file(work).unlink()
        (work / "home" / "store" / "syntheses" / "topic-one.md").unlink()

    setup = after(NOTE_LOG, SYNTHESIS_LOG, remove)
    code, out, _ = run_one(lone, machine, tmp_path, ["restore", handle], setup)
    assert (code, out) == (2, "")


@pytest.mark.parametrize("handle", ["alpha-note", "s:topic-one"])
def test_a_record_edited_since_the_log_gets_the_logged_text(handle, lone, machine, tmp_path):
    def edit(work: Path) -> None:
        note_file(work).write_text(NOTE + "More.\n", encoding="utf-8", newline="\n")
        (work / "home" / "store" / "syntheses" / "topic-one.md").write_text(
            SYNTHESIS + "More.\n", encoding="utf-8", newline="\n"
        )

    code, out, _ = run_one(
        lone, machine, tmp_path, ["restore", handle], after(NOTE_LOG, SYNTHESIS_LOG, edit)
    )
    assert code == 0 and "restored to before" in out


def test_an_entry_with_empty_logged_text_empties_the_note(lone, machine, tmp_path):
    setup = logs(store=[entry(NOTE_REL, "edit", "")])
    code, out, _ = run_one(lone, machine, tmp_path, ["restore", "alpha-note"], setup)
    assert code == 0 and out.startswith("alpha-note\trestored")


@pytest.mark.parametrize(
    "current", [b"---\r\ntitle: A\r\n---\r\nNow.\r\n", b"\xef\xbb\xbf" + NOTE.encode()]
)
def test_a_current_file_with_crlf_or_a_bom_is_replaced_whole(current, lone, machine, tmp_path):
    setup = after(NOTE_LOG, note_bytes(current))
    code, out, _ = run_one(lone, machine, tmp_path, ["restore", "alpha-note"], setup)
    assert code == 0 and out.startswith("alpha-note\trestored")


def test_a_note_log_with_an_unreadable_line_still_restores(lone, machine, tmp_path):
    setup = logs(store=["not json", entry(NOTE_REL, "edit", OLD_NOTE), "{"])
    code, out, _ = run_one(lone, machine, tmp_path, ["restore", "alpha-note"], setup)
    assert code == 0 and out.startswith("alpha-note\trestored")


def test_a_note_in_a_group_whose_file_changed_since_is_refused(lone, machine, tmp_path):
    setup = logs(store=[entry(NOTE_REL, "rename", OLD_NOTE, **GROUP)])
    code, out, err = run_one(lone, machine, tmp_path, ["restore", "alpha-note"], setup)
    assert (code, out) == (2, "")
    assert err == (
        f"mem: {NOTE_REL} changed since rename, so nothing was restored: "
        "restore or edit those files by hand\n"
    )


def test_a_synthesis_edited_after_a_group_gets_its_own_entry_back(lone, machine, tmp_path):
    # the file is not as the group left it (its digest is not the file's), so its own entry is the newest change
    setup = logs(
        syntheses=[entry("topic-one", "edit", OLD_SYNTHESIS)],
        store=[entry("syntheses/topic-one.md", "rename", OLD_SYNTHESIS, **GROUP)],
    )
    code, out, err = run_one(lone, machine, tmp_path, ["restore", "s:topic-one"], setup)
    assert (code, out, err) == (0, "s:topic-one\trestored to before edit of 2026-12-01\n", "")


# --- what goes to Python ------------------------------------------------------------------------------------------


GROUP = {"group": "g1", "after": "0" * 64}


def test_a_synthesis_log_line_only_pythons_json_reads_is_skipped(lone, machine, tmp_path):
    setup = logs(syntheses=['{"before": NaN}', entry("topic-one", "edit", OLD_SYNTHESIS)])
    code, out, _ = run_one(lone, machine, tmp_path, ["restore", "s:topic-one"], setup)
    assert code == 0 and out.startswith("s:topic-one\trestored")


def test_a_logged_text_with_a_lone_surrogate_is_refused_where_python_crashes(
    lone, machine, tmp_path
):
    """Python fails with a traceback when it encodes the text to write back; here a clear refusal, nothing written."""
    line = '{"t": "2026-12-01T10:00:00Z", "action": "edit", "handle": "topic-one", "before": "a\\ud800b"}'
    work = reset(machine, tmp_path / "lone")
    logs(syntheses=[line])(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(["restore", "s:topic-one"])])
    assert (code, out) == (1, "")
    assert "lone surrogate" in err and "nothing was written" in err and "Traceback" not in err
    # the write lock in the data folder is machine-local; the store stays as it was
    assert {k: v for k, v in snapshot(work).items() if not k.startswith("home/data/")} == {
        k: v for k, v in before.items() if not k.startswith("home/data/")
    }


UNWRITABLE = {
    "note": (["restore", "alpha-note"], NOTE_LOG, ("knowledge", "topic")),
    "synthesis": (["restore", "s:topic-one"], SYNTHESIS_LOG, ("syntheses",)),
}


@pytest.mark.skipif(
    sys.platform == "win32" or os.geteuid() == 0, reason="needs a folder the process cannot write"
)
@pytest.mark.parametrize("case", list(UNWRITABLE))
def test_a_folder_the_process_cannot_write_is_refused(case, lone, machine, tmp_path):
    # the binary refuses before it writes to the store
    args, log, folder = UNWRITABLE[case]
    for command, name in (([str(LAUNCHER)], "py"), (lone, "lone")):
        work = reset(machine, tmp_path / name)
        log(work)
        folder_path = work.joinpath("home", "store", *folder)
        folder_path.chmod(0o555)
        try:
            before = snapshot(work)
            [(code, _, err)] = execute(command, machine, work, [Call(args)])
            after_call = snapshot(work)
        finally:
            folder_path.chmod(0o755)
        if command == lone:
            stored = [
                {key: value for key, value in taken.items() if key.startswith("home/store")}
                for taken in (before, after_call)
            ]
            assert stored[0] == stored[1], "the binary wrote into a folder it cannot write"
            assert (code, "cannot write" in err) == (2, True), err
        else:
            assert code == 2 and "[Errno 13] Permission denied" in err


def test_a_synthesis_with_no_store_folder_is_refused(lone, machine, tmp_path):
    call = Call(["--root", "nowhere", "restore", "s:topic-one"])
    answered(lone, machine, tmp_path, call, None, 2, "no writable store")
