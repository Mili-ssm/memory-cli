"""Differential test of the commands that work in a project linked to the store (Task 12 of the Rust port plan).

One machine (a git project with a remote and committed files, a store whose `projects/linked/` folder holds the link of
that remote, a data folder) is built once; each case resets a copy, runs the commands through `mem-py`, resets again
and runs the Rust binary, and compares exit code, stdout, stderr and every file and folder (`projects.json` and the
linked folder's records included). The binary has no `mem-py` beside it, so a deferral fails. The project is linked
two ways: by its remote only (Python records the link in the registry while it resolves the folder: `FOUND`) and by
the registry's flag (`FLAGGED`). A link the port cannot resolve as Python does is handed over before any write.
"""

from __future__ import annotations

import json
import shutil
import subprocess
from typing import TYPE_CHECKING

import pytest
from parity.curate_world import PROJECT_QUEUE, record
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    LAUNCHER,
    TODAY,
    Call,
    Machine,
    compare,
    environment,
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

REMOTE = "github.com/acme/linked"
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "maintenance.auto=false"]
LESSON = ["remember", "--kind", "lesson", "--claim", "Retries need idempotency keys."]
ADD = [
    *("project-synthesis", "add", "plans", "The plan"),
    *("--paths", "src/a.py", "--body-file", "body.txt"),
]
SHOWN = "m:retries-need-idempotency-keys\tprojects/linked/retries-need-idempotency-keys.md\n"
CURATE_QUEUE = {
    name: PROJECT_QUEUE[name] for name in ("cache-a", "cache-b", "cache-c", "gone-1", "gone-2")
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    run = [*GIT, "-C", str(machine.project)]
    subprocess.run([*run, "remote", "add", "origin", f"https://{REMOTE}.git"], check=True)
    (machine.project / "src").mkdir()
    (machine.project / "src" / "a.py").write_text("print('a')\n", encoding="utf-8", newline="\n")
    (machine.project / "body.txt").write_text("The plan.\n", encoding="utf-8", newline="\n")
    subprocess.run([*run, "add", "-A"], check=True, capture_output=True)
    subprocess.run([*run, "commit", "-q", "-m", "files"], check=True, capture_output=True)
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    linked = machine.store / "projects" / "linked"
    linked.mkdir(parents=True)
    (linked / "mem-project.yaml").write_text(
        f"link:\n  remotes: [{REMOTE}]\n", encoding="utf-8", newline="\n"
    )
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("linked-project-cli"))


def folder_of(work: Path) -> Path:
    return work / "home" / "store" / "projects" / "linked"


def found(work: Path) -> None:
    """Linked by the remote only: the registry does not know the project yet."""


def flagged(work: Path) -> None:
    data = work / "home" / "data"
    data.mkdir(parents=True, exist_ok=True)
    entry = {
        "path": str((work / "home" / "proj").resolve()),
        "seen": "2026-12-01",
        "link": "linked",
    }
    (data / "projects.json").write_text(
        json.dumps({"proj": entry}, indent=2) + "\n", encoding="utf-8", newline="\n"
    )


