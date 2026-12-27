"""Differential test of the native `mem distinct` against the Python launcher (Task 14 P5a of the Rust port plan).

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
from parity.write_cli_answers import answered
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


def record(claim: str, **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", "kind: lesson", f"claim: {claim}", f"created: {day(-20)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body.\n"])


def entries(*items: str) -> str:
    return "".join(f"\n- {item}" for item in items)


RECORDS: dict[str, str] = {
    "alpha": record("Use the cache for builds"),
    "beta": record("Cache the builds in CI"),
    "gamma": record("Pin the compiler"),
    "listed": record("Listed apart", distinct_from=entries("zeta", "beta", "alpha")),
    "listed-twice": record("Listed already", distinct_from=entries("alpha", "alpha")),
    "scalar-list": record("A scalar value", distinct_from="'beta'"),
    "numbers": record("Numbers in the list", distinct_from=entries("7", "'08'", "true", "null")),
    "log": record("Has a log", log=entries(f"{day(-5)} session s1 worked")),
    "forgotten": record("Forgotten idea", status="forgotten", forgotten=day(-9)),
    "moved": record("Moved", moved_to="'../x/m:moved'"),
    "session": record("From a session", origin="transcript", sources=entries("session s1")),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "unicode": record("Café ñandú — 日本語 ✓"),
}
GLOBAL = {
    "g-one": record("Global cache rule"),
    "g-two": record("Global caching rule", distinct_from=entries("g-three")),
    "g-three": record("Global third rule"),
    "alpha": RECORDS["alpha"],
    "beta": RECORDS["beta"],
}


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
        if name in GLOBAL:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("distinct-cli"))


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
    [
        ["--", "m:alpha", "m:beta"],
        ["m:alpha", "--", "m:beta"],
        ["--glob", "--", "m:alpha", "m:beta"],
    ],
    ids=["dashes", "dashes-between", "dashes-after-abbreviated-flag"],
)
def test_the_dashes_before_the_handles_are_read_as_python_reads_them(args, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["distinct", *args])


DISTINCT_SCOPES = {
    "unknown-first": (["distinct", "m:no-such", "m:beta"], "project"),
    "unknown-second": (["distinct", "m:alpha", "m:no-such"], "project"),
    "global-pair": (["distinct", "m:g-one", "m:g-two"], "project"),
    "mixed-scopes": (["distinct", "m:alpha", "m:g-two"], "project"),
    "mixed-scopes-reversed": (["distinct", "m:g-two", "m:alpha"], "project"),
    "global-flag-project-handle": (["distinct", "--global", "m:alpha", "m:gamma"], "project"),
    "global-flag-global-pair": (["distinct", "--global", "m:g-one", "m:g-two"], "project"),
    "child-first": (["distinct", "m:child-one", "m:beta"], "project"),
    "child-second": (["distinct", "m:alpha", "child-one"], "project"),
    "child-with-global-flag": (["distinct", "--global", "m:g-one", "m:child-one"], "project"),
    "mixed-scopes-outside": (["distinct", "m:alpha", "m:g-two"], "elsewhere"),
}


@pytest.mark.parametrize("case", list(DISTINCT_SCOPES))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_the_scope_does_not_hold_is_answered_as_python_answers(
    case, env, lone, machine, tmp_path
):
    args, where = DISTINCT_SCOPES[case]
    run_one(
        lone,
        machine,
        tmp_path,
        args,
        setup=child_project({"child-one": RECORDS["alpha"]}),
        where=where,
        env=env,
    )


def test_a_handle_only_a_child_project_holds_is_refused_naming_the_child(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["distinct", "m:alpha", "m:child-one"],
        setup=child_project({"child-one": RECORDS["alpha"]}),
    )
    assert code == 2 and "belongs to the child project child (child)" in err


PAIRS = [
    ("m:alpha", "m:beta"),
    ("m:beta", "m:alpha"),
    ("m:alpha", "beta"),
    ("alpha", "m:beta"),
    ("m:alpha", "m:listed"),
    ("m:listed", "m:alpha"),
    ("m:listed", "m:listed-twice"),
    ("m:scalar-list", "m:beta"),
    ("m:numbers", "m:alpha"),
    ("m:log", "m:gamma"),
    ("m:forgotten", "m:alpha"),
    ("m:crlf", "m:unicode"),
    ("m:unicode", "m:crlf"),
    ("m:datetime-record", "m:alpha"),
    ("m:alpha", "m:datetime-record"),
]


@pytest.mark.parametrize(("first", "second"), PAIRS)
def test_two_memories_are_kept_apart_as_python_does(first, second, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["distinct", first, second])
    assert code == 0
    assert out == f"m:{first.removeprefix('m:')}\tkept apart from m:{second.removeprefix('m:')}\n"


@pytest.mark.parametrize(
    "args", [["m:g-one", "m:g-two"], ["m:g-two", "m:g-three"], ["m:alpha", "m:beta"]]
)
def test_global_memories_with_the_global_flag(args, lone, machine, tmp_path):
    calls = [
        Call(["distinct", "--global", *args], where=where) for where in ("project", "elsewhere")
    ]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


def test_an_abbreviated_global_flag_is_read_natively(lone, machine, tmp_path):
    calls = [
        Call(["distinct", "m:g-one", "m:g-two", "--glob"], where=where)
        for where in ("project", "elsewhere")
    ]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


def test_a_moved_memory_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["distinct", "m:moved", "m:alpha"]), Call(["distinct", "m:alpha", "m:moved"])],
    )
    assert [(code, out) for code, out, _ in outcomes] == [(2, ""), (2, "")]
    assert outcomes[0][2].startswith("mem: m:moved moved to ")


def test_a_session_record_is_kept_apart_without_renewing_it(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["distinct", "m:session", "m:alpha"])
    assert code == 0


def test_repeating_the_call_writes_each_time(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["distinct", "m:alpha", "m:beta"]),
            Call(["distinct", "m:alpha", "m:gamma"]),
            Call(["distinct", "m:beta", "m:alpha"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 0]


def test_the_usage_line_and_the_logs_of_both_records_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["distinct", "m:alpha", "m:beta"], env={"MEM_USAGE_LOG": ""})],
    )
    work = tmp_path / "m" / "home"
    usage = (work / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("distinct", "project")]
    log = (work / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert log.count('"action": "distinct"') == 2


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
        ["distinct", "m:alpha", "m:beta"],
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
    "no-handles": (["distinct"], {}),
    "one-handle": (["distinct", "m:alpha"], {}),
    "three-handles": (["distinct", "m:alpha", "m:beta", "m:gamma"], {}),
    "same-handle": (["distinct", "m:alpha", "m:alpha"], {}),
    "same-handle-half-prefixed": (["distinct", "alpha", "m:alpha"], {}),
    "equals-form": (["distinct", "m:alpha", "m:beta", "--global=1"], {}),
    "unknown-option": (["distinct", "m:alpha", "m:beta", "--force"], {}),
    "help": (["distinct", "--help"], {}),
    "abbreviated-command": (["distinc", "m:alpha", "m:beta"], {}),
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


def test_a_pair_is_marked_outside_any_repository_as_python_does(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["distinct", "m:alpha", "m:beta"], where="elsewhere")


def test_a_registry_with_an_integer_past_128_bits_is_written_back_as_python_writes_it(
    lone, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    run_one(
        lone, machine, tmp_path, ["distinct", "m:alpha", "m:beta"], setup=seed_registry(registry)
    )


def note(claim: str, extra: str = "") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [notes]\nconfidence: high\nlevel: basic\norigin: research\n"
        f"updated: '{day(-5)}'\n{extra}---\n\n## Claim\n\nText.\n"
    )


def notes(files: dict[str, str]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        folder = work / "home" / "store" / "knowledge" / "notes"
        folder.mkdir(parents=True, exist_ok=True)
        # `restore` renders the index, which needs the topics
        topics = work / "home" / "store" / "topics.yaml"
        topics.write_text("notes: {}\n", encoding="utf-8", newline="\n")
        for name, text in files.items():
            (folder / f"{name}.md").write_bytes(text.encode("utf-8"))

    return setup


NOTE_PAIRS = {
    "plain": (note("First claim"), note("Second claim")),
    "listed": (note("First claim", "distinct_from: [zeta, second]\n"), note("Second claim")),
    "scalar": (note("First claim", "distinct_from: second\n"), note("Second claim")),
    "crlf-and-bom": (note("First claim").replace("\n", "\r\n"), "\ufeff" + note("Second claim")),
}
# the time and the random id of a log group, and the digest of that id a restore marker holds
GROUP_STAMPS = re.compile(rb'"(t|group|undone)": "[^"]*"')


@pytest.mark.parametrize("case", list(NOTE_PAIRS))
def test_two_notes_are_kept_apart_and_restored_as_python_does(case, lone, machine, tmp_path):
    first, second = NOTE_PAIRS[case]
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["distinct", "first", "knowledge/notes/second.md"]),
            Call(["restore", "knowledge/notes/first.md"]),
        ],
        notes({"first": first, "second": second}),
        mask_files=GROUP_STAMPS,
    )
    assert [code for code, _, _ in outcomes] == [0, 0]
    assert outcomes[0][1] == "first\tkept apart from second\n"


REFUSED_NOTES = {
    "same-note": (["first", "first"], {}, "two different notes"),
    "unreadable-note": (["first", "second"], {"second": "no frontmatter\n"}, "second.md"),
}


@pytest.mark.parametrize("case", list(REFUSED_NOTES))
def test_notes_that_cannot_be_marked_are_refused_with_nothing_written(
    case, lone, machine, tmp_path
):
    args, files, said = REFUSED_NOTES[case]
    setup = notes({"first": note("First claim"), "second": note("Second claim"), **files})
    answered(lone, machine, tmp_path, Call(["distinct", *args]), setup, 2, said)


LONG = (
    "x" * 244
)  # the file name fits a folder, the temporary file `replace_file` makes beside it does not
TEMPORARY = re.compile(
    r"\.[A-Za-z0-9_]{6,8}\.tmp"
)  # the random part of that temporary file's name (6 characters in Rust, 8 in Python)


def long_named(work: Path) -> None:
    folder = work / "home" / "proj" / ".memory"
    (folder / "alpha.md").rename(folder / f"{LONG}.md")


@pytest.mark.skipif(
    sys.platform == "win32", reason="a 250-character file name passes MAX_PATH only with long paths"
)
def test_a_failed_write_is_refused_in_the_words_of_python(lone, machine, tmp_path):
    [(code, out, err)] = compare(
        lone,
        machine,
        tmp_path,
        [Call(["distinct", f"m:{LONG}", "m:beta"])],
        long_named,
        mask=TEMPORARY,
    )
    assert (code, out) == (2, "")
    assert re.match(r"mem: \[Errno \d+\] File name too long: ", err), (
        err
    )  # 36 on Linux, 63 on macOS
