"""Differential test of the native `mem refute`, `mem forget` and `mem restore` of a memory against the Python launcher (Task 12b1 of the Rust port plan).

One machine (a project in a git repository, a store with global memories, a data folder) is built once; each case
resets a copy of it, runs the command through `mem-py`, resets it again and runs the Rust binary. Compared: exit
code, stdout, stderr and every file under the machine (records in the canonical tagged form, `.curation-log`, the
usage log and `projects.json` byte for byte, `t` pinned by `MEM_TEST_CLOCK`; the undo marker of `restore` is
stamped by Python with the real clock, so its `t` is masked). The native cases run a binary with no `mem-py`
beside it, so a deferral fails; the deferral cases show that the binary writes nothing, takes no lock and hands
the call over. Skipped when the Rust binary or the `mem-py` launcher is missing.
"""

from __future__ import annotations

import datetime
import json
import os
import subprocess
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


def record(claim: str, *, kind: str = "lesson", observed: int | None = 2, **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}"]
    if observed is not None:
        lines.append(f"observed: {observed}")
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


RECORDS: dict[str, str] = {
    "live-lesson": record("A live lesson"),
    "live-finding": record(
        "A finding", kind="finding", valid_until=day(10), sources="\n- https://example.org/a"
    ),
    "decision": record("A decision", kind="decision", observed=7),
    "forgotten": record("A forgotten one", status="forgotten", forgotten=day(-9)),
    "refuted": record("A refuted one", status="refuted", refuted=day(-9)),
    "triaged": record(
        "A transcript lesson awaiting triage",
        origin="transcript",
        sources="\n- session s1",
        triage="pending",
        triage_reason="'looks local'",
        valid_until=day(9),
    ),
    "crlf": record("A CRLF record").replace("\n", "\r\n"),
    "bom": "﻿" + record("A BOM record"),
    "unicode": record("Café ñandú — 日本語 ✓"),
    "extra-keys": record("Keys the engine does not know", color="blue", short="'A short form'"),
    "no-newline-body": record("A body with no final line break").replace(
        "Body line.\n", "Body line."
    ),
    "empty-body": record("A lesson with no body").replace("Body line.\n", ""),
    "blank-body": record("A lesson with a blank body").replace("Body line.\n", "\n\n"),
    "moved": record("A moved memory", moved_to="'../elsewhere/live-lesson'"),
    "moved-from": record("A copy that was moved here", moved_from="'../elsewhere/x'"),
    "both-scopes": record("In both scopes"),
    "datetime-record": record("A datetime value", reviewed="2026-12-01T10:00:00"),
}
GLOBAL_ONLY = {
    "g-lesson": record("A global lesson"),
    "g-triage": record(
        "A global transcript lesson awaiting triage",
        origin="transcript",
        sources="\n- session s1",
        triage="pending",
        valid_until=day(9),
    ),
}
IN_BOTH = {"live-lesson", "both-scopes"}
NATIVE_HANDLES = [
    "live-lesson",
    "live-finding",
    "datetime-record",
    "decision",
    "forgotten",
    "refuted",
    "triaged",
    "crlf",
    "bom",
    "unicode",
    "extra-keys",
    "no-newline-body",
    "empty-body",
    "blank-body",
    "both-scopes",
]


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
        if name in IN_BOTH:
            (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL_ONLY.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("forget-cli"))


