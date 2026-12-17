"""Differential test of the native `mem triage hold|accept` (and the refusals of `reject`) against the Python launcher (Task 12b2 of the Rust port plan).

Same method as `test_forget_cli.py`: one machine (a project in a git repository, a store with global memories, a
data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the
Rust binary; exit code, stdout, stderr and every file under the machine are compared. The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing,
takes no lock and hands the call over. A `reject` unlinks the project records of every counted project natively; a
registry, a folder or a record it cannot read as Python does is Python's.
"""

from __future__ import annotations

import datetime
import json
import sys
from typing import TYPE_CHECKING, Any

import pytest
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


def record(claim: str, *, kind: str = "lesson", **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


PENDING = {
    "origin": "transcript",
    "sources": "\n- session s1",
    "owner_confirmed": day(-3),
    "triage": "pending",
    "triage_reason": "'looks local'",
}
GLOBAL_RECORDS: dict[str, str] = {
    "g-pending": record("A lesson awaiting triage", **PENDING),
    "g-pending-finding": record("A finding awaiting triage", kind="finding", **PENDING),
    "g-plain": record("A plain global lesson"),
    "g-quarantined": record(
        "A lesson still in quarantine",
        origin="transcript",
        sources="\n- session s1",
        valid_until=day(9),
    ),
    "g-forgotten": record("A forgotten global one", status="forgotten", forgotten=day(-9)),
    "g-moved": record("A moved global one", moved_to="'../elsewhere/g-plain'", **PENDING),
    "g-worse": record(
        "A lesson that got worse",
        short="'Newer wording'",
        versions="\n- 2026-11-01 Older wording",
        log="\n- 2026-11-12 session f1 failed\n- 2026-11-13 session f2 failed",
    ),
    "g-reviewed": record(
        "A lesson reviewed after it failed",
        short="'Newer wording'",
        versions="\n- 2026-11-01 Older wording",
        log="\n- 2026-11-12 session f1 failed\n- 2026-11-13 session f2 failed",
        reviewed="2026-11-20",
    ),
    "g-datetime": record("A datetime value", reviewed="2026-12-01T10:00:00", **PENDING),
    "both": record("In both scopes", **PENDING),
}
PROJECT_RECORDS: dict[str, str] = {
    "p-pending": record(
        "A project lesson awaiting triage",
        origin="transcript",
        sources="\n- session s1",
        triage="pending",
    ),
    "p-worse": GLOBAL_RECORDS["g-worse"].replace(
        "A lesson that got worse", "A project lesson that got worse"
    ),
    "p-plain": record("A plain project lesson"),
    "both": record("In both scopes"),
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    for name, text in PROJECT_RECORDS.items():
        (project_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    for name, text in GLOBAL_RECORDS.items():
        (global_folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("triage-cli"))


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


NOT_IN_THE_SCOPE = {
    "unknown-handle": ["triage", "accept", "no-such-memory"],
    "project-only-handle": ["triage", "accept", "p-pending"],
    "root-not-a-folder": ["--root", "NOWHERE", "triage", "hold", "g-plain", "--because", "x"],
}


@pytest.mark.parametrize("case", list(NOT_IN_THE_SCOPE))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_not_in_the_chosen_scope_is_refused_as_python_refuses_it(
    case, env, lone, machine, tmp_path
):
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(NOT_IN_THE_SCOPE[case], env=env)])
    assert code in {0, 2}


# --- hold -------------------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "handle", ["g-pending", "g-pending-finding", "g-plain", "g-worse", "both", "g-datetime"]
)
def test_a_global_lesson_is_held_as_python_does(handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["triage", "hold", handle, "--because", "why"])
    assert (code, out) == (0, f"m:{handle}\theld\n")


REASONS = [
    "Because it is local",
    "  padded   with  spaces  ",
    "two\nlines\n",
    "Línea con ñ ✓ y 日本語",
    "quote \" and 'single' and: colon # hash",
    "x" * 200,
    "ñ" * 200,
]


def test_the_reason_is_squashed_and_written_as_python_does(lone, machine, tmp_path):
    calls = [Call(["triage", "hold", "m:g-plain", "--because", reason]) for reason in REASONS]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


@pytest.mark.parametrize("reason", [None, "", "   \n ", "x" * 201])
def test_a_hold_without_a_usable_reason_is_refused(reason, lone, machine, tmp_path):
    args = ["triage", "hold", "g-plain", *([] if reason is None else ["--because", reason])]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (2, "")
    assert err == "mem: hold needs --because, one line of at most 200 characters.\n"


@pytest.mark.parametrize("handle", ["g-quarantined", "g-forgotten", "g-moved"])
def test_a_hold_that_python_refuses_is_refused_in_its_words(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["triage", "hold", handle, "--because", "x"])
    assert (code, out) == (2, "")
    assert err.startswith("mem: m:")


