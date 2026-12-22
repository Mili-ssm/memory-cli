"""Differential test of the native `mem memory edit` against the Python launcher (Task 12b3 of the Rust port plan).

Same method as `test_triage_cli.py`: one machine (a project in a git repository, a store with global memories, a
data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the
Rust binary; exit code, stdout, stderr and every file under the machine are compared. The native cases run a
binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing,
creates no lock or folder and hands the call over. A global write while the settle flag is on is Python's (it may
start a settle run).
"""

from __future__ import annotations

import datetime
import json
import os
import stat
from typing import TYPE_CHECKING, Any

import pytest
from parity.usage_parity import assert_same_outcome, handed_over
from parity.write_cli_world import (
    LAUNCHER,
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
from support.privileges import running_as_root

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

BODIES = "../bodies"  # from the project folder, where every call runs


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", body: str = "Body line.", **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", body, ""])


SHORT = {
    "short": "'Plain short rule'",
    "short_by": "model",
    "versions": f"\n- {day(-5)} Plain short rule",
}
LONG = "One two three four five six seven eight nine ten"
LONG_BODY = (
    "The first long sentence has seven words. The second long sentence has seven words too.\n"
    "See [the doc](notes/a.md) for more about this part of the lesson here.\n"
    "Final closing sentence of this body ends right here, friends."
)
GLOBAL_RECORDS: dict[str, str] = {
    "g-plain": record("A plain global lesson"),
    "g-long": record(f"{LONG} [doc](notes/a.md) and [more](b.md)"),
    "g-short": record("A global lesson with a short form", **SHORT),
    "g-short-by": record("A lesson whose short form is gone", short_by="model"),
    "g-today": record(
        "A lesson with a version of today",
        short="'Old rule'",
        short_by="model",
        versions=f"\n- {day(-5)} Older rule\n- {TODAY.isoformat()} Old rule",
    ),
    "g-context": record("A lesson with a context", context="'Some context here'", topic="api"),
    "g-load": record("A lesson that is never loaded", load="no", topic="api design"),
    "g-hedged": record("It may help to wait"),
    "g-pipeline": record("A pipeline lesson", origin="pipeline", **SHORT),
    "g-forgotten": record("A forgotten one", status="forgotten", forgotten=day(-9)),
    "g-refuted": record("A refuted one", status="refuted", refuted=day(-9)),
    "g-moved": record("A moved one", moved_to="'../elsewhere/g-plain'"),
    "g-datetime": record("A datetime value", reviewed="2026-12-01T10:00:00"),
    "g-unicode": record("Línea con ñ ✓ y 日本語 en la nota"),
    "both": record("In both scopes"),
    "g-body": record("A lesson with a longer body", body=LONG_BODY),
    "g-forgotten-short": record(
        "A forgotten lesson with a short form", status="forgotten", forgotten=day(-9), **SHORT
    ),
}
PROJECT_RECORDS: dict[str, str] = {
    "p-plain": record("A plain project lesson"),
    "p-short": record("A project lesson with a short form", **SHORT),
    "p-body": record("A project lesson with a longer body", body=LONG_BODY),
    "both": record("In both scopes, the project one"),
}


BODY_FILES: dict[str, bytes] = {
    "plain.md": b"A new body line one.\nA new body line two.\n",
    "crlf.md": b"Crlf body one.\r\nCrlf body two.\r\n",
    "no-newline.md": b"Body with no end of line",
    "bom.md": b"\xef\xbb\xbfBody after a byte order mark.\n",
    "padded.md": b"\n\nPadded body.\n\n\n",
    "unicode.md": "Cuerpo con ñ ✓ y 日本語.\n".encode(),
    "empty.md": b"",
    "blank.md": b" \n\t\n",
    "fence.md": b"---\nkind: lesson\n---\nAfter the fence.\n",
    "spaced-fence.md": b"  ---  \nAfter the fence.\n",
    "not-utf8.md": b"Caf\xe9 body\n",
    "secret.md": b"The note says password: hunter2hunter2 here.\n",
    "zebra.md": b"The Zebra body line here.\n",
    "short.md": b"Short.\n",
    "keeps-all.md": (LONG_BODY + "\nAn extra line is added at the end.\n").encode(),
    "drops-a-sentence.md": (
        b"The first long sentence has seven words. A brand new closing sentence arrives here today.\n"
        b"See [the doc](notes/a.md) for more about this part of the lesson here.\n"
        b"Final closing sentence of this body ends right here, friends.\n"
    ),
    "drops-a-link.md": (
        b"The first long sentence has seven words. The second long sentence has seven words too.\n"
        b"See the doc for more about this part of the lesson here, and more words.\n"
        b"Final closing sentence of this body ends right here, friends.\n"
    ),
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
    bodies = machine.root / "home" / "bodies"
    bodies.mkdir()
    for name, content in BODY_FILES.items():
        (bodies / name).write_bytes(content)
    (bodies / "a-folder").mkdir()
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("edit-cli"))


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
    [(code, out, err)] = compare(
        lone, machine, tmp_path, [Call(["memory", "edit", *args], **options)], setup
    )
    return code, out, err