def seed_registry(content: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        if content is None:
            path.unlink(missing_ok=True)
            return
        path.parent.mkdir(parents=True, exist_ok=True)
        project = json.dumps(str(work / "home" / "proj"))[1:-1]
        path.write_text(content.replace("PROJECT", project), encoding="utf-8")

    return setup


def terms(text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode() if isinstance(text, str) else text)

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- refute and forget ----------------------------------------------------------------------------------------


@pytest.mark.parametrize("command", ["refute", "forget"])
@pytest.mark.parametrize("handle", NATIVE_HANDLES)
def test_a_project_memory_is_marked_as_python_does(command, handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, [command, handle])
    assert (code, out) == (0, f"m:{handle}\t{'refuted' if command == 'refute' else 'forgotten'}\n")


REASONS = [
    "Because it was wrong",
    "  padded   with  spaces  ",
    "two\nlines\n",
    "Línea con ñ ✓ y 日本語",
    "",
    "   ",
    "quote \" and 'single' and: colon # hash",
]


@pytest.mark.parametrize("command", ["refute", "forget"])
@pytest.mark.parametrize(
    "handle",
    ["live-lesson", "triaged", "no-newline-body", "empty-body", "blank-body", "crlf", "bom"],
)
def test_the_reason_is_added_under_a_dated_heading(command, handle, lone, machine, tmp_path):
    calls = [Call([command, handle, "--because", reason]) for reason in REASONS]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


@pytest.mark.parametrize("handle", ["live-lesson", "m:live-lesson", "m:decision"])
def test_the_prefix_of_a_handle_is_optional(handle, lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["refute", handle])
    assert code == 0


@pytest.mark.parametrize("command", ["refute", "forget"])
@pytest.mark.parametrize("handle", ["g-lesson", "g-triage", "both-scopes"])
def test_a_global_memory_is_marked_as_python_does(command, handle, lone, machine, tmp_path):
    calls = [
        Call([command, "--global", handle, "--because", "clean"], where=where)
        for where in ("project", "elsewhere")
    ]
    outcomes = compare(lone, machine, tmp_path, calls)
    assert {code for code, _, _ in outcomes} == {0}


def test_the_global_flag_picks_the_scope_of_a_handle_in_both(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["refute", "both-scopes"]), Call(["forget", "--global", "both-scopes"])],
    )
    assert [code for code, _, _ in outcomes] == [0, 0]


def test_a_root_that_is_not_a_folder_changes_nothing_for_a_project_memory(lone, machine, tmp_path):
    code, _, _ = run_one(lone, machine, tmp_path, ["--root", "NOWHERE", "forget", "live-lesson"])
    assert code == 0


def test_a_repeated_reason_keeps_the_last_one_as_python_does(lone, machine, tmp_path):
    args = ["refute", "live-lesson", "--because", "a", "--because", "b"]
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 0


def test_marking_twice_writes_both_times(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["refute", "live-lesson", "--because", "first"]),
            Call(["forget", "live-lesson", "--because", "second"]),
            Call(["refute", "live-lesson"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 0]


def test_the_usage_line_and_the_log_of_the_record_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["refute", "live-lesson", "--owner-approved"], env={"MEM_USAGE_LOG": ""})],
    )
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e.get("owner_approved")) for e in map(json.loads, usage)] == [
        ("refute", True)
    ]
    log = (work / "home" / "proj" / ".memory" / ".curation-log").read_text("utf-8")
    assert '"action": "refute"' in log and '"t": "2026-12-06T08:00:00Z"' in log


REGISTRIES = {
    "none": None,
    "old-day": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n',
    "today": '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-06"\n  }\n}\n',
    "empty": "{}\n",
    "compact": '{"proj": {"path": "PROJECT", "seen": "2026-12-01"}}',
    "nested-values": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": [1, [2, {"a": null}], []], "e": {}}}',
    "negative-zero": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "i": -0, "f": -0.0}}',
    "non-finite": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "a": NaN, "b": 1e999, "c": -Infinity}}',
    "big-integer": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901, "m": 18446744073709551616}}',
    "repeated-key": '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "k": 1, "z": 2, "k": 3}}',
}


@pytest.mark.parametrize("registry", list(REGISTRIES))
def test_the_project_registry_is_refreshed_byte_for_byte(registry, lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["forget", "live-lesson"])],
        seed_registry(REGISTRIES[registry]),
    )


def test_a_global_memory_leaves_the_registry_alone(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["forget", "--global", "g-lesson"])],
        seed_registry(REGISTRIES["old-day"]),
    )
    registry = (tmp_path / "m" / "home" / "data" / "projects.json").read_text("utf-8")
    assert "2026-12-01" in registry


@pytest.mark.parametrize("command", ["refute", "forget"])
def test_a_moved_memory_is_refused_in_the_words_of_python(command, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [command, "moved", "--because", "x"])
    assert (code, out) == (2, "")
    assert err.startswith("mem: m:moved moved to ")


