"""Differential test of the native `mem move` against the Python launcher (Task 12i of the Rust port plan).

One machine (a workspace `ws` that holds a memory folder, the git project `ws/proj` and a registered child project
`ws/proj/child`) is built once; each case resets a copy of it, runs the command through `mem-py`, resets it again
and runs the Rust binary. Compared: exit code, stdout, stderr and every file under the machine (records in the
canonical tagged form, `.curation-log`, the usage log and `projects.json` byte for byte, `t` pinned by
`MEM_TEST_CLOCK`), so the copy at the target and the mark on the source are both checked. The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing,
takes no lock and hands the call over.
"""

from __future__ import annotations

import datetime
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    LAUNCHER,
    TODAY,
    Call,
    Machine,
    compare,
    execute,
    pinned_env,
    reset,
    snapshot,
)

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

HERE = "ws/proj"


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


RECORDS: dict[str, str] = {
    "live-lesson": record("A live lesson"),
    "live-finding": record(
        "A finding", kind="finding", valid_until=day(10), sources="\n- https://example.org/a"
    ),
    "decision": record("A decision", kind="decision"),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "bom": "﻿" + record("A BOM record"),
    "unicode": record("Café ñandú — 日本語 ✓"),
    "extra-keys": record("Keys the engine does not know", color="blue", short="'A short form'"),
    "no-newline-body": record("No final line break").replace("Body line.\n", "Body line."),
    "empty-body": record("A lesson with no body").replace("Body line.\n", ""),
    "taken": record("The child already has this handle"),
    "interrupted": record("A copy an interrupted move left"),
    "superseded": record("Superseded", status="superseded", superseded_by="'m:live-lesson'"),
    "moved": record(
        "Moved", status="superseded", superseded_by="'m:moved'", moved_to="'../x/m:moved'"
    ),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
}
NATIVE_HANDLES = [
    "live-lesson",
    "live-finding",
    "datetime-record",
    "decision",
    "crlf",
    "bom",
    "unicode",
    "extra-keys",
    "no-newline-body",
    "empty-body",
]


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    home = root / "home"
    project = home / "ws" / "proj"
    for folder in (home / "ws" / ".memory", project / ".memory", project / "child" / ".memory"):
        folder.mkdir(parents=True)
    (home / "elsewhere").mkdir()
    git = [
        *("git", "-c", "user.name=t", "-c", "user.email=t@t"),
        *("-c", "maintenance.auto=false", "-c", "gc.auto=0", "-C", str(project)),
    ]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "commit", "-q", "--allow-empty", "-m", "x"], check=True, capture_output=True
    )
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (project / ".memory" / f"{name}.md").write_bytes(text.encode("utf-8"))
    (project / "child" / ".memory" / "taken.md").write_bytes(RECORDS["taken"].encode("utf-8"))
    (home / "ws" / ".memory" / "taken.md").write_bytes(RECORDS["taken"].encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("move-cli"))


def registry(content: str | None = None) -> Callable[[Path], None]:
    """The project registry of the work copy: the child, or `content` with PROJECT and CHILD replaced."""

    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        project = work / "home" / "ws" / "proj"
        text = content or (
            '{\n  "child": {\n    "path": "CHILD",\n    "seen": "2026-12-01"\n  }\n}\n'
        )
        text = text.replace("PROJECT", json.dumps(str(project))[1:-1])
        text = text.replace("CHILD", json.dumps(str(project / "child"))[1:-1])
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", registry())
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(args, where=HERE, **options)], setup
    )
    return code, out, err


@pytest.mark.parametrize("handle", ["no-such-memory", "m:no-such-memory"])
def test_a_handle_the_project_does_not_hold_is_refused_as_python_refuses_it(
    handle, lone, machine, tmp_path
):
    code, _, err = run_one(lone, machine, tmp_path, ["move", handle, "--to", "parent"])
    assert (code, err) == (
        2,
        f"mem: no memory named m:{handle.removeprefix('m:')} in this project\n",
    )