CLAIM = ["--claim", "Fine new claim words here"]
NOT_IN_THE_SCOPE = {
    "unknown": ["no-such-memory", *CLAIM],
    "project-only-handle-global": ["p-plain", "--global", *CLAIM],
    "global-missing": ["--global", "no-such-memory", *CLAIM],
    "child": ["child-lesson", *CLAIM],
}


@pytest.mark.parametrize("case", list(NOT_IN_THE_SCOPE))
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_handle_not_in_the_chosen_scope_is_refused_as_python_refuses_it(
    case, env, lone, machine, tmp_path
):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        NOT_IN_THE_SCOPE[case],
        setup=child_project({"child-lesson": GLOBAL_RECORDS["g-plain"]}),
        env=env,
    )
    assert code == 2
    assert ("belongs to the child project child (child)" in err) == (case == "child" and not env)


def test_a_root_that_is_not_a_folder_leaves_a_global_handle_missing(lone, machine, tmp_path):
    args = ["--root", "NOWHERE", "memory", "edit", "g-plain", *CLAIM]
    [(code, _, _)] = compare(lone, machine, tmp_path, [Call(args)])
    assert code == 2


# --- what is written -----------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "args",
    [
        ["g-plain", "--claim=Fine new claim words here"],
        ["g-plain", "--clai", "Fine new claim words here"],
        [
            "g-plain",
            "--claim",
            "Fine first claim words here",
            "--claim",
            "Fine new claim words here",
        ],
    ],
    ids=["equals-form", "abbreviated", "repeated-option"],
)
def test_an_abbreviated_repeated_or_equals_form_option_edits_natively(
    args, lone, machine, tmp_path
):
    code, out, _ = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (0, "m:g-plain\tedited claim\n")


@pytest.mark.parametrize("handle", ["g-plain", "g-unicode", "both", "g-datetime"])
def test_a_claim_is_replaced_in_the_global_scope(handle, lone, machine, tmp_path):
    code, out, _ = run_one(
        lone,
        machine,
        tmp_path,
        [handle, "--claim", "  A  new\tclaim\nworded here with extra words  "],
    )
    assert (code, out) == (0, f"m:{handle}\tedited claim\n")


def test_a_project_memory_is_edited_and_its_project_registered(lone, machine, tmp_path):
    code, out, _ = run_one(lone, machine, tmp_path, ["p-plain", "--claim", "A new project claim"])
    assert (code, out) == (0, "m:p-plain\tedited claim\n")


@pytest.mark.parametrize(
    "registry", [None, '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n']
)
def test_a_project_edit_refreshes_the_registry_byte_for_byte(registry, lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, ["p-short", "--topic", "api"], setup=seed_registry(registry))


def test_the_global_flag_picks_the_global_record_of_a_shared_handle(lone, machine, tmp_path):
    calls = [
        Call(["memory", "edit", "both", "--claim", "Edited in the project one here"]),
        Call(["memory", "edit", "both", "--global", "--claim", "Edited in the global one here"]),
    ]
    assert [code for code, _, _ in compare(lone, machine, tmp_path, calls)] == [0, 0]