@pytest.mark.parametrize("handle", ["moved", "moved-from"])
def test_the_undo_of_a_move_with_a_project_that_is_no_relative_names_it_in_the_refusal(
    handle, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", handle])
    assert (code, out) == (2, "")
    assert err.endswith("is not the parent or a registered child project: nothing changed\n")


@pytest.mark.parametrize(
    "text", ["unrelated\n", "soft[state]: zebra\n", "# header\n\n"], ids=["hard", "kind", "blank"]
)
def test_a_reason_that_matches_no_term_goes_through_on_a_global_memory(
    text, lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["refute", "--global", "g-lesson", "--because", "the Zebra"],
        setup=terms(text),
    )
    assert code == 0


def test_a_term_does_not_stop_a_reason_on_a_project_memory(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "live-lesson", "--because", "the Zebra"],
        setup=terms("zebra\n"),
    )
    assert code == 0


def test_a_clean_reason_makes_the_terms_list_as_python_does(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "config" / "agent-memory" / "forbidden-terms").unlink(missing_ok=True)

    run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "--global", "g-lesson", "--because", "clean"],
        setup=setup,
    )
    assert (tmp_path / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def test_a_settings_layer_does_not_change_the_marks(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / "mem-project.yaml").write_text(
            "lifetimes:\n  finding: 20\n", encoding="utf-8"
        )

    code, _, _ = run_one(lone, machine, tmp_path, ["refute", "live-finding"], setup=setup)
    assert code == 0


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
    "no-handle": (["refute"], {}),
    "two-handles": (["refute", "live-lesson", "decision"], {}),
    "missing-value": (["refute", "live-lesson", "--because"], {}),
    "dash-value": (["refute", "live-lesson", "--because", "-x"], {}),
    "help": (["refute", "--help"], {}),
    "unknown-option": (["forget", "live-lesson", "--bogus"], {}),
    "abbreviated-command": (["refut", "live-lesson"], {}),
    "restore-because": (["restore", "live-lesson", "--because", "x"], {}),
    "restore-owner-approved": (["restore", "live-lesson", "--owner-approved"], {}),
}


RESTORE_ARGV_CASES = {
    "no-handle": ["restore"],
    "two-handles": ["restore", "live-lesson", "decision"],
    "equals-form": ["restore", "--global=1", "g-lesson"],
    "help": ["restore", "--help"],
    "unknown-option": ["restore", "live-lesson", "--bogus"],
    "abbreviated-command": ["restor", "live-lesson"],
}


@pytest.mark.parametrize("case", list(RESTORE_ARGV_CASES))
def test_a_restore_the_binary_cannot_parse_goes_to_python_before_any_write(
    case, lone, beside, machine, tmp_path
):
    defers(
        (lone, beside, machine, tmp_path),
        RESTORE_ARGV_CASES[case],
        setup=restorable("restore"),
    )


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env)


SECRET_REASONS = {
    "refute-secret": ["refute", "live-lesson", "--because", "password: hunter2hunter2"],
    "forget-secret": ["forget", "live-lesson", "--because", "ghp_" + "a" * 30],
    "global-secret": ["forget", "--global", "g-lesson", "--because", "token = abcdefghijkl"],
}


@pytest.mark.parametrize("case", list(SECRET_REASONS))
def test_a_reason_with_a_secret_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, SECRET_REASONS[case])
    assert code != 0 and not out and err.startswith("mem: ")


@pytest.mark.parametrize(("text", "code"), [("zebra\n", 4), ("soft: ZEBRA\n", 5)])
def test_a_reason_with_a_forbidden_term_is_refused_as_python_refuses_it(
    text, code, lone, machine, tmp_path
):
    got, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "--global", "g-lesson", "--because", "the Zebra"],
        setup=terms(text),
    )
    assert got == code and not out and err.startswith("mem: ")


def test_a_reason_with_an_unreadable_list_of_terms_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    got, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "--global", "g-lesson", "--because", "the Zebra"],
        setup=terms(b"\xff\xfe not utf-8\n"),
    )
    assert got == 2 and not out and err.startswith("mem: the forbidden-terms list cannot be read (")
    assert err.endswith("); nothing was written.\n")


