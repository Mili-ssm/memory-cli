"""Differential test of the native `mem curate --done` against the Python launcher (Task 12h2 of the Rust port plan).

Same method as `test_curate_cli.py`, whose machines it reuses: each case runs the command through `mem-py` and the
lone Rust binary on a fresh copy, and exit code, stdout, stderr and every file (the marks and the passes of the data
folder included) are compared. The deferral cases show that the binary writes nothing and hands the call over: a
state file that cannot be read, a linked state file, a lesson record Python names
on stderr. A store that is a git repository is committed after the pass: `test_curate_commit_cli.py`.
"""

from __future__ import annotations

import json
import os
import sys
from typing import TYPE_CHECKING, Any

import pytest
from parity.curate_world import FIVE, GLOBAL_QUEUE, PROJECT_QUEUE, SETS, build, record
from parity.refusals_w2a import refused_natively
from parity.write_cli_world import Call, compare, execute, remove_tree, reset, snapshot

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import Machine

pytestmark = pytest.mark.slow

DONE = ["curate", "--done"]
UNICODE = {"café-a": record("Use the café cache for the nightly export job")}


def data_file(name: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "data"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / name).write_text(text, encoding="utf-8", newline="\n")

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


@pytest.fixture(scope="module", params=list(SETS))
def world(request, tmp_path_factory) -> tuple[str, Machine]:
    project_records, global_records = SETS[request.param]
    return request.param, build(
        tmp_path_factory.mktemp("curate-done"), project_records, global_records
    )


@pytest.mark.parametrize(
    "args",
    [
        DONE,
        [*DONE, "--project"],
        [*DONE, "--global"],
        ["curate", "--global", "--done"],
        ["curate", "--do"],
        ["curate", "--done", "--done"],
    ],
    ids=["both", "project", "global", "global-first", "abbreviated", "twice"],
)
def test_the_pass_is_recorded_as_python_records_it(args, lone, world, tmp_path):
    _, machine = world
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args)])
    assert (code, err) == (0, "")
    both = (DONE, ["curate", "--do"], ["curate", "--done", "--done"])
    assert out.count("recorded") == (2 if args in both else 1)


def test_the_global_scope_is_told_first_and_the_marks_name_each_item(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-order"), PROJECT_QUEUE, GLOBAL_QUEUE)
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(DONE)])
    assert [line.rsplit("(", 1)[1] for line in out.splitlines()] == ["global)", "project)"]


def test_a_second_pass_and_foreign_entries_are_kept_as_python_keeps_them(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-state"), PROJECT_QUEUE, GLOBAL_QUEUE)
    setup = together(
        data_file("curated.json", json.dumps({"/elsewhere": "2026-01-02", "/x": "20260103"})),
        data_file(
            "curated-items.json",
            json.dumps({"/elsewhere": ["b", "a", "a"], "/bad": [1], "/n": "x", "/ok": []}),
        ),
    )
    calls = [Call(DONE), Call([*DONE, "--project"])]
    compare(lone, machine, tmp_path, calls, setup)


@pytest.mark.parametrize(
    "text", ["not json", "[1, 2]", '{"a": "b"}', '{"a": ["é"]}'], ids=["bad", "list", "str", "uni"]
)
def test_a_state_file_that_is_not_what_python_expects_starts_empty(
    text, lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-odd"), FIVE, {})
    setup = together(data_file("curated.json", text), data_file("curated-items.json", text))
    compare(lone, machine, tmp_path, [Call(DONE)], setup)


def test_a_state_file_that_is_not_text_starts_empty_for_the_marks(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-done-bytes"), FIVE, {})

    def setup(work: Path) -> None:
        folder = work / "home" / "data"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "curated-items.json").write_bytes(b"\xff\xfe{}")

    compare(lone, machine, tmp_path, [Call(DONE)], setup)


def test_non_ascii_handles_are_written_as_json_dumps_writes_them(lone, tmp_path_factory, tmp_path):
    two = {**UNICODE, "café-b": record("Use the café cache for the nightly export job")}
    machine = build(tmp_path_factory.mktemp("curate-done-uni"), two, {})
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(DONE)])
    assert "recorded" in out


@pytest.mark.skipif(sys.platform == "win32", reason="a file name that is not UTF-8 needs POSIX")
def test_an_invalid_byte_in_a_handle_is_written_as_json_dumps_writes_it(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-bytes"), UNICODE, {})
    odd = os.fsencode(machine.project / ".memory") + b"/caf\xe9-b.md"
    try:
        with open(odd, "wb") as handle:
            handle.write(UNICODE["café-a"].encode("utf-8"))
    except OSError:
        pytest.skip("this file system refuses a name that is not UTF-8")
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(DONE)])
    assert "recorded" in out


