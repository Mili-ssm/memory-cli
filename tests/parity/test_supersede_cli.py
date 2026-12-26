"""Differential test of the native `mem supersede` against the Python launcher (Task 12m of the Rust port plan).

One machine (a project in a git repository, a store with global memories, a data folder) is built once; each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit
code, stdout, stderr and every file under the machine (records in the canonical tagged form, `.curation-log`, the
usage log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK`). The native cases run a binary with
no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock
and hands the call over.
"""

from __future__ import annotations

import datetime
import json
import re
import sys
from typing import TYPE_CHECKING, Any

import pytest
from parity.refusals_w2a import refused_natively
from parity.usage_parity import handed_over
from parity.write_cli_world import (
    TODAY,
    Call,
    Machine,
    child_project,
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


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(
    claim: str, *, kind: str = "lesson", observed: int = 2, body: str = "Body.\n", **extra: Any
) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = [
        "---",
        f"kind: {kind}",
        f"claim: {claim}",
        f"created: {day(-20)}",
        f"observed: {observed}",
    ]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", body])


def entries(*items: str) -> str:
    return "".join(f"\n- {item}" for item in items)


RECORDS: dict[str, str] = {
    "old": record("Use the cache for builds", observed=3),
    "new": record("Cache the builds in CI", observed=4, body="New body.\n"),
    "bodiless": record("Builds are cached", observed=1, body=""),
    "logged": record("Pin the compiler", log=entries(f"{day(-5)} session s1 worked")),
    "forgotten": record("Forgotten idea", status="forgotten", forgotten=day(-9)),
    "already": record("Already replaced", status="superseded", superseded_by="new"),
    "negated": record("Retries do not help"),
    "negating": record("Retries help"),
    "moved": record("Moved", moved_to="'../x/m:moved'"),
    "session": record("From a session", origin="transcript", sources=entries("session s1")),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "unicode": record("Café ñandú — 日本語 ✓", body="Línea ✓\n"),
}
GLOBAL = {
    "g-old": record("Global cache rule", observed=2),
    "g-new": record("Global caching rule", observed=5, body="Global body.\n"),
}
IN_BOTH = {"old", "new"}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
        if name in IN_BOTH:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("supersede-cli"))


def seed_registry(content: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        if content is None:
            path.unlink(missing_ok=True)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        project = json.dumps(str(work / "home" / "proj"))[1:-1]
        path.write_text(content.replace("PROJECT", project), encoding="utf-8", newline="\n")

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


@pytest.mark.parametrize(
    "args",
    [["--", "old", "new"], ["old", "--", "new"], ["--glob", "--", "g-old", "g-new"]],
    ids=["dashes", "dashes-between", "dashes-after-abbreviated-flag"],
)
def test_the_dashes_before_the_handles_are_read_as_python_reads_them(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["supersede", *args])


SUPERSEDE_SCOPES = {
    "unknown-first": (["supersede", "no-such", "new"], "project"),
    "unknown-second": (["supersede", "old", "no-such"], "project"),
    "global-pair": (["supersede", "g-old", "g-new"], "project"),
    "mixed-scopes": (["supersede", "old", "g-new"], "project"),
    "mixed-scopes-reversed": (["supersede", "g-new", "old"], "project"),
    "global-flag-project-handle": (["supersede", "--global", "old", "bodiless"], "project"),
    "global-flag-global-pair": (["supersede", "--global", "g-old", "g-new"], "project"),
    "child-first": (["supersede", "child-old", "new"], "project"),
    "child-second": (["supersede", "old", "m:child-old"], "project"),
    "child-with-global-flag": (["supersede", "--global", "g-old", "child-old"], "project"),
    "mixed-scopes-outside": (["supersede", "old", "g-new"], "elsewhere"),
    "split-scopes": (["supersede", "bodiless", "g-new"], "project"),
    "split-scopes-reversed": (["supersede", "g-new", "bodiless"], "project"),
}


@pytest.mark.parametrize("case", list(SUPERSEDE_SCOPES))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_the_scope_does_not_hold_is_answered_as_python_answers(
    case, env, lone, machine, tmp_path
):
    args, where = SUPERSEDE_SCOPES[case]
    run_one(
        lone,
        machine,
        tmp_path,
        args,
        setup=child_project({"child-old": RECORDS["old"]}),
        where=where,
        env=env,
    )


def test_a_handle_only_a_child_project_holds_is_refused_naming_the_child(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["supersede", "old", "child-old"],
        setup=child_project({"child-old": RECORDS["old"]}),
    )
    assert code == 2 and "belongs to the child project child (child)" in err


PAIRS = [
    ("old", "new"),
    ("new", "old"),
    ("old", "bodiless"),
    ("logged", "old"),
    ("forgotten", "old"),
    ("already", "old"),
    ("old", "forgotten"),
    ("negated", "negating"),
    ("session", "old"),
    ("old", "session"),
    ("crlf", "unicode"),
    ("unicode", "crlf"),
    ("datetime-record", "old"),
    ("old", "datetime-record"),
]


@pytest.mark.parametrize(("old", "new"), PAIRS)
def test_one_memory_is_superseded_as_python_does(old, new, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["supersede", old, new])
    assert (code, out) == (0, f"m:{old}\tsuperseded by m:{new}\n")


def test_the_prefix_of_a_handle_is_optional(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["supersede", "m:old", "new"])
    assert code == 0


@pytest.mark.parametrize("args", [["g-old", "g-new"], ["old", "new"]])
def test_global_memories_are_superseded_with_the_global_flag(args, lone, machine, tmp_path):
    calls = [
        Call(["supersede", "--global", *args], where=where) for where in ("project", "elsewhere")
    ]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


@pytest.mark.parametrize("args", [["old", "new"], ["g-old", "g-new"]], ids=["project", "global"])
def test_an_abbreviated_global_flag_is_read_as_python_reads_it(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["supersede", *args, "--glob"])


def test_a_moved_memory_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["supersede", "moved", "old"]), Call(["supersede", "old", "moved"])],
    )
    assert [(code, out) for code, out, _ in outcomes] == [(2, ""), (2, "")]
    assert outcomes[0][2].startswith("mem: m:moved moved to ")