@pytest.mark.parametrize(
    "args",
    [
        ["--context", "  A new   context "],
        ["--context", ""],
        ["--short", "A fresh short rule"],
        ["--short", "A fresh short rule", "--user-read"],
        ["--short", "A fresh short rule", "--reworded"],
        ["--short", ""],
        ["--short", "  spaced   out  "],
        ["--topic", "api design"],
        ["--topic", ""],
        ["--no-load"],
        ["--index-only"],
        ["--load"],
        [
            "--claim",
            "A changed claim for this lesson",
            "--context",
            "c",
            "--topic",
            "t",
            "--no-load",
        ],
        ["--claim", "A changed claim for this lesson", "--short", "Changed short", "--reworded"],
        ["--claim", "A changed claim for this lesson"],
        ["--claim", "Línea con ñ ✓ y 日本語 nueva", "--context", "Contexto ñ ✓"],
    ],
    ids=" ".join,
)
@pytest.mark.parametrize(
    "handle", ["g-plain", "g-short", "g-short-by", "g-today", "g-load", "g-context"]
)
def test_every_part_of_a_lesson_is_edited_as_python_does(args, handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [handle, *args])
    assert code == 0, err
    assert out.startswith(f"m:{handle}\tedited ")


def test_a_new_claim_removes_the_short_form_with_a_notice(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["g-short", "--claim", "A different global lesson with form"]
    )
    assert (code, out) == (0, "m:g-short\tedited claim, short removed\n")
    assert (
        err == "mem: the short form was removed with the old claim: write a new one with --short\n"
    )


def test_the_same_claim_keeps_the_short_form(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, ["g-short", "--claim", " A global lesson   with a short form"]
    )
    assert (code, out, err) == (0, "m:g-short\tedited claim\n", "")


def test_a_pipeline_record_is_edited_in_the_global_scope(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["g-pipeline", "--claim", "Another pipeline claim"]
    )
    assert code == 0


def test_a_hedged_claim_keeps_its_hedged_short_form(lone, machine, tmp_path):
    calls = [
        Call(["memory", "edit", "g-hedged", "--short", "It may help to wait"]),
        Call(["memory", "edit", "g-plain", "--short", "Plain wording only", "--user-read"]),
    ]
    assert [code for code, _, _ in compare(lone, machine, tmp_path, calls)] == [0, 0]


def test_the_usage_line_the_log_and_the_stamps_are_written(lone, machine, tmp_path):
    compare(
        lone,
        machine,
        tmp_path,
        [
            Call(
                [
                    "memory",
                    "edit",
                    "g-plain",
                    "--claim",
                    "Another plain global claim",
                    "--owner-approved",
                ],
                env={"MEM_USAGE_LOG": ""},
            )
        ],
    )
    work = tmp_path / "m"
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8").splitlines()
    entry = json.loads(usage[-1])
    assert (entry["cmd"], entry["action"], entry["scope"], entry["owner_approved"]) == (
        "memory",
        "edit",
        "global",
        True,
    )
    assert list(entry)[1:4] == ["cmd", "action", "scope"]
    log = (work / "home" / "store" / "memories" / ".curation-log").read_text("utf-8")
    assert '"action": "edit"' in log


def test_two_edits_in_a_row_append_to_the_log_as_python_does(lone, machine, tmp_path):
    calls = [
        Call(["memory", "edit", "g-plain", "--claim", f"Claim number {n} here"]) for n in range(3)
    ]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


# --- the body: `--body-file PATH` and `--body-file -` -----------------------------------------------------------------


@pytest.mark.parametrize(
    "name", ["plain", "crlf", "no-newline", "bom", "padded", "unicode", "keeps-all"]
)
@pytest.mark.parametrize("handle", ["g-plain", "p-plain", "g-body", "g-short"])
def test_a_body_file_replaces_the_body_as_python_writes_it(name, handle, lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, [handle, "--body-file", f"{BODIES}/{name}.md", "--shrink"]
    )
    assert (code, out) == (0, f"m:{handle}\tedited body\n"), err


@pytest.mark.parametrize(
    "extra",
    [
        ["--claim", "A changed claim for this lesson"],
        ["--context", "A context"],
        ["--short", "A fresh short rule", "--reworded"],
        ["--topic", "api", "--no-load"],
        ["--claim", "A changed claim for this lesson", "--context", "c", "--index-only"],
        ["--owner-approved"],
    ],
    ids=" ".join,
)
def test_a_body_file_goes_with_the_other_native_options(extra, lone, machine, tmp_path):
    args = ["g-short", "--body-file", f"{BODIES}/plain.md", *extra]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert code == 0, err
    assert out.startswith("m:g-short\tedited ") and "body" in out


def test_an_empty_name_of_a_body_file_changes_nothing_but_the_log_and_the_stamps(
    lone, machine, tmp_path
):
    code, out, _ = run_one(lone, machine, tmp_path, ["g-plain", "--body-file", ""])
    assert (code, out) == (0, "m:g-plain\tedited \n")