def test_a_soft_term_passes_with_the_approval_of_the_owner(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["refute", "--global", "g-lesson", "--because", "the Zebra", "--owner-approved"],
        setup=terms("soft: zebra\n"),
    )
    assert code == 0


def restorable(command: str, handle: str = "live-lesson") -> Callable[[Path], None]:
    """Setup that gives `restore` a logged text to replay, so a native answer would succeed; none for the marks."""

    def setup(work: Path) -> None:
        if command == "restore":
            with_log([log_line(handle, "confirm", BEFORE)])(work)

    return setup


@pytest.mark.parametrize(
    "args",
    [
        ["refute", "live-lesson", "--because=x"],
        ["refute", "live-lesson", "--becau", "x"],
        ["forget", "g-lesson", "--glob"],
        ["forget", "--", "live-lesson"],
        ["refute", "--because", "x", "--", "live-lesson"],
        ["forget", "--glob", "--", "g-lesson"],
    ],
    ids=[
        "equals-form",
        "abbreviation",
        "abbreviated-flag",
        "dashes",
        "dashes-after-option",
        "dashes-abbreviated",
    ],
)
def test_an_abbreviated_option_an_equals_form_or_a_separator_is_marked_natively(
    args, lone, machine, tmp_path
):
    code, _, _ = run_one(lone, machine, tmp_path, args)
    assert code == 0


def test_a_restore_after_dashes_is_read_as_python_reads_it(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["restore", "--", "live-lesson"], setup=restorable("restore")
    )
    assert code == 0


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
def test_a_handle_held_nowhere_outside_any_repository_is_refused_natively(
    command, lone, machine, tmp_path
):
    """No project, no children and no parent that holds it: nothing is left for Python to name."""
    compare(
        lone,
        machine,
        tmp_path / "lone",
        [Call([command, "decision"], where="elsewhere")],
        setup=restorable(command, "decision"),
    )


@pytest.mark.parametrize("command", ["forget", "restore"])
def test_a_registry_with_an_integer_past_128_bits_is_written_back_as_python_writes_it(
    command, lone, machine, tmp_path
):
    registry = '{"proj": {"path": "PROJECT", "seen": "2026-12-01", "n": 123456789012345678901234567890123456789012}}'
    seed = seed_registry(registry)

    def setup(work: Path) -> None:
        seed(work)
        restorable(command)(work)

    compare(lone, machine, tmp_path, [Call([command, "live-lesson"])], setup)


@pytest.mark.parametrize("command", ["forget", "refute"])
def test_a_record_in_a_read_only_store_is_refused_as_python_refuses_it(
    command, lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    memories = str(machine.root / "home" / "store" / "memories")
    calls = [
        Call([command, "--global", "g-lesson", "--because", "x"], env={"MEM_MEMORIES": memories})
    ]
    [(code, out, err)] = compare(lone, machine, tmp_path, calls, setup)
    assert code == 2 and not out and "the memories folder is inside the store" in err


def test_restore_in_a_read_only_store_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()
        log = work / "home" / "store" / "memories" / ".curation-log"
        log.write_text(log_line("g-lesson", "forget", BEFORE) + "\n", encoding="utf-8")

    memories = str(machine.root / "home" / "store" / "memories")
    calls = [Call(["restore", "--global", "g-lesson"], env={"MEM_MEMORIES": memories})]
    [(code, out, err)] = compare(lone, machine, tmp_path, calls, setup)
    assert code == 2 and not out and "the memories folder is inside the store" in err


@pytest.mark.parametrize("command", ["refute", "restore"])
def test_the_write_lock_held_by_python_makes_the_binary_wait_and_answer_busy(
    command, lone, machine, tmp_path
):
    work = reset(machine, tmp_path / "m")
    restorable(command)(work)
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
            [*lone, command, "live-lesson"],
            capture_output=True,
            text=True,
            env=env,
            cwd=work / "home" / "proj",
            check=False,
            timeout=60,
        )
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)
    assert done.returncode == 6
    assert done.stderr.startswith("mem: another mem command is writing memories (waited 2 s)")