def test_a_handle_only_the_global_scope_holds_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    in_project = registry()

    def setup(work: Path) -> None:
        in_project(work)
        store = work / "home" / "store"
        (store / "memories").mkdir(parents=True, exist_ok=True)
        if not (store / "mem-store.yaml").exists():
            (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
        (store / "memories" / "g-only.md").write_text(
            record("A rule only the global scope holds"), encoding="utf-8", newline="\n"
        )

    code, _, err = run_one(
        lone, machine, tmp_path, ["move", "m:g-only", "--to", "parent"], setup=setup
    )
    assert (code, err) == (2, "mem: no memory named m:g-only in this project\n")


@pytest.mark.parametrize("handle", NATIVE_HANDLES)
def test_a_memory_moves_to_the_parent_as_python_does(handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["move", f"m:{handle}", "--to", "parent"])
    assert (code, out) == (0, f"m:{handle}\tmoved to ..\n")


@pytest.mark.parametrize("to", ["child", "./child", "WORK/home/ws/proj/child"])
def test_a_memory_moves_to_a_registered_child_by_name_or_path(to, lone, machine, tmp_path):
    work = tmp_path / "m"
    target = to.replace("WORK", str(work))
    code, out, _ = run_one(lone, machine, tmp_path, ["move", "live-lesson", "--to", target])
    assert (code, out) == (0, "m:live-lesson\tmoved to child\n")


@pytest.mark.parametrize(
    "args", [["--to=parent"], ["--t", "parent"]], ids=["equals-form", "abbreviation"]
)
def test_an_abbreviated_option_or_an_equals_form_moves_natively(args, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["move", "decision", *args])
    assert (code, out) == (0, "m:decision\tmoved to ..\n")


def test_a_repeated_target_keeps_the_last_one_as_python_does(lone, machine, tmp_path):
    args = ["move", "decision", "--to", "parent", "--to", "child"]
    code, out, _ = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (0, "m:decision\tmoved to child\n")


def test_the_handle_prefix_and_the_order_of_the_words_are_free(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["move", "--to", "parent", "decision"])
    assert code == 0


def test_moves_in_a_row_and_a_move_from_a_subfolder(lone, machine, tmp_path):
    calls = [
        Call(["move", "decision", "--to", "parent"], where=HERE),
        Call(["move", "live-lesson", "--to", "child"], where=f"{HERE}/child"),
        Call(["move", "unicode", "--to", "child"], where=HERE),
    ]
    outcomes = compare(lone, machine, tmp_path, calls, registry())
    assert [code for code, _, _ in outcomes] == [0, 0, 0]


def test_the_usage_line_the_log_and_the_marks_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["move", "live-lesson", "--to", "parent"], where=HERE, env={"MEM_USAGE_LOG": ""})],
        registry(),
    )
    work = tmp_path / "m" / "home"
    usage = (work / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("move", "project")]
    log = (work / "ws" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert '"action": "move"' in log
    copy = (work / "ws" / ".memory" / "live-lesson.md").read_text("utf-8")
    assert "moved_from: proj/m:live-lesson" in copy
    source = (work / "ws" / "proj" / ".memory" / "live-lesson.md").read_text("utf-8")
    assert "moved_to: ../m:live-lesson" in source and "status: superseded" in source


@pytest.mark.parametrize(
    "content",
    [
        None,
        '{"child": {"path": "CHILD", "seen": "2026-12-06"}, "proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
        '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
        '{"child": {"path": "CHILD", "seen": "2026-12-06", "n": [1, [2, {"a": null}], []], "e": {}}}',
        '{"child": {"path": "CHILD", "seen": "2026-12-06", "i": -0, "f": -0.0}}',
        '{"child": {"path": "CHILD", "seen": "2026-12-06", "a": NaN, "b": 1e999, "c": -Infinity}}',
        '{"child": {"path": "CHILD", "seen": "2026-12-06", "n": 123456789012345678901}}',
    ],
    ids=[
        "child-only",
        "compact-with-project",
        "child-missing",
        "nested-values",
        "negative-zero",
        "non-finite",
        "big-integer",
    ],
)
def test_the_project_registry_is_refreshed_byte_for_byte(content, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["move", "decision", "--to", "parent"], setup=registry(content)
    )
    assert code == 0


def test_the_mode_of_the_copy_is_the_one_python_gives(lone, machine, tmp_path):
    modes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "mode")
        registry()(work)
        execute(command, machine, work, [Call(["move", "decision", "--to", "parent"], where=HERE)])
        copy = work / "home" / "ws" / ".memory" / "decision.md"
        modes.append((copy.stat().st_mode, copy.stat().st_nlink))
    assert modes[0] == modes[1]