@pytest.mark.parametrize(
    "body",
    ["short", "drops-a-sentence", "drops-a-link", "plain"],
)
@pytest.mark.parametrize("handle", ["g-body", "p-body"])
def test_a_body_that_drops_words_a_sentence_or_a_link_is_refused_unless_shrink_is_given(
    body, handle, lone, machine, tmp_path
):
    args = [handle, "--body-file", f"{BODIES}/{body}.md"]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (2, "")
    assert err.startswith("mem: the new text drops ")
    code, _, _ = run_one(lone, machine, tmp_path, [*args, "--shrink"])
    assert code == 0


def test_the_guard_checks_the_claim_before_the_body(lone, machine, tmp_path):
    args = ["g-long", "--claim", "One two three", "--body-file", f"{BODIES}/plain.md"]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (2, "") and "the new text drops" in err and "links" in err


BODY_REFUSALS = {
    "missing-file": ["g-plain", "--body-file", f"{BODIES}/nowhere.md"],
    "a-folder": ["g-plain", "--body-file", f"{BODIES}/a-folder"],
    "empty": ["g-plain", "--body-file", f"{BODIES}/empty.md"],
    "blank": ["g-plain", "--body-file", f"{BODIES}/blank.md"],
    "frontmatter-fence": ["g-plain", "--body-file", f"{BODIES}/fence.md"],
    "spaced-fence": ["g-plain", "--body-file", f"{BODIES}/spaced-fence.md"],
    "not-utf8": ["g-plain", "--body-file", f"{BODIES}/not-utf8.md"],
    "unknown-memory-after-the-body-error": ["no-such", "--body-file", f"{BODIES}/empty.md"],
    "body-error-before-empty-claim": [
        "g-plain",
        "--claim",
        " ",
        "--body-file",
        f"{BODIES}/empty.md",
    ],
    "body-error-before-a-bad-topic": [
        "g-plain",
        "--topic",
        "Not Valid",
        "--body-file",
        f"{BODIES}/empty.md",
    ],
    "empty-claim-after-a-good-body": [
        "g-plain",
        "--claim",
        " ",
        "--body-file",
        f"{BODIES}/plain.md",
    ],
    "not-active": ["g-forgotten", "--body-file", f"{BODIES}/plain.md"],
    "moved": ["g-moved", "--body-file", f"{BODIES}/plain.md"],
    "unknown-memory": ["no-such", "--body-file", f"{BODIES}/plain.md"],
    "reworded-before-the-body": ["g-plain", "--body-file", f"{BODIES}/empty.md", "--reworded"],
}


@pytest.mark.parametrize("case", list(BODY_REFUSALS))
def test_a_body_refusal_is_answered_in_pythons_words(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, BODY_REFUSALS[case])
    assert (code, out) == (2, "")
    assert err.startswith("mem: ")


def test_a_body_outside_the_sandbox_is_refused_in_pythons_words(lone, machine, tmp_path):
    code, out, err = run_one(
        lone,
        machine,
        tmp_path,
        ["p-plain", "--body-file", f"{BODIES}/plain.md"],
        env={"MEM_SANDBOX": "1"},
    )
    assert (code, out) == (2, "")
    assert err.startswith("mem: ")