def test_superseding_in_a_row_writes_each_time(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["supersede", "old", "new"]),
            Call(["supersede", "old", "bodiless"]),
            Call(["supersede", "new", "old"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 0]


def test_the_usage_line_and_the_log_are_written(lone, machine, tmp_path):
    compare(lone, machine, tmp_path, [Call(["supersede", "old", "new"], env={"MEM_USAGE_LOG": ""})])
    work = tmp_path / "m" / "home"
    usage = (work / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("supersede", "project")]
    log = (work / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert log.count('"action": "supersede"') == 1


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "today": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
    "nested-values": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": [1, [2, {"a": null}], []], "e": {}}}',
    "negative-zero": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "i": -0, "f": -0.0}}',
    "non-finite": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "a": NaN, "b": 1e999, "c": -Infinity}}',
    "big-integer": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901, "m": 18446744073709551616}}',
    "repeated-key": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "k": 1, "z": 2, "k": 3}}',
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        ["supersede", "old", "new"],
        setup=seed_registry(REGISTRIES[registry]),
    )


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher.
    `rig` is (lone, beside, machine, tmp_path)."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert handed_over(args, code, err)


DEFERRED = {
    "no-handles": (["supersede"], {}),
    "one-handle": (["supersede", "old"], {}),
    "three-handles": (["supersede", "old", "new", "bodiless"], {}),
    "same-handle": (["supersede", "old", "old"], {}),
    "same-handle-prefixed": (["supersede", "old", "m:old"], {}),
    "equals-form": (["supersede", "old", "new", "--global=1"], {}),
    "unknown-option": (["supersede", "old", "new", "--force"], {}),
    "help": (["supersede", "--help"], {}),
    "abbreviated-command": (["supersed", "old", "new"], {}),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    if case.startswith("same-handle"):
        calls = [Call(args, env=env)]
        refused_natively(lone, machine, tmp_path, calls, ["is named twice", "two different"])
        return
    defers((lone, beside, machine, tmp_path), args, env=env)


def test_a_pair_is_superseded_outside_any_repository_as_python_does(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["supersede", "old", "new"], where="elsewhere")


def test_a_registry_with_an_integer_past_128_bits_is_written_back_as_python_writes_it(
    lone, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    run_one(lone, machine, tmp_path, ["supersede", "old", "new"], setup=seed_registry(registry))


def link_project_folder(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    real = work / "home" / "proj-real-memory"
    folder.rename(real)
    folder.symlink_to(real, target_is_directory=True)


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks need privileges on Windows")
def test_a_symlinked_project_folder_holds_no_memory_for_a_pair_in_global(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["supersede", "old", "new"], setup=link_project_folder)


LONG = (
    "x" * 244
)  # the file name fits a folder, the temporary file `replace_file` makes beside it does not
TEMPORARY = re.compile(
    r"\.[A-Za-z0-9_]{6,8}\.tmp"
)  # the random part of that temporary file's name (6 characters in Rust, 8 in Python)


def long_named(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    (folder / "old.md").rename(folder / f"{LONG}.md")


@pytest.mark.skipif(
    sys.platform == "win32", reason="a 250-character file name passes MAX_PATH only with long paths"
)
def test_a_failed_write_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["supersede", LONG, "new"])],
        long_named,
        mask=TEMPORARY,
    )
    assert (code, out) == (2, "")
    assert re.match(r"mem: \[Errno \d+\] File name too long: ", err), (
        err
    )  # 36 on Linux, 63 on macOS