@pytest.mark.parametrize("handle", ["superseded", "moved"])
def test_a_dead_memory_is_refused_in_the_words_of_python(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["move", handle, "--to", "parent"])
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: m:{handle} ")


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher.
    `rig` is (lone, beside, machine, tmp_path)."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", registry())
    where = options.pop("where", HERE)
    calls = [Call(args, where=where, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


def drop(*names: str) -> Callable[[Path], None]:
    """A setup that removes folders under the workspace, after the registry is written."""

    def setup(work: Path) -> None:
        registry()(work)
        for name in names:
            shutil.rmtree(work / "home" / "ws" / name)

    return setup


def symlinked(work: Path) -> None:
    registry()(work)
    parent = work / "home" / "ws" / ".memory"
    shutil.rmtree(parent)
    (work / "home" / "ws" / "real").mkdir()
    parent.symlink_to(work / "home" / "ws" / "real", target_is_directory=True)


def registry_with_an_integer_past_128_bits(work: Path) -> None:
    registry(
        '{"child": {"path": "CHILD", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    )(work)


DEFERRED = {
    "no-handle": (["move", "--to", "parent"], {}),
    "no-target": (["move", "decision"], {}),
    "two-handles": (["move", "decision", "unicode", "--to", "parent"], {}),
    "missing-value": (["move", "decision", "--to"], {}),
    "dash-value": (["move", "decision", "--to", "-x"], {}),
    "dashes": (["move", "--", "decision", "--to", "parent"], {}),
    "help": (["move", "--help"], {}),
    "unknown-option": (["move", "decision", "--to", "parent", "--global"], {}),
    "abbreviated-command": (["mov", "decision", "--to", "parent"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env)


def symlinked_name(work: Path) -> None:
    registry()(work)
    target = work / "home" / "ws" / ".memory" / "live-lesson.md"
    target.symlink_to(work / "home" / "elsewhere", target_is_directory=True)


def real_child_memory_replaced_by_link(work: Path) -> None:
    registry()(work)
    child = work / "home" / "ws" / "proj" / "child"
    shutil.rmtree(child / ".memory")
    (child / "real").mkdir()
    (child / ".memory").symlink_to(child / "real", target_is_directory=True)


def copy_at_parent(text: str) -> Callable[[Path], None]:
    """A setup that puts the record `text` as `decision` in the parent's memory folder."""

    def setup(work: Path) -> None:
        registry()(work)
        copy = work / "home" / "ws" / ".memory" / "decision.md"
        copy.write_text(text, encoding="utf-8", newline="\n")

    return setup


def linked_project(work: Path) -> None:
    registry()(work)
    slug = work / "home" / "store" / "projects" / "proj"
    slug.mkdir(parents=True)
    (slug / "decision.md").write_text(RECORDS["decision"], encoding="utf-8", newline="\n")
    (slug / "mem-project.yaml").write_text(
        "link:\n  remotes: [x.org/proj]\n", encoding="utf-8", newline="\n"
    )
    data = work / "home" / "data" / "projects.json"
    data.write_text(
        json.dumps({"proj": {"path": str(work / "home" / "ws" / "proj"), "link": "proj"}}),
        encoding="utf-8",
        newline="\n",
    )
    subprocess.run(
        [
            "git",
            "-C",
            str(work / "home" / "ws" / "proj"),
            "remote",
            "add",
            "origin",
            "https://x.org/proj",
        ],
        check=True,
        capture_output=True,
    )


REFUSALS = {
    "unregistered-target": (["decision", "--to", "nowhere"], registry()),
    "path-outside": (["decision", "--to", "../elsewhere"], registry()),
    "path-back-to-the-child": (["decision", "--to", "child/.."], registry()),
    "the-project-itself": (["decision", "--to", "."], registry()),
    "no-parent-memory-folder": (["decision", "--to", "parent"], drop(".memory")),
    "no-child-memory-folder": (["decision", "--to", "child"], drop("proj/child/.memory")),
    "symlinked-parent-folder": (["decision", "--to", "parent"], symlinked),
    "symlinked-child-folder": (["decision", "--to", "child"], real_child_memory_replaced_by_link),
    "target-handle-taken": (["taken", "--to", "parent"], registry()),
    "child-handle-taken": (["taken", "--to", "child"], registry()),
    "symlink-as-the-target-name": (["live-lesson", "--to", "parent"], symlinked_name),
    "the-original-of-this-move": (
        ["decision", "--to", "parent"],
        copy_at_parent(record("Original", moved_to="'proj/m:decision'")),
    ),
    "another-copy": (
        ["decision", "--to", "parent"],
        copy_at_parent(record("Elsewhere", moved_from="'other/m:decision'")),
    ),
    "linked-project-to-a-local-folder": (["decision", "--to", "parent"], linked_project),
}


def linked_child(work: Path) -> None:
    """The registered child is a linked project: its memories sit in the store, and it is a repository with that remote."""
    child = work / "home" / "ws" / "proj" / "child"
    slug = work / "home" / "store" / "projects" / "child"
    slug.mkdir(parents=True)
    (slug / "mem-project.yaml").write_text(
        "link:\n  remotes: [x.org/child]\n", encoding="utf-8", newline="\n"
    )
    shutil.rmtree(child / ".memory")
    git = ["git", "-C", str(child)]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "remote", "add", "origin", "https://x.org/child"], check=True, capture_output=True
    )
    registry(
        '{"child": {"path": "CHILD", "seen": "2026-12-01", "link": "child"}}',
    )(work)


def test_a_local_project_moves_into_a_linked_child(lone, machine, tmp_path):
    code, out, _ = run_one(
        lone, machine, tmp_path, ["move", "decision", "--to", "child"], setup=linked_child
    )
    assert (code, out) == (0, "m:decision\tmoved to child\n")


NOT_A_TARGET = "is not the parent or a registered child project of this project"
WORDS = {
    "unregistered-target": NOT_A_TARGET,
    "path-outside": NOT_A_TARGET,
    "path-back-to-the-child": NOT_A_TARGET,
    "the-project-itself": NOT_A_TARGET,
    "no-parent-memory-folder": "no parent project with a memory folder",
    "no-child-memory-folder": NOT_A_TARGET,
    "symlinked-parent-folder": "no parent project with a memory folder",
    "symlinked-child-folder": "cannot move to child: its memory folder or a folder above it is a symlink",
    "target-handle-taken": "already exists in ..: not overwritten",
    "child-handle-taken": "already exists in child: not overwritten",
    "symlink-as-the-target-name": "already exists in ..: not overwritten",
    "the-original-of-this-move": "is the original of this move: bring it back with mem restore",
    "another-copy": "already exists in ..: not overwritten",
    "linked-project-to-a-local-folder": "linked in the store and the target's are local",
}


@pytest.mark.parametrize("case", list(REFUSALS))
def test_a_refusal_of_a_target_is_worded_as_python_words_it(case, lone, machine, tmp_path):
    args, setup = REFUSALS[case]
    code, out, err = run_one(lone, machine, tmp_path, ["move", *args], setup=setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: ") and str(tmp_path) not in err
    assert WORDS[case] in err


def test_a_registry_with_an_integer_past_128_bits_is_written_back_as_python_writes_it(
    lone, machine, tmp_path
):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["move", "decision", "--to", "parent"], where=HERE)],
        registry_with_an_integer_past_128_bits,
    )


# --- the undo of a move (`mem restore` of a record that carries `moved_to` or `moved_from`) -------------------------

LIVE_SOURCE = {
    "status": "superseded",
    "superseded_by": "'m:decision'",
    "moved_to": "'../m:decision'",
}
LIVE_COPY = {"moved_from": "'proj/m:decision'"}
UNDONE_COPY = {
    "status": "forgotten",
    "superseded_by": "'m:decision'",
    "moved_to": "'proj/m:decision'",
    "moved_from": "'proj/m:decision'",
}


WITH_PROJECT = (
    '{"child": {"path": "CHILD", "seen": "2026-12-01"}, '
    '"proj": {"path": "PROJECT", "seen": "2026-12-01"}}'
)


def moved_pair(source: dict[str, str], copy: dict[str, str] | None, *, at: str = "ws"):
    """A setup that leaves `decision` as a move left it: the source in the project, the copy under `at`; the
    project is registered, so a copy in the parent can name it as its other side."""

    def setup(work: Path) -> None:
        registry(WITH_PROJECT)(work)
        home = work / "home"
        text = {"moved_on": day(-1), **source}
        (home / HERE / ".memory" / "decision.md").write_text(
            record("A decision", kind="decision", **text), encoding="utf-8", newline="\n"
        )
        if copy is not None:
            (home / at / ".memory" / "decision.md").write_text(
                record("A decision", kind="decision", **{"moved_on": day(-1), **copy}),
                encoding="utf-8",
                newline="\n",
            )

    return setup


def link_to_ws(setup: Callable[[Path], None]) -> Callable[[Path], None]:
    """`setup`, then a link `home/link` to the parent project."""

    def linked_setup(work: Path) -> None:
        setup(work)
        (work / "home" / "link").symlink_to(work / "home" / "ws", target_is_directory=True)

    return linked_setup


def copy_forgotten_in_child(work: Path) -> None:
    moved_pair(
        {**LIVE_SOURCE, "moved_to": "'child/m:decision'"},
        {"moved_from": "'../m:decision'"},
        at="ws/proj/child",
    )(work)


UNDOS = {
    "from-the-source": (moved_pair(LIVE_SOURCE, LIVE_COPY), "source", 0, "move undone"),
    "from-the-copy": (moved_pair(LIVE_SOURCE, LIVE_COPY), "copy", 0, "move undone"),
    "into-a-child": (copy_forgotten_in_child, "source", 0, "move undone"),
    "an-interrupted-undo": (moved_pair(LIVE_SOURCE, UNDONE_COPY), "source", 0, "move undone"),
    "already-undone-from-the-copy": (
        moved_pair({"status": "active"}, UNDONE_COPY),
        "copy",
        2,
        "was already restored",
    ),
    "an-unreachable-other-side": (moved_pair(LIVE_SOURCE, None), "source", 2, "is unreachable"),
    "not-a-parent": (
        moved_pair({**LIVE_SOURCE, "moved_to": "'../elsewhere/m:decision'"}, LIVE_COPY),
        "source",
        2,
        "is not the parent or a registered child project: nothing changed",
    ),
    "does-not-belong": (
        moved_pair(LIVE_SOURCE, {"moved_from": "'other/m:decision'"}),
        "source",
        2,
        "does not belong to this move",
    ),
    "the-copy-was-reworded": (
        moved_pair(
            LIVE_SOURCE, {**LIVE_COPY, "status": "superseded", "superseded_by": "'m:other'"}
        ),
        "source",
        2,
        "now lives at ../m:other",
    ),
    "the-copy-moved-on": (
        moved_pair(LIVE_SOURCE, {**LIVE_COPY, "moved_to": "'../elsewhere/m:decision'"}),
        "source",
        2,
        "undo that later change first",
    ),
    "a-symlinked-segment": (
        link_to_ws(moved_pair({**LIVE_SOURCE, "moved_to": "'../../link/m:decision'"}, LIVE_COPY)),
        "source",
        2,
        "goes through a symlink: nothing changed",
    ),
}


@pytest.mark.parametrize("case", list(UNDOS))
def test_the_undo_of_a_move_is_answered_as_python_answers_it(case, lone, beside, machine, tmp_path):
    setup, side, wanted, words = UNDOS[case]
    project = {"MEM_PROJECT": str(machine.root / "home" / "ws")}
    call = (
        Call(["restore", "decision"], where=HERE)
        if side == "source"
        else Call(["restore", "decision"], where="ws", env=project)
    )
    if os.name == "nt":
        # a stored reference carries `m:`, which the binary cannot tell from a drive: the undo is Python's
        defers(
            (lone, beside, machine, tmp_path),
            call.args,
            setup=setup,
            where=call.where,
            env=call.env,
        )
        return
    [(code, out, err)] = compare(lone, machine, tmp_path, [call], setup)
    assert code == wanted and words in out + err


@pytest.mark.skipif(
    os.name == "nt" or (hasattr(os, "geteuid") and os.geteuid() == 0),
    reason="needs a log file that refuses writes",
)
def test_a_write_that_fails_mid_undo_is_worded_with_paths_shown_from_the_project(
    lone, machine, tmp_path
):
    """The log of the copy is read-only: the OS message names its path, shown from the project."""
    pair = moved_pair(LIVE_SOURCE, LIVE_COPY)

    def read_only_log(work: Path) -> None:
        pair(work)
        log = work / "home" / "ws" / ".memory" / ".curation-log"
        log.write_bytes(b"")
        log.chmod(0o444)

    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["restore", "decision"], where=HERE)], read_only_log
    )
    assert (code, out) == (2, "")
    assert err.startswith("mem: ") and "../.memory/.curation-log" in err and "/home/" not in err