@pytest.mark.parametrize(
    ("args", "setup"),
    [
        (["g-plain", "--body-file", f"{BODIES}/secret.md"], None),
        (["p-plain", "--body-file", f"{BODIES}/secret.md"], None),
        (["g-plain", "--body-file", f"{BODIES}/zebra.md"], terms("zebra\n")),
    ],
    ids=["secret-global", "secret-project", "term-global"],
)
def test_a_secret_or_a_term_in_the_body_is_refused_as_python_refuses_it(
    args, setup, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert code == 4 and not out and err.startswith("mem: ")


def test_a_project_body_is_not_scanned_for_terms(lone, machine, tmp_path):
    args = ["p-plain", "--body-file", f"{BODIES}/zebra.md"]
    code, _, _ = run_one(lone, machine, tmp_path, args, setup=terms("zebra\n"))
    assert code == 0


STDIN_BODY = "Body from a pipe.\nSecond line here.\n"
STDIN_TEXTS = {
    "plain": STDIN_BODY,
    "crlf": "Crlf one.\r\nCrlf two.\r\n",
    "bom": "\ufeffAfter a bom.\n",
    "no-newline": "No newline at the end",
    "unicode": "Cuerpo ñ ✓ 日本語\n",
    "lone-carriage-return": "One\rTwo\n",
}


@pytest.mark.parametrize(
    "name",
    [
        name for name in STDIN_TEXTS if os.name != "nt" or name != "lone-carriage-return"
    ],  # Windows hands it over
)
@pytest.mark.parametrize("env", [{}, {"MEM_SANDBOX": "1"}], ids=["project", "sandbox"])
def test_a_body_on_standard_input_is_read_as_python_reads_it(name, env, lone, machine, tmp_path):
    call = Call(["memory", "edit", "p-plain", "--body-file", "-", "--shrink"], env=env)
    call.stdin = STDIN_TEXTS[name]
    [(code, out, err)] = compare(lone, machine, tmp_path, [call])
    assert (code, out) == (0, "m:p-plain\tedited body\n"), err


@pytest.mark.parametrize("text", ["", " \n\t\n", "---\nafter\n", "  ---\nafter\n"], ids=repr)
def test_a_standard_input_that_cannot_be_a_body_is_refused_as_python_refuses_it(
    text, lone, machine, tmp_path
):
    call = Call(["memory", "edit", "g-plain", "--body-file", "-"], stdin=text)
    [(code, out, err)] = compare(lone, machine, tmp_path, [call])
    assert (code, out) == (2, "") and err.startswith("mem: ")


def test_a_standard_input_body_goes_with_the_other_options_and_the_shrink_guard(
    lone, machine, tmp_path
):
    calls = [
        Call(["memory", "edit", "g-body", "--body-file", "-"], stdin="Short.\n"),
        Call(
            ["memory", "edit", "g-body", "--body-file", "-", "--claim", "A new claim here"],
            stdin="Short.\n",
        ),
        Call(
            ["memory", "edit", "g-body", "--body-file", "-", "--claim", "A new claim", "--shrink"],
            stdin="Short.\n",
        ),
    ]
    assert [code for code, _, _ in compare(lone, machine, tmp_path, calls)] == [2, 2, 0]


# --- `--reword-failed` ------------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "handle", ["g-short", "p-short", "g-today", "g-forgotten-short", "g-pipeline"]
)
@pytest.mark.parametrize("extra", [[], ["--shrink", "--owner-approved"]], ids=["alone", "allowed"])
def test_a_failed_rewording_is_noted_as_python_notes_it(handle, extra, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [handle, "--reword-failed", *extra])
    assert (code, out) == (0, f"m:{handle}\tedited reword failed\n"), err


@pytest.mark.parametrize(
    "registry", [None, '{\n  "proj": {\n    "path": "PROJECT",\n    "seen": "2026-12-01"\n  }\n}\n']
)
def test_a_failed_rewording_of_a_project_memory_leaves_the_registry_alone(
    registry, lone, machine, tmp_path
):
    args = ["p-short", "--reword-failed"]
    code, _, _ = run_one(lone, machine, tmp_path, args, setup=seed_registry(registry))
    assert code == 0


def test_a_failed_rewording_goes_through_the_global_flag_and_the_settle_flag(
    lone, machine, tmp_path
):
    args = ["g-short", "--reword-failed", "--global"]
    code, _, _ = run_one(lone, machine, tmp_path, args, env={"MEM_SETTLE_AUTO": "1"})
    assert code == 0


@pytest.mark.parametrize("handle", ["g-plain", "g-short-by", "p-plain"])
def test_a_memory_without_a_version_has_none_to_give_up_on(handle, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, [handle, "--reword-failed"])
    assert (code, out) == (2, "")
    assert err == f"mem: m:{handle} has no short form version to give up on.\n"


@pytest.mark.parametrize(
    "other",
    [
        ["--claim", "x"],
        ["--context", ""],
        ["--short", ""],
        ["--topic", "api"],
        ["--body-file", f"{BODIES}/plain.md"],
        ["--body-file", ""],
        ["--no-load"],
        ["--index-only"],
        ["--load"],
        ["--reworded"],
        ["--user-read"],
    ],
    ids=" ".join,
)
def test_a_failed_rewording_stands_alone(other, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["g-short", "--reword-failed", *other])
    assert (code, out) == (2, "")
    assert err == "mem: --reword-failed stands alone: it changes no other part of the lesson.\n"