def seeded(base: Callable[[Path], None], files: dict[str, str]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        base(work)
        for name, text in files.items():
            (folder_of(work) / f"{name}.md").write_text(text, encoding="utf-8", newline="\n")

    return setup


LINKS = pytest.mark.parametrize("link", [found, flagged], ids=["found", "flagged"])


def run_one(lone, machine, tmp_path, args, setup, **options):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- remember -------------------------------------------------------------------------------------------------------


@LINKS
def test_remember_writes_into_the_linked_folder_and_prints_a_store_path(
    link, lone, machine, tmp_path
):
    code, out, _ = run_one(lone, machine, tmp_path, LESSON, link)
    assert (code, out) == (0, SHOWN)
    assert (folder_of(tmp_path / "m") / "retries-need-idempotency-keys.md").is_file()
    assert not (tmp_path / "m" / "home" / "proj" / ".memory").exists()


def test_remember_finding_the_link_by_remote_records_it_in_the_registry(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, LESSON, found)
    registry = json.loads((tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8"))
    assert registry["proj"]["link"] == "linked"
    assert (
        registry["proj"]["seen"] == TODAY.isoformat()
    )  # Python's `date.today()` is the pinned day too


def test_a_second_remember_names_the_duplicate_in_the_linked_folder(lone, machine, tmp_path):
    calls = [Call(LESSON), Call(LESSON)]
    [(first, _, _), (second, _, err)] = compare(lone, machine, tmp_path, calls, found)
    assert (first, second) == (0, 3)
    assert "projects/linked" in err or "retries-need" in err


def test_remember_with_the_linked_folder_gone_is_one_stderr_line(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        flagged(work)
        shutil.rmtree(folder_of(work).parent)

    code, out, err = run_one(lone, machine, tmp_path, LESSON, setup)
    assert (code, out) == (1, "")
    assert err.startswith("mem: ") and len(err.splitlines()) == 1


def test_remember_into_a_linked_folder_that_holds_a_memory_of_the_claim_refuses(
    lone, machine, tmp_path
):
    held = record("Retries need idempotency keys.")
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        LESSON,
        seeded(found, {"retries-need-idempotency-keys": held}),
    )
    assert code == 3 and "retries-need-idempotency-keys" in err


def test_a_busy_write_lock_leaves_the_link_found_by_remote_recorded(lone, machine, tmp_path):
    """Python records the link while it resolves the folder, before it asks for the lock."""
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        env = environment(machine, work, {})
        hold = subprocess.Popen(
            [*lone, "__hold-write-lock"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            env=env,
        )
        assert hold.stdout is not None and hold.stdin is not None
        assert hold.stdout.readline().strip() == "held"
        try:
            [(code, out, err)] = execute(command, machine, work, [Call(LESSON)])
        finally:
            hold.stdin.write("\n")
            hold.stdin.flush()
            hold.wait(timeout=30)
        outcomes.append(((code, out, err), snapshot(work), work))
    (py_run, py_files, _), (rs_run, rs_files, work) = outcomes
    assert py_run[0] == 6
    assert rs_run == py_run
    assert rs_files == py_files
    registry = json.loads((work / "home" / "data" / "projects.json").read_text("utf-8"))
    assert registry["proj"]["link"] == "linked"


RELATIVE_STORE = {"MEM_STORE": "../store"}


@pytest.mark.parametrize(
    "args",
    [LESSON, ["curate", "--project"], ADD],
    ids=["remember", "curate", "synthesis-add"],
)
@LINKS
def test_a_store_named_by_a_relative_path_is_resolved_as_python_does(
    link, args, lone, machine, tmp_path
):
    """The link names a folder of the store, never a path: the only relative part is the store itself."""
    setup = seeded(link, CURATE_QUEUE) if args[0] == "curate" else link
    code, _, _ = run_one(lone, machine, tmp_path, args, setup, env=RELATIVE_STORE)
    assert code == 0


# --- curate ---------------------------------------------------------------------------------------------------------


@LINKS
@pytest.mark.parametrize("args", [["curate"], ["curate", "--project"], ["curate", "--done"]])
def test_curate_queues_the_memories_of_the_linked_folder(args, link, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, args, seeded(link, CURATE_QUEUE))
    assert code == 0
    assert out or args[-1] != "curate"


@LINKS
def test_curate_done_marks_a_linked_memory_as_decided(link, lone, machine, tmp_path):
    calls = [Call(["curate", "--done"]), Call(["curate"])]
    outcomes = compare(lone, machine, tmp_path, calls, seeded(link, CURATE_QUEUE))
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_curate_with_the_linked_folder_gone_is_one_stderr_line(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        flagged(work)
        shutil.rmtree(folder_of(work).parent)

    code, out, err = run_one(lone, machine, tmp_path, ["curate"], setup)
    assert (code, out) == (1, "")
    assert err.startswith("mem: ")


def test_curate_over_a_linked_folder_without_records_says_nothing(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["curate", "--project"], found)
    assert (code, out) == (0, "")


# --- project synthesis ----------------------------------------------------------------------------------------------


@LINKS
def test_a_project_synthesis_is_written_listed_and_confirmed_in_the_linked_folder(
    link, lone, machine, tmp_path
):
    calls = [
        Call(ADD),
        Call(["project-synthesis", "list"]),
        Call(["project-synthesis", "confirm", "p:plans#the-plan"]),
    ]
    outcomes = compare(lone, machine, tmp_path, calls, link)
    assert [code for code, _, _ in outcomes] == [0, 0, 0]
    assert (folder_of(tmp_path / "m") / "syntheses" / "plans.md").is_file()
    assert not (tmp_path / "m" / "home" / "proj" / ".memory").exists()


def test_listing_the_syntheses_with_the_link_found_by_remote_records_it(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["project-synthesis", "list"], found)
    registry = json.loads((tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8"))
    assert registry["proj"]["link"] == "linked"


# --- what the binary leaves to Python -------------------------------------------------------------------------------


def defers(rig, args, setup):
    """Python answers: the binary leaves the machine as it was and names the missing launcher.
    `rig` is (beside, lone, machine, tmp_path)."""
    beside, lone, machine, tmp_path = rig
    compare(beside, machine, tmp_path / "beside", [Call(args)], setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def two_names(work: Path) -> None:
    """The registry holds the path twice: Python raises, the port does not judge it."""
    data = work / "home" / "data"
    data.mkdir(parents=True, exist_ok=True)
    path = str((work / "home" / "proj").resolve())
    entries = {"a": {"path": path, "link": "linked"}, "b": {"path": path}}
    (data / "projects.json").write_text(json.dumps(entries), encoding="utf-8", newline="\n")


@pytest.mark.parametrize(
    "args",
    [LESSON, ["curate"], ["curate", "--done"], ADD, ["project-synthesis", "list"]],
    ids=["remember", "curate", "curate-done", "synthesis-add", "synthesis-list"],
)
def test_a_link_the_port_does_not_resolve_goes_to_python_before_any_write(
    args, lone, beside, machine, tmp_path
):
    defers((beside, lone, machine, tmp_path), args, two_names)