@pytest.mark.skipif(os.name == "nt", reason="the undo of a move is Python's on Windows")
def test_an_undo_and_a_second_restore_leave_the_files_python_leaves(lone, machine, tmp_path):
    calls = [
        Call(["move", "decision", "--to", "parent"], where=HERE),
        Call(["restore", "decision"], where=HERE),
        Call(["restore", "decision"], where=HERE),
        Call(
            ["restore", "decision"],
            where="ws",
            env={"MEM_PROJECT": str(machine.root / "home" / "ws")},
        ),
    ]
    codes = [code for code, _, _ in compare(lone, machine, tmp_path, calls, registry(WITH_PROJECT))]
    assert codes == [0, 0, 2, 2]


def test_a_handle_held_nowhere_outside_any_repository_is_refused_natively(lone, machine, tmp_path):
    calls = [Call(["move", "decision", "--to", "parent"], where="elsewhere")]
    compare(lone, machine, tmp_path / "lone", calls, registry())


def test_a_copy_an_interrupted_move_left_goes_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        registry()(work)
        copy = work / "home" / "ws" / ".memory" / "interrupted.md"
        copy.write_text(
            RECORDS["interrupted"].replace("---\n", "---\nmoved_from: proj/m:interrupted\n", 1),
            encoding="utf-8",
            newline="\n",
        )

    defers(
        (lone, beside, machine, tmp_path), ["move", "interrupted", "--to", "parent"], setup=setup
    )