@pytest.mark.parametrize(
    "args",
    [
        ["no-such", "--reword-failed"],
        ["g-moved", "--reword-failed"],
        ["p-short", "--reword-failed", "--global"],
    ],
    ids=["unknown", "moved", "project-handle-global"],
)
def test_a_failed_rewording_refuses_a_memory_it_cannot_find_as_python_does(
    args, lone, machine, tmp_path
):
    code, out, _ = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (2, "")


def test_a_failed_rewording_logs_its_use_and_appends_to_the_curation_log(lone, machine, tmp_path):
    calls = [Call(["memory", "edit", "g-short", "--reword-failed"]) for _ in range(2)]
    assert {code for code, _, _ in compare(lone, machine, tmp_path, calls)} == {0}


# --- the shrink guard ----------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "claim",
    [
        "One two three",
        f"{LONG} [doc](notes/a.md)",
        "One two three four five six seven eight nine ten and [doc](notes/a.md) [other](c.md)",
        "One two three four five six seven eight nine ten [more](b.md)",
        "x",
    ],
)
def test_a_claim_that_drops_words_or_links_is_refused_unless_shrink_is_given(
    claim, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, ["g-long", "--claim", claim])
    assert (code, out) == (2, "")
    assert err.startswith("mem: the new text drops ")
    code, _, _ = run_one(lone, machine, tmp_path, ["g-long", "--claim", claim, "--shrink"])
    assert code == 0


def test_the_guard_accepts_a_claim_with_all_the_links_and_enough_words(lone, machine, tmp_path):
    claim = f"{LONG} nine [more](b.md) [doc](notes/a.md) extra"
    code, _, _ = run_one(lone, machine, tmp_path, ["g-long", "--claim", claim])
    assert code == 0


# --- refusals in Python's words ------------------------------------------------------------------------------------


REFUSALS = {
    "reworded-without-short": (["g-plain", "--claim", "x y", "--reworded"], 2),
    "reworded-empty-short": (["g-plain", "--short", "", "--reworded"], 2),
    "reworded-user-read": (["g-plain", "--short", "x y", "--reworded", "--user-read"], 2),
    "empty-claim": (["g-plain", "--claim", "  "], 2),
    "short-line-break": (["g-plain", "--short", "two\nlines"], 2),
    "short-too-long": (["g-plain", "--short", "x" * 121], 2),
    "topic-invalid": (["g-plain", "--topic", "Not Valid"], 2),
    "topic-other": (["g-plain", "--topic", "other"], 2),
    "forgotten": (["g-forgotten", "--claim", "x y"], 2),
    "refuted": (["g-refuted", "--context", "x"], 2),
    "moved": (["g-moved", "--claim", "x y"], 2),
    "user-read-without-short": (["g-plain", "--claim", "x y", "--user-read"], 2),
    "forgotten-with-bad-short": (["g-forgotten", "--short", "x" * 121], 2),
    "reword-failed-with-claim": (["g-plain", "--reword-failed", "--claim", "x"], 2),
    "reword-failed-with-load": (["g-short", "--no-load", "--reword-failed"], 2),
    "reword-failed-with-body-stdin": (["g-plain", "--reword-failed", "--body-file", "-"], 2),
    "reword-failed-with-empty-short": (["g-plain", "--reword-failed", "--short", ""], 2),
    "body-file-reworded-without-short": (["g-plain", "--body-file", "body.txt", "--reworded"], 2),
}


@pytest.mark.parametrize("case", list(REFUSALS))
def test_a_refusal_is_answered_in_pythons_words(case, lone, machine, tmp_path):
    args, expected = REFUSALS[case]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert (code, out) == (expected, "")
    assert err.startswith("mem: ")


def test_a_status_refusal_comes_before_the_scan_of_the_terms(lone, machine, tmp_path):
    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["g-forgotten", "--claim", "the unrelated claim"],
        setup=terms("zebra\n"),
    )
    assert code == 2
    assert "run mem restore" in err


def test_a_shrink_refusal_comes_after_the_list_of_terms_is_made(lone, machine, tmp_path):
    # the claim shrinks and hits a term: Python scans first, so the refusal is the scan's (exit 4)
    code, out, err = run_one(
        lone, machine, tmp_path, ["g-long", "--claim", "One two zebra"], setup=terms("zebra\n")
    )
    assert code == 4 and not out and err.startswith("mem: ")