# --- restore --------------------------------------------------------------------------------------------------


def log_line(handle: str, action: str, before: str, stamp: str = "2026-12-01T10:00:00Z") -> str:
    return json.dumps(
        {"t": stamp, "action": action, "handle": handle, "before": before}, ensure_ascii=False
    )


def with_log(lines: list[str]) -> Callable[[Path], None]:
    """Writes the `.curation-log` of the project folder (a newline after every line)."""

    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / ".curation-log"
        text = "".join(f"{line}\n" for line in lines)
        path.write_text(text, encoding="utf-8", newline="")

    return setup


BEFORE = RECORDS["live-lesson"].replace("A live lesson", "A lesson before the change")
OLDER = RECORDS["live-lesson"].replace("A live lesson", "An older lesson")


def test_a_mark_is_undone_by_restore(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [
            Call(["refute", "live-lesson", "--because", "why"]),
            Call(["restore", "live-lesson"]),
            Call(["restore", "live-lesson"]),
        ],
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 2]
    assert outcomes[1][1] == "m:live-lesson\trestored to before refute of 2026-12-06\n"
    assert outcomes[2][2] == "mem: no logged text for m:live-lesson: nothing to restore\n"


@pytest.mark.parametrize("handle", ["live-lesson", "m:live-lesson", "unicode", "crlf", "bom"])
def test_the_newest_logged_text_comes_back_byte_for_byte(handle, lone, machine, tmp_path):
    name = handle.removeprefix("m:")
    code, out, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["restore", handle],
        setup=with_log([
            log_line(name, "confirm", OLDER),
            log_line("other", "forget", "something else"),
            log_line(name, "forget", RECORDS.get(name, BEFORE)),
        ]),
    )
    assert code == 0 and out.startswith(f"m:{name}\trestored to before forget of 2026-12-01")


def test_restores_walk_back_through_the_log_one_entry_at_a_time(lone, machine, tmp_path):
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["restore", "live-lesson"])] * 3,
        setup=with_log([
            log_line("live-lesson", "confirm", OLDER),
            log_line("live-lesson", "refute", BEFORE),
        ]),
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 2]


def test_a_restore_after_a_restore_of_a_repeated_line_uses_the_keys(lone, machine, tmp_path):
    same = log_line("live-lesson", "confirm", BEFORE)
    outcomes = compare(
        lone, machine, tmp_path, [Call(["restore", "live-lesson"])] * 3, with_log([same, same])
    )
    assert [code for code, _, _ in outcomes] == [0, 0, 2]


def test_a_marker_that_names_a_line_number_still_counts(lone, machine, tmp_path):
    marker = json.dumps({"t": "x", "action": "restore", "handle": "live-lesson", "undone": 1})
    outcomes = compare(
        lone,
        machine,
        tmp_path,
        [Call(["restore", "live-lesson"])],
        setup=with_log([
            log_line("live-lesson", "confirm", OLDER),
            log_line("live-lesson", "forget", BEFORE),
            marker,
        ]),
    )
    assert outcomes[0][0] == 0 and "before confirm" in outcomes[0][1]


def test_unreadable_lines_are_counted_and_named_on_stderr(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["restore", "live-lesson"],
        setup=with_log([
            "not json",
            log_line("live-lesson", "confirm", BEFORE),
            "{oops",
            "[1]",
            "",
        ]),
    )
    assert code == 0 and err == "mem: skipped 2 unreadable lines in the curation log\n"


@pytest.mark.parametrize("action", ["move", "unmove"])
def test_the_last_change_being_a_move_is_refused_in_python_words(action, lone, machine, tmp_path):
    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["restore", "live-lesson"],
        setup=with_log(["junk", log_line("live-lesson", action, BEFORE)]),
    )
    assert (code, out) == (2, "")
    assert "was a move: not replayed" in err and err.startswith("mem: skipped 1 unreadable")