def test_the_write_lock_held_by_python_makes_the_binary_wait_and_answer_busy(
    lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    registry()(work)
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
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
        done = subprocess.run(
            [*lone, "move", "decision", "--to", "parent"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "ws" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 6
    assert done.stderr.startswith("mem: another mem command is writing memories")


# --- Windows paths (#179): `ntpath.relpath` ignores case and raises across drives ----------------------------------

WINDOWS_ONLY = pytest.mark.skipif(os.name != "nt", reason="`ntpath.relpath` rules are Windows-only")


def swap_case(path: Path, keep: Path) -> str:
    """`path` with the part below `keep` (the work copy's home, whose spelling the machine uses) in upper case."""
    return str(keep / str(path.relative_to(keep)).upper())


def registry_at(child: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        text = json.dumps({"child": {"path": child, "seen": "2026-12-01"}}, indent=2) + "\n"
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


@WINDOWS_ONLY
def test_a_project_path_that_differs_only_in_case_goes_to_python(lone, beside, machine, tmp_path):
    """The registered child is spelled in upper case below the home: Python's `relpath` calls it the same folder."""

    def setup(work: Path) -> None:
        home = work / "home"
        registry_at(swap_case(home / "ws" / "proj" / "child", home))(work)

    defers((lone, beside, machine, tmp_path), ["move", "decision", "--to", "child"], setup=setup)


@pytest.fixture
def other_drive(tmp_path_factory):
    """A project folder (with `.memory`) on a drive other than the temporary folder's, as a Windows runner may have."""
    own = os.path.splitdrive(str(tmp_path_factory.getbasetemp()))[0].upper()
    for letter in "DEFGHIJ":
        root = f"{letter}:\\"
        if f"{letter}:" == own or not os.path.isdir(root):
            continue
        try:
            folder = Path(tempfile.mkdtemp(prefix="mem-12gp-", dir=root))
        except OSError:
            continue
        (folder / ".memory").mkdir()
        yield folder
        shutil.rmtree(folder, ignore_errors=True)
        return
    pytest.skip("this runner has no second writable drive")


@WINDOWS_ONLY
def test_a_project_on_another_drive_goes_to_python(lone, beside, machine, tmp_path, other_drive):
    defers(
        (lone, beside, machine, tmp_path),
        ["move", "decision", "--to", str(other_drive)],
        setup=registry_at(str(other_drive)),
    )
