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
    assert "mem-py" in err and code != 0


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


def registry_the_port_cannot_write_back(work: Path) -> None:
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
    "unregistered-target": (["move", "decision", "--to", "nowhere"], {}),
    "the-project-itself": (["move", "decision", "--to", "."], {}),
    "target-handle-taken": (["move", "taken", "--to", "parent"], {}),
    "child-handle-taken": (["move", "taken", "--to", "child"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env)


REFUSED_TARGETS = {
    "no-parent-memory-folder": ("parent", drop(".memory")),
    "no-child-memory-folder": ("child", drop("proj/child/.memory")),
    "symlinked-parent-folder": ("parent", symlinked),
    "registry-the-port-cannot-write-back": ("parent", registry_the_port_cannot_write_back),
}


@pytest.mark.parametrize("case", list(REFUSED_TARGETS))
def test_a_target_python_refuses_or_words_differently_goes_to_python(
    case, lone, beside, machine, tmp_path
):
    to, setup = REFUSED_TARGETS[case]
    defers((lone, beside, machine, tmp_path), ["move", "decision", "--to", to], setup=setup)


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


def test_a_linked_project_goes_to_python(lone, beside, machine, tmp_path):
    def setup(work: Path) -> None:
        registry()(work)
        slug = work / "home" / "store" / "projects" / "proj"
        slug.mkdir(parents=True)
        (slug / "mem-project.yaml").write_text(
            "link:\n  remotes: [x.org/proj]\n", encoding="utf-8", newline="\n"
        )
        data = work / "home" / "data" / "projects.json"
        data.write_text(
            json.dumps({"proj": {"path": str(work / "home" / "ws" / "proj"), "link": "proj"}}),
            encoding="utf-8",
            newline="\n",
        )

    defers((lone, beside, machine, tmp_path), ["move", "decision", "--to", "parent"], setup=setup)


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