def test_an_entry_with_no_time_or_action_prints_none(lone, machine, tmp_path):
    entry = json.dumps({"handle": "live-lesson", "before": BEFORE})
    code, out, _ = run_one(
        lone, machine, tmp_path, ["restore", "live-lesson"], setup=with_log([entry])
    )
    assert (code, out) == (0, "m:live-lesson\trestored to before None of None\n")


def test_a_short_time_prints_as_it_is(lone, machine, tmp_path):
    entry = json.dumps({"t": "2026", "action": "x", "handle": "live-lesson", "before": BEFORE})
    code, out, _ = run_one(
        lone, machine, tmp_path, ["restore", "live-lesson"], setup=with_log([entry])
    )
    assert (code, out) == (0, "m:live-lesson\trestored to before x of 2026\n")


@pytest.mark.parametrize("flag", ["--global", "--glob"])
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_a_global_memory_is_restored(flag, where, lone, machine, tmp_path):
    def setup(work: Path) -> None:
        path = work / "home" / "store" / "memories" / ".curation-log"
        path.write_text(
            log_line("g-lesson", "forget", RECORDS["live-lesson"]) + "\n", encoding="utf-8"
        )

    code, _, _ = run_one(
        lone, machine, tmp_path, ["restore", flag, "g-lesson"], setup=setup, where=where
    )
    assert code == 0


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
@pytest.mark.parametrize("where", ["project", "elsewhere"])
def test_a_handle_found_only_in_global_acts_without_the_flag(
    command, where, lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        path = work / "home" / "store" / "memories" / ".curation-log"
        path.write_text(
            log_line("g-lesson", "forget", RECORDS["live-lesson"]) + "\n", encoding="utf-8"
        )

    code, out, _ = run_one(lone, machine, tmp_path, [command, "g-lesson"], setup=setup, where=where)
    assert code == 0 and out.startswith("m:g-lesson\t")


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
def test_a_handle_found_in_both_scopes_acts_on_the_project_one_without_the_flag(
    command, lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        path = work / "home" / "proj" / ".memory" / ".curation-log"
        path.write_text(
            log_line("both-scopes", "forget", RECORDS["live-lesson"]) + "\n", encoding="utf-8"
        )

    code, _, _ = run_one(lone, machine, tmp_path, [command, "both-scopes"], setup=setup)
    assert code == 0


NOT_IN_THE_SCOPE = {
    "unknown": ["no-such-memory"],
    "empty": [""],
    "global-missing": ["--global", "no-such-memory"],
    "project-only-with-flag": ["--global", "decision"],
}


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
@pytest.mark.parametrize("case", list(NOT_IN_THE_SCOPE))
@pytest.mark.parametrize("sandbox", [False, True], ids=["project", "sandbox"])
def test_a_handle_not_in_the_chosen_scope_inside_a_project_is_refused_natively(  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    command, case, sandbox, lone, machine, tmp_path
):
    env = {"MEM_SANDBOX": "1"} if sandbox else {}
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [command, *NOT_IN_THE_SCOPE[case]],
        setup=restorable(command),
        env=env,
    )
    assert code == 2 and err.startswith("mem: ")


CHILD_ONLY = {"child-lesson": RECORDS["live-lesson"]}


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
@pytest.mark.parametrize("flag", [[], ["--global"]], ids=["project", "global"])
@pytest.mark.parametrize("handle", ["child-lesson", "m:child-lesson"])
def test_a_handle_only_a_child_project_holds_is_refused_naming_the_child(  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    command, flag, handle, lone, machine, tmp_path
):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [command, *flag, handle],
        setup=child_project(CHILD_ONLY),
    )
    assert code == 2 and "belongs to the child project child (child)" in err


@pytest.mark.parametrize("where", ["project", "proj/child", "proj/child/.memory"])
def test_a_child_is_named_from_where_the_command_runs(where, lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "child-lesson"],
        setup=child_project(CHILD_ONLY),
        where=where,
    )


def test_a_child_that_holds_a_global_handle_does_not_hide_the_global_record(
    lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "g-lesson"],
        setup=child_project({"g-lesson": RECORDS["live-lesson"]}),
    )
    assert code == 0