# --- accept and reject --------------------------------------------------------------------------------------------


@pytest.mark.parametrize("handle", ["g-pending", "g-pending-finding", "both", "g-datetime"])
def test_a_lesson_awaiting_triage_is_accepted_as_python_does(handle, lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["triage", "accept", handle])
    assert (code, out) == (0, f"m:{handle}\taccepted\n")


def test_a_lesson_that_got_worse_keeps_its_wording(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["triage", "accept", "m:g-worse"])
    assert (code, out) == (0, "m:g-worse\tkept as worded\n")


def test_a_project_lesson_is_decided_with_the_project_scope(lone, machine, tmp_path):
    calls = [
        Call(["triage", "accept", "--project-scope", "p-pending"]),
        Call(["triage", "accept", "p-worse", "--project-scope"]),
        Call(["triage", "accept", "both", "--project-scope"]),
    ]
    assert [code for code, _, _ in compare(lone, machine, tmp_path, calls)] == [0, 0, 2]


@pytest.mark.parametrize("verb", ["accept", "reject"])
@pytest.mark.parametrize(
    "handle", ["g-plain", "g-quarantined", "g-forgotten", "g-moved", "g-reviewed"]
)
def test_a_decision_that_python_refuses_is_refused_in_its_words(
    verb, handle, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, ["triage", verb, handle])
    assert (code, out) == (2, "")
    assert err.startswith("mem: m:")


def test_the_project_scope_refuses_a_global_lesson(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["triage", "accept", "g-pending", "--project-scope"]
    )
    assert (code, out) == (2, "")
    assert err == "mem: no memory named m:g-pending\n"


def test_the_usage_line_and_the_log_of_the_record_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["triage", "hold", "g-plain", "--because", "why"], env={"MEM_USAGE_LOG": ""})],
    )
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    assert [(e["cmd"], e["scope"]) for e in map(json.loads, usage)] == [("triage-hold", "global")]
    log = (work / "home" / "store" / "memories" / ".curation-log").read_text("utf-8")
    assert '"action": "triage"' in log


@pytest.mark.parametrize(
    "registry", [None, '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n']
)
def test_a_project_decision_refreshes_the_registry_byte_for_byte(registry, lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [Call(["triage", "accept", "p-pending", "--project-scope"])],
        seed_registry(registry),
    )


@pytest.mark.parametrize("text", ["unrelated\n", "# header\n\n"], ids=["hard", "blank"])
def test_a_reason_that_matches_no_term_goes_through(text, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["triage", "hold", "g-plain", "--because", "the Zebra"],
        setup=terms(text),
    )
    assert code == 0


# --- reject: the project records of the counted projects are unlinked --------------------------------------------

COUNTED = {"MEM_COUNT_TEMP_PROJECTS": "1"}


def linked(**extra: str) -> str:
    return record("A linked project lesson", **extra)


def registry_of(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "data" / "projects.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def in_order(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def twin(work: Path) -> None:
    """The registry holds one folder under two names."""
    path = work / "home" / "data" / "projects.json"
    known = json.loads(path.read_text(encoding="utf-8"))
    known["twin"] = dict(known["a"])
    path.write_text(json.dumps(known, indent=2) + "\n", encoding="utf-8", newline="\n")


def no_folders(work: Path) -> None:
    """The registry holds a path that is no folder and an empty path."""
    path = work / "home" / "data" / "projects.json"
    known = json.loads(path.read_text(encoding="utf-8"))
    known["gone"] = {"path": str(work / "home" / "gone"), "seen": "2026-12-01"}
    known["blank"] = {"path": "", "seen": "2026-12-01"}
    path.write_text(json.dumps(known, indent=2) + "\n", encoding="utf-8", newline="\n")


REJECTS = {
    "no-registry": None,
    "one-linked": child_project(
        {
            "one": linked(general="g-pending"),
            "other": linked(general="g-plain"),
            "none": linked(),
            "quoted": linked(general="'g-pending'"),
            "double": linked(general='"g-pending"'),
            "kept": linked(promote="no", general="g-pending", reviewed=day(-2)),
        },
        "a",
    ),
    "two-projects": in_order(
        child_project({"z-one": linked(general="g-pending")}, "b"),
        child_project({"a-one": linked(general="g-pending"), "a-two": linked(general="g-x")}, "a"),
    ),
    "paths-that-are-no-folder": in_order(
        child_project({"one": linked(general="g-pending")}, "a"), no_folders
    ),
    "empty-project": child_project({}, "a"),
    "broken-other": child_project(
        {"one": linked(general="g-pending"), "broken": "no frontmatter at all\n"}, "a"
    ),
}
# pathlib folds case when it sorts paths on Windows: a reject over two counted projects goes to Python there
FORWARDED_ON_WINDOWS = (
    {"two-projects": REJECTS.pop("two-projects")} if sys.platform == "win32" else {}
)


@pytest.mark.parametrize("case", list(REJECTS))
def test_a_reject_unlinks_the_project_records_as_python_does(case, lone, machine, tmp_path):
    code, out, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["triage", "reject", "g-pending"],
        env=COUNTED,
        setup=REJECTS[case],
    )
    assert code == 0
    assert out.startswith("m:g-pending\trejected\nunlinked ")


