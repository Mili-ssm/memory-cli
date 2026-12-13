"""Differential test of the native `mem restore` of a synthesis or a note of the store against the Python launcher.

One machine (a project in a git repository, a store with a synthesis and notes, a data folder) is built once; each
case resets a copy, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit code,
stdout, stderr and every file under the machine (the logs byte for byte, the undo marker of `restore` stamped by
Python with the real clock, so its `t` is masked; the usage log with its `scope`). The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock and
hands the call over (the undo of a group action, a log only Python reads).
"""

from __future__ import annotations

import json
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import (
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
    assert "mem-py" in err and code != 0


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


# --- what goes to Python ------------------------------------------------------------------------------------------


GROUP = {"group": "g1", "after": "0" * 64}
DEFERRED = {
    "note-in-a-group": (
        ["restore", "alpha-note"],
        logs(store=[entry(NOTE_REL, "rename", OLD_NOTE, **GROUP)]),
    ),
    "synthesis-in-a-group": (
        ["restore", "s:topic-one"],
        logs(
            syntheses=[entry("topic-one", "edit", OLD_SYNTHESIS)],
            store=[entry("syntheses/topic-one.md", "rename", OLD_SYNTHESIS, **GROUP)],
        ),
    ),
    "log-line-only-python-reads": (
        ["restore", "s:topic-one"],
        logs(syntheses=['{"before": NaN}', entry("topic-one", "edit", OLD_SYNTHESIS)]),
    ),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, setup = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, setup)