def test_without_a_project_only_the_global_folder_is_covered(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-done-away"), FIVE, GLOBAL_QUEUE)
    [(_, out, _)] = compare(lone, machine, tmp_path, [Call(DONE, where="elsewhere")])
    assert out.count("recorded") == 1


def test_a_store_root_and_a_folder_missing_are_read_as_python_reads_them(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-root"), {}, GLOBAL_QUEUE)
    calls = [Call(["--root", str(machine.store), *DONE], where="elsewhere"), Call(DONE)]
    compare(lone, machine, tmp_path, calls)


def without_git(work: Path) -> None:
    remove_tree(work / "home" / "proj" / ".git")


@pytest.mark.parametrize("args", [DONE, [*DONE, "--project"]], ids=["both", "project"])
def test_a_project_not_under_git_is_recorded_as_python_records_it(
    args, lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-nogit"), PROJECT_QUEUE, GLOBAL_QUEUE)
    [(code, _, err)] = compare(lone, machine, tmp_path, [Call(args)], without_git)
    assert (code, err) == (0, "")


# --- a store without its marker ---------------------------------------------------------------------------------


def read_only_store(work: Path) -> None:
    (work / "home" / "store" / "mem-store.yaml").unlink()


def test_a_global_folder_in_a_read_only_store_is_refused_as_python_refuses_it(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-ro"), PROJECT_QUEUE, GLOBAL_QUEUE)
    inside = {"MEM_MEMORIES": str(machine.root / "home" / "store" / "memories")}
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(DONE, env=inside)], read_only_store)
    assert (code, out) == (2, "") and "the memories folder is inside the store" in err


def test_a_project_outside_a_read_only_store_is_recorded_as_python_records_it(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-done-ro-project"), PROJECT_QUEUE, GLOBAL_QUEUE)
    calls = [Call([*DONE, "--project"])]
    [(code, out, _)] = compare(lone, machine, tmp_path, calls, read_only_store)
    assert code == 0 and "recorded" in out


# --- what stays with Python -------------------------------------------------------------------------------------


def data_dir_is_a_file(work: Path) -> None:
    (work / "home" / "data").write_text("x", encoding="utf-8", newline="\n")


def unwritable_data_dir(work: Path) -> None:
    folder = work / "home" / "data"
    folder.mkdir(parents=True, exist_ok=True)
    folder.chmod(0o500)


def marks_is_a_folder(work: Path) -> None:
    (work / "home" / "data" / "curated-items.json").mkdir(parents=True)


def linked_marks(work: Path) -> None:
    folder = work / "home" / "data"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "target.json").write_text("{}", encoding="utf-8", newline="\n")
    (folder / "curated-items.json").symlink_to(folder / "target.json")


BROKEN = {"broken": "---\nkind: lesson\nclaim: [unclosed\n---\nBody.\n"}

DEFERRED: dict[str, tuple[list[str], dict[str, Any]]] = {
    "data-dir-is-a-file": (DONE, {"setup": data_dir_is_a_file}),
    "unwritable-data-dir": (DONE, {"setup": unwritable_data_dir}),
    "marks-is-a-folder": (DONE, {"setup": marks_is_a_folder}),
    "linked-marks": (DONE, {"setup": linked_marks}),
}


@pytest.fixture(scope="module")
def machines(tmp_path_factory) -> dict[str, Machine]:
    return {
        "queue": build(tmp_path_factory.mktemp("curate-done-defer"), PROJECT_QUEUE, GLOBAL_QUEUE),
        "broken": build(tmp_path_factory.mktemp("curate-done-broken"), BROKEN, {}),
    }


# what a refusal names when the data folder or the marks cannot be written
REFUSED = {
    "data-dir-is-a-file": "home/data",
    "unwritable-data-dir": "curated-items.json",
    "marks-is-a-folder": "curated-items.json",
}


@pytest.mark.parametrize("case", [*DEFERRED, "unreadable-memory"])
def test_what_the_binary_leaves_to_python_is_left_before_any_write(  # ruff: ignore[complex-structure]
    case, lone, beside, machines, tmp_path
):
    if case == "unwritable-data-dir" and (sys.platform == "win32" or os.geteuid() == 0):
        pytest.skip("a folder cannot be made unwritable here (Windows, or root)")
    args, options = DEFERRED.get(case, (DONE, {}))
    machine = machines["broken" if case == "unreadable-memory" else "queue"]
    if case == "linked-marks":
        compare(lone, machine, tmp_path, [Call(args)], options.get("setup"))
        return
    if case == "unreadable-memory":
        work = reset(machine, tmp_path / "lone")
        [(code, out, err)] = execute(lone, machine, work, [Call(args)])
        assert code == 0 and "recorded " in out and "broken.md" in err, (code, out, err)
        return
    if case in REFUSED:
        refused_natively(lone, machine, tmp_path, [Call(args)], [REFUSED[case]], options["setup"])
        return
    setup = options.get("setup")
    calls = [Call(args, env=options.get("env", {}))]
    if (
        case != "unwritable-data-dir"
    ):  # Python names a random temporary file there: only the deferral is proven
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0