def test_a_reject_that_leaves_the_temporary_test_to_python_still_agrees(beside, machine, tmp_path):
    """Without `MEM_COUNT_TEMP_PROJECTS` the machine's projects are or are not counted by what `gettempdir()` finds."""
    compare(
        beside,
        machine,
        tmp_path,
        [Call(["triage", "reject", "g-pending"])],
        child_project({"one": linked(general="g-pending")}, "a"),
    )


# --- what stays with Python ---------------------------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher."""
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
    "reject-project-scope": (["triage", "reject", "p-pending", "--project-scope"], {}),
    "no-verb": (["triage"], {}),
    "unknown-verb": (["triage", "bogus", "g-plain"], {}),
    "abbreviated-verb": (["triage", "hol", "g-plain", "--because", "x"], {}),
    "no-handle": (["triage", "accept"], {}),
    "two-handles": (["triage", "accept", "g-pending", "both"], {}),
    "hold-missing-value": (["triage", "hold", "g-plain", "--because"], {}),
    "hold-dash-value": (["triage", "hold", "g-plain", "--because", "-x"], {}),
    "hold-project-scope": (["triage", "hold", "g-plain", "--because", "x", "--project-scope"], {}),
    "accept-because": (["triage", "accept", "g-pending", "--because", "x"], {}),
    "global-flag": (["triage", "accept", "g-pending", "--global"], {}),
    "owner-approved": (["triage", "hold", "g-plain", "--because", "x", "--owner-approved"], {}),
    "help": (["triage", "hold", "--help"], {}),
}


@pytest.mark.parametrize(
    "tail",
    [["--because=x"], ["--because", "a", "--because", "b"]],
    ids=["equals-form", "repeated"],
)
def test_a_reason_in_the_equals_or_repeated_form_is_held_as_python_holds_it(
    tail, lone, machine, tmp_path
):
    code, _, _ = run_one(lone, machine, tmp_path, ["triage", "hold", "g-plain", *tail])
    assert code == 0


@pytest.mark.parametrize("case", list(FORWARDED_ON_WINDOWS))
def test_a_reject_over_projects_pathlib_sorts_by_folded_case_is_left_to_python(
    case, lone, beside, machine, tmp_path
):
    rig = (lone, beside, machine, tmp_path)
    defers(rig, ["triage", "reject", "g-pending"], env=COUNTED, setup=FORWARDED_ON_WINDOWS[case])


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    defers((lone, beside, machine, tmp_path), args, env=env)


REJECT_DEFERRALS = {
    "registry-not-json": registry_of("{not json"),
    "registry-wrong-shape": registry_of("[]\n"),
    "record-that-may-name-it": child_project(
        {"broken": "no frontmatter\ngeneral: g-pending\n"}, "a"
    ),
}


def test_a_reject_with_one_folder_under_two_names_is_answered_as_python_answers(
    lone, machine, tmp_path
):
    run_one(
        lone,
        machine,
        tmp_path,
        ["triage", "reject", "g-pending"],
        env=COUNTED,
        setup=in_order(child_project({"one": linked(general="g-pending")}, "a"), twin),
    )


@pytest.mark.parametrize("case", list(REJECT_DEFERRALS))
def test_a_reject_python_refuses_by_what_it_cannot_read_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    defers(
        (lone, beside, machine, tmp_path),
        ["triage", "reject", "g-pending"],
        env=COUNTED,
        setup=REJECT_DEFERRALS[case],
    )


def test_a_reason_with_a_secret_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["triage", "hold", "g-plain", "--because", "password: hunter2hunter2"],
    )
    assert code != 0 and not out and err.startswith("mem: ")


@pytest.mark.parametrize(("text", "code"), [("zebra\n", 4), ("soft: ZEBRA\n", 5)])
def test_a_reason_with_a_forbidden_term_is_refused_as_python_refuses_it(
    text, code, lone, machine, tmp_path
):
    got, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["triage", "hold", "g-plain", "--because", "the Zebra"],
        setup=terms(text),
    )
    assert got == code and not out and err.startswith("mem: ")


def test_a_reason_with_an_unreadable_list_of_terms_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    args = ["triage", "hold", "g-plain", "--because", "the Zebra"]
    got, out, err = run_one(lone, machine, tmp_path, args, setup=terms(b"\xff\xfe not utf-8\n"))
    assert got == 2 and not out and err.startswith("mem: the forbidden-terms list cannot be read (")
    assert err.endswith("); nothing was written.\n")