def test_a_sandbox_has_no_children_to_name(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["forget", "child-lesson"],
        setup=child_project(CHILD_ONLY),
        env={"MEM_SANDBOX": "1"},
    )
    assert code == 2 and "belongs" not in err


def test_the_first_child_by_path_that_holds_the_handle_is_named(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        child_project(CHILD_ONLY, "zeta")(work)
        child_project(CHILD_ONLY, "alpha")(work)

    code, _, err = run_one(lone, machine, tmp_path, ["forget", "child-lesson"], setup=setup)
    assert code == 2 and "alpha (alpha)" in err


def nested_project(holds: str | None) -> Callable[[Path], None]:
    """A project inside the machine's own, whose parent (the machine's project) may hold `holds` too."""

    def setup(work: Path) -> None:
        inner = work / "home" / "proj" / "inner"
        (inner / ".memory").mkdir(parents=True)
        subprocess.run(["git", "-C", str(inner), "init", "-q", "-b", "main"], check=True)
        if holds is not None:
            parent = work / "home" / "proj" / ".memory"
            (parent / f"{holds}.md").write_bytes(RECORDS["live-lesson"].encode("utf-8"))

    return setup


@pytest.mark.parametrize("command", ["refute", "forget", "restore"])
def test_a_global_handle_a_parent_also_holds_is_refused_naming_the_parent(
    command, lone, machine, tmp_path
):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        [command, "g-lesson"],
        setup=nested_project("g-lesson"),
        where="proj/inner",
    )
    assert code == 2 and "belongs to the parent project proj (..)" in err
    assert err.endswith("; to change the global record, pass --global\n")


@pytest.mark.parametrize("command", ["refute", "forget"])
def test_the_global_flag_reaches_the_global_record_a_parent_also_holds(
    command, lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        [command, "--global", "g-lesson"],
        setup=nested_project("g-lesson"),
        where="proj/inner",
    )
    assert code == 0


@pytest.mark.parametrize("command", ["refute", "forget"])
def test_a_global_handle_no_parent_holds_acts_from_a_nested_project(
    command, lone, machine, tmp_path
):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        [command, "g-lesson"],
        setup=nested_project(None),
        where="proj/inner",
    )
    assert code == 0


def test_a_handle_with_no_log_is_refused(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["restore", "decision"])
    assert (code, out) == (2, "")
    assert err == "mem: no logged text for m:decision: nothing to restore\n"


def test_the_usage_line_of_a_restore_has_no_approval(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["restore", "live-lesson"], env={"MEM_USAGE_LOG": ""})],
        with_log([log_line("live-lesson", "confirm", BEFORE)]),
    )
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("restore", "project")]


def test_a_log_line_with_nan_is_skipped_as_python_reads_it(lone, machine, tmp_path):
    lines = [
        '{"handle": "live-lesson", "before": "x", "n": NaN}',
        log_line("live-lesson", "confirm", BEFORE),
    ]
    code, _, _ = run_one(lone, machine, tmp_path, ["restore", "live-lesson"], setup=with_log(lines))
    assert code == 0


RESTORE_DEFERRED = {
    "a-truth-value-marker": [
        log_line("live-lesson", "confirm", BEFORE),
        '{"action": "restore", "handle": "live-lesson", "undone": true}',
    ],
    "a-time-that-is-a-number": ['{"t": 5, "action": "x", "handle": "live-lesson", "before": "b"}'],
    "an-action-that-is-a-number": ['{"action": 5, "handle": "live-lesson", "before": "b"}'],
}


@pytest.mark.parametrize("case", list(RESTORE_DEFERRED))
def test_a_log_python_reads_differently_goes_to_python(case, lone, beside, machine, tmp_path):
    defers(
        (lone, beside, machine, tmp_path),
        ["restore", "live-lesson"],
        setup=with_log(RESTORE_DEFERRED[case]),
    )


def test_a_log_that_is_not_utf8_is_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / ".memory" / ".curation-log").write_bytes(b"\xff\xfe\n")

    calls = [Call(["restore", "live-lesson"])]
    refused_natively(lone, machine, tmp_path, calls, [".curation-log", "UTF-8"], setup)