SECRETS = {
    "secret": ["g-plain", "--claim", "password: hunter2hunter2"],
    "secret-before-a-refusal": ["g-forgotten", "--claim", "password: hunter2hunter2"],
    "secret-in-context": ["p-plain", "--context", "password: hunter2hunter2"],
}


@pytest.mark.parametrize("case", list(SECRETS))
def test_a_secret_is_refused_as_python_refuses_it(case, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, SECRETS[case])
    assert code == 4 and not out and err.startswith("mem: ")


@pytest.mark.parametrize(
    "text", ["unrelated\n", "# header\n\n", "zebra\n"], ids=["miss", "blank", "other-term"]
)
def test_a_claim_that_matches_no_term_goes_through(text, lone, machine, tmp_path):
    code, _, _ = run_one(
        lone, machine, tmp_path, ["g-plain", "--claim", "The giraffe claim here"], setup=terms(text)
    )
    assert code == 0


def test_a_project_memory_is_not_scanned_for_terms(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["p-plain", "--claim", "The zebra claim here"],
        setup=terms("zebra\n"),
    )
    assert code == 0


def test_a_log_that_cannot_be_written_leaves_the_memory_and_the_log_as_they_were(
    lone, machine, tmp_path
):
    def read_only_log(work: Path) -> None:
        log = work / "home" / "store" / "memories" / ".curation-log"
        log.write_text(
            '{"t": "x", "action": "edit", "handle": "h", "before": "b"}\n', encoding="utf-8"
        )
        log.chmod(stat.S_IRUSR)

    code, out, err = run_one(
        lone, machine, tmp_path, ["g-plain", "--claim", "Another one"], setup=read_only_log
    )
    assert (code, out) == (2, "")
    assert err.startswith("mem: ")


# --- what stays with Python -----------------------------------------------------------------------------------------


def defers(rig, args, *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was, takes no lock and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    if oracle:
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


def not_a_file_log(work: Path) -> None:
    (work / "home" / "store" / "memories" / ".curation-log").mkdir()


DEFERRED = {
    "nothing-asked": (["g-plain"], {}),
    "body-settle-flag-global": (
        ["g-plain", "--body-file", f"{BODIES}/plain.md"],
        {"MEM_SETTLE_AUTO": "1"},
    ),
    "unbacked-short-nonascii": (["g-unicode", "--short", "Línea con ñ"], {}),
    "two-load-flags": (["g-plain", "--no-load", "--load"], {}),
    "missing-value": (["g-plain", "--claim"], {}),
    "dash-value": (["g-plain", "--claim", "-x"], {}),
    "two-handles": (["g-plain", "both", "--claim", "Fine new claim words here"], {}),
    "help": (["--help"], {}),
    "settle-flag-global": (
        ["g-plain", "--claim", "Fine new claim words here"],
        {"MEM_SETTLE_AUTO": "1"},
    ),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, env = DEFERRED[case]
    root, rest = (
        (args[:2], args[2:]) if args[:1] == ["--root"] else ([], args)
    )  # `--root` goes before the command
    line = [*root, "memory", "edit", *rest]
    if case != "nothing-asked":
        defers((lone, beside, machine, tmp_path), line, env=env)
        return
    work = reset(machine, tmp_path / "python")
    [python] = execute([str(LAUNCHER)], machine, work, [Call(line)])
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [rust] = execute(lone, machine, work, [Call(line)])
    (code, out, err) = rust
    assert_same_outcome(line, rust, python)
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert not list(work.rglob("memory-write.lock")), "the binary took the lock to refuse"
    assert (code, out) == (2, "") and "mem-py" not in err and "needs --claim" in err, err


def test_a_standard_input_python_decodes_differently_reaches_python_whole(
    lone, beside, machine, tmp_path
):
    """Bytes Python decodes with another codec cannot be judged here: the bytes already read go to `mem-py`."""
    call = Call(
        ["memory", "edit", "p-plain", "--body-file", "-", "--shrink"],
        env={"PYTHONIOENCODING": "latin-1"},
        stdin="Cuerpo con ñ\n",
    )
    compare(beside, machine, tmp_path / "beside", [call])
    work = reset(machine, tmp_path / "lone")
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [call])
    assert code != 0 and "mem-py" in err and snapshot(work) == before


@pytest.mark.parametrize(("text", "code"), [("zebra\n", 4), ("soft: ZEBRA\n", 5)])
def test_a_text_with_a_forbidden_term_is_refused_as_python_refuses_it(
    text, code, lone, machine, tmp_path
):
    got, out, err = run_one(
        lone, machine, tmp_path, ["g-plain", "--claim", "The Zebra claim"], setup=terms(text)
    )
    assert got == code and not out and err.startswith("mem: ")


def test_a_text_with_an_unreadable_list_of_terms_is_refused_as_python_refuses_it(
    lone, machine, tmp_path
):
    calls = [Call(["memory", "edit", "g-plain", "--claim", "The Zebra claim"])]
    [(got, out, err)] = compare(lone, machine, tmp_path, calls, terms(b"\xff\xfe not utf-8\n"))
    assert got == 2 and not out and err.startswith("mem: the forbidden-terms list cannot be read (")
    assert err.endswith("); nothing was written.\n")


@pytest.mark.skipif(
    os.name == "nt", reason="Windows keeps a mode-0 file readable (it only becomes read-only)"
)
@pytest.mark.skipif(running_as_root(), reason="root reads a file whatever its mode")
def test_an_unreadable_curation_log_goes_to_python(lone, beside, machine, tmp_path):
    def unreadable_log(work: Path) -> None:
        log = work / "home" / "store" / "memories" / ".curation-log"
        log.write_text('{"t": "x"}\n', encoding="utf-8")
        log.chmod(0)

    args = ["memory", "edit", "g-plain", "--claim", "Fine new claim words here"]
    # Python reads the log before its `try` and ends in a traceback: nothing to compare
    defers((lone, beside, machine, tmp_path), args, oracle=False, setup=unreadable_log)


def test_a_read_only_store_holds_no_global_memory_to_edit(lone, machine, tmp_path):
    def read_only_store(work: Path) -> None:
        (work / "home" / "store" / "mem-store.yaml").unlink()

    code, _, err = run_one(
        lone,
        machine,
        tmp_path,
        ["g-plain", "--claim", "Fine new claim words here"],
        setup=read_only_store,
    )
    assert (code, err) == (2, "mem: no memory named g-plain\n")


def test_a_curation_log_that_is_not_a_file_goes_to_python(lone, beside, machine, tmp_path):
    args = ["memory", "edit", "g-plain", "--claim", "Fine new claim words here"]
    # Python itself fails on such a log (a traceback), so there is nothing to compare
    defers((lone, beside, machine, tmp_path), args, oracle=False, setup=not_a_file_log)


UNBACKED_SHORTS = {
    "absolute": "It always works",
    "twice": "It always never works always",
    "link": "See https://example.org now",
    "owner": "The owner says so",
    "all-four": "Never check www.example.org; the owner's rule",
}


@pytest.mark.parametrize("name", list(UNBACKED_SHORTS))
def test_a_short_form_stronger_than_its_claim_is_refused_as_python_refuses_it(
    name, lone, machine, tmp_path
):
    args = ["g-plain", "--short", UNBACKED_SHORTS[name]]
    code, out, err = run_one(lone, machine, tmp_path, args)
    assert code == 2 and not out and err.startswith("mem: the short form is refused: ")


def test_a_hedged_claim_needs_a_hedged_short_form_and_the_owner_may_have_read_it(
    lone, machine, tmp_path
):
    hedged = ["g-plain", "--claim", "It may help with caching today"]
    calls = [
        Call(["memory", "edit", *hedged, "--short", "It helps"]),
        Call(["memory", "edit", *hedged, "--short", "It helps", "--user-read"]),
        Call(["memory", "edit", *hedged, "--short", "It may help"]),
    ]
    results = compare(lone, machine, tmp_path, calls)
    assert [code for code, _, _ in results] == [2, 0, 0]


@pytest.mark.parametrize(
    "args",
    [["g-plain", "--short", "It always works"], ["g-plain", "--short", "x" * 130]],
    ids=["unbacked-short", "long-short"],
)
def test_a_refusal_is_native_while_the_settle_flag_is_on(args, lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, args, env={"MEM_SETTLE_AUTO": "1"})
    assert code == 2 and err.startswith("mem: ")


def test_a_project_edit_is_native_while_the_settle_flag_is_on(lone, machine, tmp_path):
    code, _, _ = run_one(
        lone,
        machine,
        tmp_path,
        ["p-plain", "--claim", "A new project claim"],
        env={"MEM_SETTLE_AUTO": "1"},
    )
    assert code == 0
